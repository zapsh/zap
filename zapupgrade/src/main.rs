// SPDX-License-Identifier: AGPL-3.0-only
//! ZAP 系统升级器（一次性进程，以 root 运行）。
//!
//! 两种用法：
//!
//! 1. **内部模式**（面板触发）：由 zapexec 用 `systemd-run --no-block` 拉入
//!    独立 transient unit 执行：`zapupgrade --stage <dir> --dir <安装根> --log <文件>`。
//!    本进程**不随 zapd / zapexec 的重启而终止**，因此可以安全地：
//!    校验升级包 → 备份当前二进制 → 原子替换 → 依次 `systemctl restart`
//!    zapexec / zapd，最后在日志中写入 `__ZAP_DONE__ <code>` 结束标记
//!    （zapd 侧轮询该标记以收尾运行记录）。
//! 2. **命令行模式**：`zapupgrade upgrade --to <版本|latest>` 自行下载发行包、
//!    sha256 校验、解包后复用上面同一套替换流程；`zapupgrade rollback`
//!    把历史备份恢复回去。面板不可用 / 服务起不来时的自救入口。

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand};
use sha2::Digest;

/// 随发行包分发的二进制清单（stage 内存在者即视为需要更新）。
const BINS: [&str; 4] = ["zapd", "zapexec", "zapctl", "zapupgrade"];

/// 与 zapd `zap::appstore::DONE_MARKER` 保持一致的日志结束标记。
const DONE_MARKER: &str = "__ZAP_DONE__";

/// 建目录，并把属主对齐到数据区 `{dir}/data` 的属主。
///
/// 升级数据区会被两种身份写入：本程序（root）与 zapd（zapadm）。
/// 谁先建目录谁就是属主，另一方立刻 `EACCES 13` —— root 抢先建了 `stage/`，
/// zapd 就再也写不进去，升级必然失败。所以 root 建完要把属主还回去。
fn ensure_dir(path: &Path, dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    align_owner(path, &dir.join("data"));
    Ok(())
}

/// 仅 root 生效：把 `path` 的 uid/gid 设成 `data_dir` 的 uid/gid。
/// 非 root 做不了 chown，也没必要 —— zapd 以 zapadm 运行，建的目录本就归自己。
fn align_owner(path: &Path, data_dir: &Path) {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = fs::metadata(data_dir) else {
        return;
    };
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    unsafe {
        libc::chown(c.as_ptr(), meta.uid(), meta.gid());
    }
}

/// 默认更新渠道（与 zapd `zap::update_config::DEFAULT_CHANNEL` 保持一致，下载默认走 GitHub 官方发布）。
/// 版本号由 updater 从镜像 latest.txt 解析（cf/cn），与下载渠道解耦。
const DEFAULT_CHANNEL: &str = "https://github.com/zapsh/zap/releases";

/// 日志是否同时打到 stdout。
///
/// 命令行模式打开（人要看进度），内部模式关闭（systemd-run 的 stdout 进 journal，
/// 与面板轮询的日志文件重复，没必要）。
static ECHO: AtomicBool = AtomicBool::new(false);

#[derive(Parser, Debug)]
#[command(
    name = "zapupgrade",
    about = "ZAP 系统升级器：升级 / 回滚 zapd、zapexec、zapctl、zapupgrade",
    version,
    arg_required_else_help = true
)]
struct Cli {
    /// 已下载解包的 stage 目录（内部模式，由 zapexec 传入；命令行模式自动准备）
    #[arg(long, global = true)]
    stage: Option<String>,
    /// ZAP 安装根目录（生产为 /usr/local/zap）
    #[arg(long, global = true, default_value = "/usr/local/zap")]
    dir: String,
    /// 升级日志文件（追加写；命令行模式缺省时自动放到 data/upgrade/logs/）
    #[arg(long, global = true)]
    log: Option<String>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// 下载并安装指定版本（缺省升级到最新版）
    Upgrade {
        /// 目标版本：`latest`、`v1.2.3` 或 `1.2.3`
        #[arg(long, default_value = "latest")]
        to: String,
        /// 更新渠道（镜像地址，与面板「系统更新」中的渠道一致）
        #[arg(long, default_value = DEFAULT_CHANNEL)]
        channel: String,
        /// 目标版本不高于当前版本时仍然安装
        #[arg(long, action)]
        force: bool,
        /// **离线升级**：用本地发行包，不联网（版本号 / 架构都从文件名解析）
        #[arg(long, value_name = "路径")]
        pkg: Option<String>,
        /// 本地包的 sha256（缺省时读 `<包>.sha256`；两者都没有就跳过校验）
        #[arg(long, value_name = "HEX")]
        sha256: Option<String>,
        /// 跳过本地包的 sha256 校验（包确实改过且确认无误时用）
        #[arg(long, action)]
        no_verify: bool,
    },
    /// 回滚到历史备份（升级时自动备份到 data/upgrade/backup/）
    Rollback {
        /// 只列出可回滚的备份，不做恢复
        #[arg(long, action)]
        list: bool,
        /// 指定备份名（data/upgrade/backup 下的目录名），缺省回滚最新一个
        #[arg(long)]
        to: Option<String>,
    },
}

/// 一次「替换 + 重启」执行所需的三件套（内部模式与命令行模式共用）。
struct RunCtx {
    stage: String,
    dir: String,
    log: String,
}

fn log_line(log_path: &str, s: &str) {
    let line = format!("[{}] {s}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    if ECHO.load(Ordering::SeqCst) {
        println!("{line}");
    }
    if let Ok(mut f) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// 服务管理器：Linux 是 systemd。
const SVC_CTL: &str = "systemctl";

/// 当前平台的自动服务管理是否受支持（Linux + systemd）。
/// macOS 用 launchctl，不在范围内。
fn supported() -> bool {
    cfg!(target_os = "linux")
}

/// 服务名：`<name>.service`。
fn service_unit(svc: &str) -> String {
    format!("{svc}.service")
}

/// 重启服务的命令参数。
fn restart_args(unit: &str) -> [&str; 2] {
    ["restart", unit]
}

fn svc_cmd(args: &[&str]) -> bool {
    std::process::Command::new(SVC_CTL)
        .args(args)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// 目标服务是否已注册到本机服务管理器？
/// 开发/容器环境（rundev.sh 裸进程、docker）没有注册服务，返回 false；
/// 平台本身不支持自动服务管理时同样返回 false，上层据此提示「手动重启」。
fn unit_managed(unit: &str) -> bool {
    if !supported() {
        return false;
    }
    // 没有 /run/systemd/system 就不是 systemd 在管（容器里常见）
    if !std::path::Path::new("/run/systemd/system").exists() {
        return false;
    }
    // 判据用 LoadState 而不是 Id：单元不存在时 `systemctl show` 照样返回 0，
    // 而且某些版本会把请求的名字原样回显成 `Id=<unit>`（看着像已注册）。
    // 判错就会走到 restart → 必失败 → 回滚，表现是「升级成功、二进制又变回旧的」。
    // 单元不存在时 LoadState=not-found，其余（loaded 等）才算注册过。
    std::process::Command::new(SVC_CTL)
        .args(["show", unit, "--property=LoadState", "--no-pager"])
        .output()
        .map(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.trim() == "LoadState=loaded")
        })
        .unwrap_or(false)
}

/// 从 argv 中取出 `--log` 的值（供参数解析失败时兜底写日志）。
fn log_from_argv() -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.windows(2)
        .find(|w| w[0] == "--log")
        .map(|w| w[1].clone())
}

fn main() {
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            // --help / --version 是 clap 的正常输出，不能当成解析失败写进升级日志
            if matches!(
                e.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) {
                let _ = e.print();
                std::process::exit(0);
            }
            // 参数解析失败也必须落到升级日志并写入结束标记：
            // 否则面板只能看到空日志，且运行记录一直停留在「运行中」。
            let msg = format!("Upgrader argument parsing failed: {e}");
            if let Some(log) = log_from_argv() {
                log_line(&log, &msg);
                log_line(&log, &format!("{DONE_MARKER} 1"));
            }
            eprintln!("{msg}");
            std::process::exit(1);
        }
    };

    let dir = PathBuf::from(&cli.dir);
    // 只给了 --stage / --dir / --log 就是内部模式（zapexec 拉起），否则是人在敲命令
    let internal = cli.stage.is_some();
    ECHO.store(!internal, Ordering::SeqCst);
    let log = cli.log.clone().unwrap_or_else(|| default_log_path(&dir));

    let code = match (&cli.stage, &cli.command) {
        (Some(stage), _) => {
            log_line(&log, "==== ZAP system upgrade started ====");
            let code = run_upgrade(&RunCtx {
                stage: stage.clone(),
                dir: cli.dir.clone(),
                log: log.clone(),
            });
            // 结束标记只有内部模式需要：zapd 靠它收尾面板里的运行记录，
            // 命令行模式写了反而会混进面板的日志目录。
            log_line(&log, &format!("{DONE_MARKER} {code}"));
            code
        }
        (
            None,
            Some(Command::Upgrade {
                to,
                channel,
                force,
                pkg,
                sha256,
                no_verify,
            }),
        ) => cmd_upgrade(
            &UpgradeOpts {
                to,
                channel,
                force: *force,
                pkg: pkg.as_deref(),
                sha256: sha256.as_deref(),
                no_verify: *no_verify,
            },
            &dir,
            &log,
        ),
        (None, Some(Command::Rollback { list, to })) => cmd_rollback(*list, to, &dir, &log),
        (None, None) => {
            eprintln!(
                "Missing arguments: internal mode needs --stage; CLI mode needs the upgrade / rollback subcommand (--help)"
            );
            1
        }
    };
    std::process::exit(code);
}

/// 记一行错误并退出码 1（升级前的参数 / 包校验失败都用这个口径）。
fn fail(log: &str, msg: &str) -> i32 {
    log_line(log, msg);
    1
}

/// 命令行模式的默认日志：`{dir}/data/upgrade/logs/run-cli-{ts}.log`。
fn default_log_path(dir: &Path) -> String {
    let p = dir
        .join("data/upgrade/logs")
        .join(format!("run-cli-{}.log", now_secs()));
    if let Some(parent) = p.parent() {
        let _ = ensure_dir(parent, dir);
    }
    p.to_string_lossy().into_owned()
}

fn run_upgrade(ctx: &RunCtx) -> i32 {
    let dir = PathBuf::from(&ctx.dir);
    let stage = PathBuf::from(&ctx.stage);

    // 1) 目标版本（zapd 下载时写入 stage/version）
    let version = fs::read_to_string(stage.join("version"))
        .unwrap_or_default()
        .trim()
        .to_string();
    log_line(&ctx.log, &format!("Target version: {version}"));

    // 2) 待更新二进制 = stage 中存在的清单项
    let mut targets: Vec<&str> = Vec::new();
    for b in BINS {
        if stage.join(b).is_file() {
            targets.push(b);
        }
    }
    if targets.is_empty() {
        log_line(&ctx.log, "No updatable binaries in the package, aborting");
        return 1;
    }
    log_line(
        &ctx.log,
        &format!("Binaries to update: {}", targets.join(", ")),
    );

    // 3) 备份当前二进制到 data/upgrade/backup/{ts}-{version}/
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup_dir = dir
        .join("data/upgrade/backup")
        .join(format!("{ts}-{version}"));
    if ensure_dir(&backup_dir, &dir).is_err() {
        log_line(&ctx.log, "Failed to create the backup directory");
        return 1;
    }
    let mut backed_up: Vec<&str> = Vec::new();
    for b in &targets {
        let cur = dir.join(b);
        if cur.exists() {
            match fs::copy(&cur, backup_dir.join(b)) {
                Ok(_) => {
                    backed_up.push(b);
                    log_line(&ctx.log, &format!("Backed up {b}"));
                }
                Err(e) => {
                    log_line(&ctx.log, &format!("Backup of {b} failed: {e}, aborting"));
                    return 1;
                }
            }
        }
    }

    // 3.5) 升级前快照数据库：与二进制备份同目录（<backup_dir>/zap.db），共享同一备份单元
    //       与回滚生命周期。必须在替换二进制之前做，保证是「升级前」一致状态。
    backup_db_before_upgrade(&dir, &backup_dir, &ctx.log);

    // 4) 原子替换（先写临时文件再 rename，避免半写状态）
    for b in &targets {
        let tmp = dir.join(format!(".{b}.upgrade-new"));
        let dst = dir.join(b);
        if let Err(e) = fs::copy(stage.join(b), &tmp) {
            let _ = fs::remove_file(&tmp);
            log_line(&ctx.log, &format!("Write of {b} failed: {e}, aborting"));
            return 1;
        }
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
        if let Err(e) = fs::rename(&tmp, &dst) {
            let _ = fs::remove_file(&tmp);
            log_line(&ctx.log, &format!("Replace of {b} failed: {e}, aborting"));
            return 1;
        }
        log_line(&ctx.log, &format!("Replaced {b}"));
    }

    // 4.5) 同步发行包内的文档 md：面板「文档」菜单只读 {dir}/data/www/html/*.md，
    //      升级若只换二进制，旧机器会一直缺文档（新装的站才会由 install.sh 铺）。
    sync_docs(&stage, &dir, &ctx.log);

    // 5) 重启受影响的进程：zapexec 先、zapd 后（zapd 最后保证面板进程即最新版本）。
    //    仅对 systemd 托管的服务执行自动 restart（生产环境）；
    //    开发/容器环境（rundev.sh 裸进程、docker）二进制已替换成功，
    //    记录为「需手动重启」而不是失败回滚。
    let mut failed: Vec<String> = Vec::new();
    let mut manual: Vec<String> = Vec::new();
    for svc in ["zapexec", "zapd"] {
        if !targets.contains(&svc) {
            continue;
        }
        let unit = service_unit(svc);
        if !unit_managed(&unit) {
            log_line(
                &ctx.log,
                &format!(
                    "{unit} is not registered as a system service (dev / container environment); the new binary is in place, restart {svc} manually to take effect"
                ),
            );
            manual.push(svc.to_string());
            continue;
        }
        if svc_cmd(&restart_args(&unit)) {
            log_line(&ctx.log, &format!("{unit} restarted"));
        } else {
            log_line(
                &ctx.log,
                &format!("Failed to restart {unit}, rolling back {svc}"),
            );
            failed.push(svc.to_string());
        }
    }

    // 6) 回滚：对重启失败的服务恢复备份并再试一次
    for svc in &failed {
        if let Some(src) = backup_dir.join(svc).exists().then(|| backup_dir.join(svc)) {
            let dst = dir.join(svc);
            if fs::copy(&src, &dst).is_ok() {
                let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(0o755));
                log_line(
                    &ctx.log,
                    &format!("{svc} rolled back to the previous version"),
                );
            }
        }
        let unit = service_unit(svc);
        if svc_cmd(&restart_args(&unit)) {
            log_line(&ctx.log, &format!("{unit} restarted after rollback"));
        } else {
            log_line(
                &ctx.log,
                &format!(
                    "{unit} still fails to start after rollback; manual intervention required"
                ),
            );
        }
    }

    if failed.is_empty() {
        if manual.is_empty() {
            log_line(&ctx.log, "Upgrade complete");
        } else {
            log_line(
                &ctx.log,
                &format!(
                    "Upgrade complete ({} need a manual restart to take effect)",
                    manual.join(", ")
                ),
            );
        }
        0
    } else {
        log_line(
            &ctx.log,
            &format!(
                "Upgrade not fully successful (failed services: {})",
                failed.join(", ")
            ),
        );
        1
    }
}

/// 升级前对在线 `zap.db` 做一次一致性快照（`VACUUM INTO`），落到与二进制备份同一个
/// `data/upgrade/backup/<ts>-<ver>/zap.db`，与二进制备份共享回滚生命周期。
///
/// 在替换二进制之前调用：此时旧 zapd 仍在运行（WAL 模式允许多连接并发读），
/// `VACUUM INTO` 读取当前已提交状态，生成一个不含 WAL 的紧凑单文件快照。
/// 失败仅告警、不阻断升级（二进制备份目录已就位可回滚二进制；数据库无回退点时由运维兜底）。
fn backup_db_before_upgrade(dir: &Path, backup_dir: &Path, log: &str) {
    let db = dir.join("data/zap.db");
    if !db.is_file() {
        log_line(log, "Database not found, skipping the database snapshot");
        return;
    }
    let bak = backup_dir.join("zap.db");
    // 路径里若出现单引号（极端情况）转义，避免 VACUUM INTO 语法问题
    let esc = bak.to_string_lossy().replace('\'', "''");

    // 优先 VACUUM INTO：在线热备，产出不含 WAL 的紧凑单文件，无需停服
    let mut done = false;
    if let Ok(conn) = rusqlite::Connection::open(&db)
        && conn.execute_batch(&format!("VACUUM INTO '{esc}'")).is_ok()
        && bak.is_file()
    {
        done = true;
    }
    // 回退：checkpoint 把 WAL 合入主库后直接拷贝文件（崩溃窗口极小）
    if !done {
        if let Ok(conn) = rusqlite::Connection::open(&db) {
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
        }
        done = fs::copy(&db, &bak).is_ok();
    }

    if done {
        // 数据库含敏感数据，快照同样收紧为仅属主可读写
        let _ = fs::set_permissions(&bak, fs::Permissions::from_mode(0o600));
        log_line(log, &format!("Database snapshotted: {}", bak.display()));
    } else {
        log_line(
            log,
            &format!(
                "Pre-upgrade database snapshot failed (data/zap.db → {}); there will be no database restore point if the upgrade fails midway — back the database up manually and retry",
                bak.display()
            ),
        );
    }
}

/// 把发行包里的文档 md 同步到 `{dir}/data/www/html/`。
///
/// 面板「文档」菜单（`zapd/src/routers/docs.rs`）只读这一目录，文件不在就 404。
/// 早期版本只有 install.sh 铺文档，升级路径只换二进制，因此老机器升上来仍然缺；
/// 这里在换完二进制后补齐。tar 顶层可能是 `zap/`（发行包布局）也可能已规整到
/// stage 根，两个位置都试。
fn sync_docs(stage: &Path, dir: &Path, log: &str) {
    let src = [stage.join("data/www/html"), stage.join("zap/data/www/html")]
        .into_iter()
        .find(|p| p.is_dir());
    let Some(src) = src else {
        log_line(log, "No docs md in the package, skipping docs sync");
        return;
    };
    let dst = dir.join("data/www/html");
    if let Err(e) = fs::create_dir_all(&dst) {
        log_line(
            log,
            &format!("Failed to create the docs directory ({e}), skipping docs sync"),
        );
        return;
    }
    let mut copied = 0usize;
    if let Ok(entries) = fs::read_dir(&src) {
        for e in entries.flatten() {
            let path = e.path();
            if !path.is_file() {
                continue;
            }
            // 只认 .md：顺带避开 Windows ADS 残留之类的杂项文件
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".md") {
                continue;
            }
            match fs::copy(&path, dst.join(name)) {
                Ok(_) => copied += 1,
                Err(e) => log_line(log, &format!("Failed to sync doc {name}: {e}")),
            }
        }
    }
    if copied > 0 {
        log_line(
            log,
            &format!("Synced {copied} docs md to {}", dst.display()),
        );
    }
}

// ── 命令行模式：upgrade / rollback ──────────────────────────

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 版本号数值化（容忍 `v` 前缀与非数字尾，与 zapd `updater::parse_version` 同逻辑）。
fn parse_version(v: &str) -> Vec<u64> {
    v.trim_start_matches('v')
        .split('.')
        .filter_map(|seg| {
            let digits: String = seg.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                None
            } else {
                digits.parse::<u64>().ok()
            }
        })
        .collect()
}

/// `latest` 是否严格大于 `current`（任一为空串时退化为字符串不相等）。
fn has_update(current: &str, latest: &str) -> bool {
    let a = parse_version(current);
    let b = parse_version(latest);
    if a.is_empty() || b.is_empty() {
        return latest != current;
    }
    b > a
}

/// 当前安装版本：跑一次 `{dir}/zapd --version`（拿不到就返回空串，交由调用方处理）。
fn current_version(dir: &Path) -> String {
    let Ok(out) = std::process::Command::new(dir.join("zapd"))
        .arg("--version")
        .output()
    else {
        return String::new();
    };
    // `split_whitespace` 自带 trim 语义（clippy: trim 是多余的）
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_start_matches('v')
        .to_string()
}

fn target_arch() -> Result<&'static str, String> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("amd64"),
        "aarch64" => Ok("arm64"),
        other => Err(format!(
            "Automatic upgrade is not supported on this architecture: {other}"
        )),
    }
}

/// 超时设置与 zapd `updater::http_agent` 保持一致（连接 10s，读写 120s）。
fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(120))
        .timeout_write(std::time::Duration::from_secs(120))
        .build()
}

/// 小文件 / 下载请求次数与退避基数；只重试瞬时网络错误。
const HTTP_RETRY_ATTEMPTS: usize = 4;
const HTTP_RETRY_BASE_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

fn is_transient_http_error(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("temporarily unavailable")
        || m.contains("network error")
        || m.contains("timed out")
        || m.contains("timeout")
        || m.contains("connection reset")
        || m.contains("connection refused")
        || m.contains("status code 5")
        || m.contains("status code 429")
}

fn retry_http<T>(fetch: impl Fn() -> Result<T, String>) -> Result<T, String> {
    let mut last = String::new();
    for attempt in 1..=HTTP_RETRY_ATTEMPTS {
        match fetch() {
            Ok(v) => return Ok(v),
            Err(e) => {
                last = e;
                if attempt == HTTP_RETRY_ATTEMPTS || !is_transient_http_error(&last) {
                    break;
                }
                std::thread::sleep(HTTP_RETRY_BASE_DELAY * attempt as u32);
            }
        }
    }
    Err(last)
}

fn http_get_text(url: &str) -> Result<String, String> {
    retry_http(|| {
        let resp = http_agent()
            .get(url)
            .call()
            .map_err(|e| format!("Request failed {url}: {e}"))?;
        resp.into_string()
            .map_err(|e| format!("Failed to read response {url}: {e}"))
    })
}

fn http_get_bytes(url: &str) -> Result<Vec<u8>, String> {
    retry_http(|| {
        let resp = http_agent()
            .get(url)
            .call()
            .map_err(|e| format!("Download failed {url}: {e}"))?;
        let mut buf = Vec::new();
        resp.into_reader()
            .read_to_end(&mut buf)
            .map_err(|e| format!("Failed to read response body {url}: {e}"))?;
        Ok(buf)
    })
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 解析目标版本：`latest` 查渠道的 `latest.txt`，否则去掉可能的 `v` 前缀。
fn resolve_version(channel: &str, to: &str) -> Result<String, String> {
    let v = to.trim();
    if v.is_empty() || v == "latest" {
        let channel = channel.trim_end_matches('/');
        let url = format!("{channel}/latest.txt");
        let text = http_get_text(&url)?;
        let s = text.trim().trim_start_matches('v').to_string();
        if s.is_empty() {
            return Err(format!("{url} returned empty content"));
        }
        return Ok(s);
    }
    Ok(v.trim_start_matches('v').to_string())
}

/// tar 包内可能带 `zap/` 顶层目录：把其中同名二进制规整到 stage 根。
fn normalize_stage(stage: &Path) {
    for bin in BINS {
        let dst = stage.join(bin);
        if dst.exists() {
            continue;
        }
        if let Ok(entries) = fs::read_dir(stage) {
            for e in entries.flatten() {
                let src = e.path().join(bin);
                if src.is_file() {
                    let _ = fs::copy(&src, &dst);
                    break;
                }
            }
        }
    }
}

/// 是否为 GitHub Release 渠道：与 zapd `updater::is_github_channel` 保持一致。
fn is_github_channel(channel: &str) -> bool {
    let parts: Vec<&str> = channel.split('/').filter(|s| !s.is_empty()).collect();
    parts.get(1) == Some(&"github.com") && parts.len() >= 4
}

/// 发行包下载地址：GitHub 的资产在 `.../releases/download/v<版本>/<包名>` 下，
/// 镜像渠道则是 `channel/<包名>`（与面板升级器一致）。
fn release_download_url(channel: &str, version: &str, pkg: &str) -> String {
    let channel = channel.trim_end_matches('/');
    if is_github_channel(channel) {
        // 渠道可能写成 repo 根 / 带 releases / 带尾斜杠，统一规范化到 releases
        let parts: Vec<&str> = channel.split('/').filter(|s| !s.is_empty()).collect();
        format!(
            "https://github.com/{}/{}/releases/download/v{version}/{pkg}",
            parts[2], parts[3]
        )
    } else {
        format!("{channel}/{pkg}")
    }
}

/// 下载发行包 → sha256 校验 → 解包 → 规整到 `{dir}/data/upgrade/stage/cli-{ts}/`。
fn download_and_stage(
    channel: &str,
    version: &str,
    dir: &Path,
    log: &str,
) -> Result<PathBuf, String> {
    let arch = target_arch()?;
    let pkg = format!("zap-v{version}-linux-{arch}.tar.gz");
    let base = release_download_url(channel, version, &pkg);
    log_line(log, &format!("Downloading release package: {base}"));

    let data = http_get_bytes(&base)?;
    // 校验：发行侧上传同名 .sha256（build.sh），远端缺失/为空时跳过强校验。
    // 文件格式是 sha256sum 输出 "<hex>  <文件名>"（--sync 从仓库根生成时带 dist/ 前缀），
    // 只取第一个字段做比较，裸 hex 与带文件名两种格式都兼容。
    let expected = http_get_text(&format!("{base}.sha256"))
        .ok()
        .and_then(|s| s.split_whitespace().next().map(|h| h.to_ascii_lowercase()))
        .unwrap_or_default();
    let actual = to_hex(&sha2::Sha256::digest(&data)).to_ascii_lowercase();
    if !expected.is_empty() && !actual.eq_ignore_ascii_case(&expected) {
        return Err(format!(
            "Release package verification failed: sha256 mismatch (expected {expected}, actual {actual})"
        ));
    }

    unpack_into_stage(&data, version, dir)
}

/// 解包 + 规整 + 写版本文件：`stage/{…}` 目录就绪。
///
/// 在线下载与离线本地包共用这一段 —— 两者只是**包从哪来**不同，
/// 后面「备份 → 替换 → 重启 → 失败回滚」必须走同一条路（否则离线的升级质量没人保证）。
fn unpack_into_stage(data: &[u8], version: &str, dir: &Path) -> Result<PathBuf, String> {
    let stage = dir
        .join("data/upgrade/stage")
        .join(format!("cli-{}-v{version}", now_secs()));
    ensure_dir(&stage, dir).map_err(|e| {
        format!(
            "Failed to create the upgrade directory: {e} ({}) — it must be writable by the account running zapd (zapadm); fix: chown -R zapadm:zapadm {}",
            stage.display(),
            dir.join("data/upgrade").display()
        )
    })?;
    let decoder = flate2::read::GzDecoder::new(std::io::Cursor::new(data));
    let mut archive = tar::Archive::new(decoder);
    archive
        .unpack(&stage)
        .map_err(|e| format!("Failed to unpack the release package: {e}"))?;
    normalize_stage(&stage);
    fs::write(stage.join("version"), format!("v{version}"))
        .map_err(|e| format!("Failed to write the version file: {e}"))?;
    Ok(stage)
}

/// 发行包文件名：`zap-v<版本>-linux-<架构>.tar.gz`。
///
/// 离线升级时**文件名是唯一的元信息来源**（包内没有清单、也不能联网查），
/// 版本 / 架构全靠它 —— 拷错包必须在替换二进制**之前**拦住。
struct PkgName {
    version: String,
    arch: String,
}

fn parse_pkg_name(path: &str) -> Option<PkgName> {
    // 只取文件名：路径里可能有带 `-linux-amd64` 的目录名，会误导解析
    let name = std::path::Path::new(path)
        .file_name()?
        .to_string_lossy()
        .into_owned();
    let rest = name.strip_prefix("zap-v")?.strip_suffix(".tar.gz")?;
    // 从右往左剥：架构 → 固定的 linux，剩下的就是版本号
    let (rest, arch) = rest.rsplit_once("-linux-")?;
    if rest.is_empty() || arch.is_empty() {
        return None;
    }
    Some(PkgName {
        version: rest.to_string(),
        arch: arch.to_string(),
    })
}

/// 离线包校验：`--sha256 <hex>` > `<包>.sha256` > 没有就不校验。
///
/// 校验的是**传递过程**：离线包要经 U 盘 / 内网传输，损坏或拿错包的概率比直连下载高。
/// 没有校验依据时不拦（自建包的场景很常见），但会记一条日志。
fn verify_local_pkg(
    pkg: &str,
    data: &[u8],
    sha256: Option<&str>,
    no_verify: bool,
    log: &str,
) -> Result<(), String> {
    if no_verify {
        log_line(log, "sha256 check skipped per --no-verify");
        return Ok(());
    }
    let expected = match sha256.map(|s| s.trim().to_string()) {
        Some(s) if !s.is_empty() => s,
        _ => {
            let side = format!("{pkg}.sha256");
            match fs::read_to_string(&side) {
                Ok(s) if !s.trim().is_empty() => {
                    // 镜像上的同名文件格式是 "<hex>  <文件名>"，两种都认
                    let first = s.split_whitespace().next().unwrap_or("").to_string();
                    log_line(log, &format!("Reading checksum from: {side}"));
                    first
                }
                _ => {
                    log_line(
                        log,
                        &format!(
                            "{side} not found, skipping sha256 check (specify one with --sha256)"
                        ),
                    );
                    return Ok(());
                }
            }
        }
    };
    let actual = to_hex(&sha2::Sha256::digest(data));
    if !actual.eq_ignore_ascii_case(&expected) {
        return Err(format!(
            "Local package verification failed: sha256 mismatch (expected {expected}, actual {actual}) — the package was corrupted in transit or is the wrong version; add --no-verify if you are sure"
        ));
    }
    Ok(())
}

/// 从本地包准备 stage（离线升级）：读文件 → 校验 → 解包。
fn stage_local_pkg(
    pkg: &str,
    version: &str,
    dir: &Path,
    sha256: Option<&str>,
    no_verify: bool,
    log: &str,
) -> Result<PathBuf, String> {
    let p = std::path::Path::new(pkg);
    if !p.is_file() {
        return Err(format!("Local package not found: {pkg}"));
    }
    let data = fs::read(p).map_err(|e| format!("Failed to read local package {pkg}: {e}"))?;
    if data.is_empty() {
        return Err(format!("Local package is empty: {pkg}"));
    }
    log_line(
        log,
        &format!("Local release package: {pkg} ({} bytes)", data.len()),
    );
    verify_local_pkg(pkg, &data, sha256, no_verify, log)?;
    let stage = unpack_into_stage(&data, version, dir)?;
    // 解包完再看一眼：包里真有二进制吗（空包 / 拿成了外层离线包都会走到这里）
    if !BINS.iter().any(|b| stage.join(b).is_file()) {
        let _ = fs::remove_dir_all(&stage);
        return Err(format!(
            "{pkg} contains no upgradable binaries ({}\n  Did you mistake the outer offline bundle zap-offline-*.tar.gz for the release package? The zap-v*.tar.gz inside it is the release package",
            BINS.join(" / ")
        ));
    }
    Ok(stage)
}

/// `upgrade` 子命令的那堆开关（打包成一个结构体，免得函数签名长到没人敢动）。
struct UpgradeOpts<'a> {
    to: &'a str,
    channel: &'a str,
    force: bool,
    /// 本地发布包路径：给了就是离线升级，不联网
    pkg: Option<&'a str>,
    sha256: Option<&'a str>,
    no_verify: bool,
}

/// `zapupgrade upgrade --to <版本>`（或 `--pkg <本地包>`）：
/// 取包 → 校验 → 走与面板同一套替换流程。
fn cmd_upgrade(opts: &UpgradeOpts<'_>, dir: &Path, log: &str) -> i32 {
    let UpgradeOpts {
        to,
        channel,
        force,
        pkg,
        sha256,
        no_verify,
    } = *opts;
    log_line(log, "==== ZAP system upgrade started (CLI) ====");
    // 离线升级：版本与架构先从文件名认
    let local = pkg.map(|p| -> Result<(String, PkgName), String> {
        let info = parse_pkg_name(p).ok_or_else(|| {
            format!(
                "Cannot parse version info from the file name: {p}\n  Expected format zap-v<version>-linux-<arch>.tar.gz (e.g. zap-v1.2.3-linux-amd64.tar.gz)"
            )
        })?;
        let v = match to.trim() {
            // --to 缺省就是 latest：离线时没有 latest 可查，版本只能来自文件名
            "" | "latest" => info.version.clone(),
            given => {
                let given = given.trim_start_matches('v').to_string();
                if given != info.version {
                    log_line(
                        log,
                        &format!(
                            "Note: --to {given} differs from the version in the file name ({}); --to wins",
                            info.version
                        ),
                    );
                }
                given
            }
        };
        // 架构错了不该等到替换二进制才发现：离线拷错架构的包很常见
        let want = target_arch().unwrap_or("");
        if !want.is_empty() && !info.arch.eq_ignore_ascii_case(want) {
            return Err(format!(
                "Local package is linux-{} but this machine is linux-{want}: architecture mismatch (copy the release package for this architecture)",
                info.arch
            ));
        }
        Ok((v, info))
    });

    let (version, local_pkg) = match local {
        Some(Ok((v, info))) => (v, Some((pkg.unwrap_or_default().to_string(), info))),
        Some(Err(e)) => return fail(log, &format!("Local package is unusable: {e}")),
        None => (String::new(), None),
    };

    let cur = current_version(dir);
    log_line(
        log,
        &format!(
            "Current version: {}",
            if cur.is_empty() {
                "unknown (not installed or zapd not executable)".to_string()
            } else {
                format!("v{cur}")
            }
        ),
    );

    let version = match &local_pkg {
        // 离线：版本取自文件名（或 --to），**不联网查 latest**
        Some(_) => version,
        None => match resolve_version(channel, to) {
            Ok(v) => v,
            Err(e) => {
                log_line(log, &format!("Failed to resolve the target version: {e}"));
                return 1;
            }
        },
    };
    if !force && !cur.is_empty() && !has_update(&cur, &version) {
        log_line(
            log,
            &format!(
                "Already on v{cur}; target v{version} is not newer, nothing to do (use --force to reinstall)"
            ),
        );
        return 0;
    }
    log_line(log, &format!("Target version: v{version}"));

    let stage = match &local_pkg {
        Some((p, _)) => stage_local_pkg(p, &version, dir, sha256, no_verify, log),
        None => download_and_stage(channel, &version, dir, log),
    };
    let stage = match stage {
        Ok(s) => s,
        Err(e) => {
            log_line(
                log,
                &format!(
                    "{}: {e}",
                    if local_pkg.is_some() {
                        "Failed to prepare the local upgrade package"
                    } else {
                        "Failed to download the upgrade package"
                    }
                ),
            );
            return 1;
        }
    };
    log_line(
        log,
        &format!(
            "Upgrade package ready{}: {}",
            if local_pkg.is_some() {
                " (offline)"
            } else {
                ""
            },
            stage.display()
        ),
    );

    let code = run_upgrade(&RunCtx {
        stage: stage.to_string_lossy().into_owned(),
        dir: dir.to_string_lossy().into_owned(),
        log: log.to_string(),
    });
    // 解包目录是一次性的：成功就清掉，失败时保留便于排查
    if code == 0 {
        let _ = fs::remove_dir_all(&stage);
    }
    code
}

/// `zapupgrade rollback`：列出或恢复 `data/upgrade/backup/` 下的历史备份。
fn cmd_rollback(list: bool, to: &Option<String>, dir: &Path, log: &str) -> i32 {
    let root = dir.join("data/upgrade/backup");
    // 目录名形如 {ts}-{version}，ts 定长，字典序即时间序
    let mut entries: Vec<(String, PathBuf)> = fs::read_dir(&root)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
                .collect()
        })
        .unwrap_or_default();
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    if entries.is_empty() {
        log_line(log, &format!("No backups available ({})", root.display()));
        return 1;
    }
    if list {
        log_line(
            log,
            &format!("Available backups ({}, oldest to newest):", root.display()),
        );
        for (name, p) in &entries {
            let bins: Vec<&str> = BINS
                .iter()
                .filter(|b| p.join(b).is_file())
                .copied()
                .collect();
            log_line(log, &format!("  {name}  [{}]", bins.join(", ")));
        }
        return 0;
    }

    let chosen = match to {
        Some(name) => match entries.into_iter().find(|(n, _)| n == name) {
            Some(x) => x,
            None => {
                log_line(
                    log,
                    &format!(
                        "Backup {name} not found (use rollback --list to see available backups)"
                    ),
                );
                return 1;
            }
        },
        // entries 已确认非空
        None => entries.pop().unwrap_or_else(|| unreachable!()),
    };
    log_line(log, &format!("Rolling back to backup: {}", chosen.0));

    // 备份里是否带了数据库快照（与二进制备份同目录，共享回滚生命周期）
    let db_bak = chosen.1.join("zap.db");
    let has_db = db_bak.is_file();

    // 若含数据库快照，先把运行中的服务停下，避免下面覆盖 zap.db 时文件被占用
    if has_db {
        for svc in ["zapexec", "zapd"] {
            let unit = service_unit(svc);
            if unit_managed(&unit) {
                svc_cmd(&["stop", &unit]);
            }
        }
    }

    let mut restored: Vec<&str> = Vec::new();
    for b in BINS {
        let src = chosen.1.join(b);
        if !src.is_file() {
            continue;
        }
        let dst = dir.join(b);
        let tmp = dir.join(format!(".{b}.rollback-new"));
        if fs::copy(&src, &tmp).is_err() {
            let _ = fs::remove_file(&tmp);
            log_line(log, &format!("Failed to restore {b}"));
            return 1;
        }
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
        if fs::rename(&tmp, &dst).is_err() {
            let _ = fs::remove_file(&tmp);
            log_line(log, &format!("Failed to replace {b}"));
            return 1;
        }
        restored.push(b);
    }
    if restored.is_empty() && !has_db {
        log_line(
            log,
            "The backup contains no restorable binaries or database",
        );
        return 1;
    }

    // 恢复数据库快照（VACUUM INTO 产出的单文件，无需 WAL）。恢复前服务已停止，
    // 覆盖后丢弃可能陈旧的 WAL/SHM，避免与新主库不一致。
    if has_db {
        let dst = dir.join("data/zap.db");
        if fs::copy(&db_bak, &dst).is_ok() {
            let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(0o600));
            let _ = fs::remove_file(dir.join("data/zap.db-wal"));
            let _ = fs::remove_file(dir.join("data/zap.db-shm"));
            log_line(log, "Database snapshot restored");
        } else {
            log_line(
                log,
                "Failed to restore the database snapshot; manual intervention required",
            );
            return 1;
        }
    }

    // 与升级同序：zapexec 先、zapd 后；改了二进制或数据库都需重启生效
    for svc in ["zapexec", "zapd"] {
        if !restored.contains(&svc) && !has_db {
            continue;
        }
        let unit = service_unit(svc);
        if !unit_managed(&unit) {
            log_line(
                log,
                &format!(
                    "{unit} is not registered as a system service; the old binaries / database are restored, restart {svc} manually to take effect"
                ),
            );
            continue;
        }
        if svc_cmd(&restart_args(&unit)) {
            log_line(log, &format!("{unit} restarted"));
        } else {
            log_line(
                log,
                &format!("Failed to restart {unit}; manual intervention required"),
            );
            return 1;
        }
    }
    log_line(log, "Rollback complete");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(has_update("1.0.11", "1.0.12"));
        assert!(!has_update("1.0.12", "1.0.12"));
        assert!(!has_update("1.1.0", "1.0.12"));
        // 带 v 前缀 / 非数字尾都容忍
        assert!(has_update("v1.0.11", "v1.0.12-beta"));
        // 无法解析时退化为字符串比较
        assert!(has_update("", "1.0.12"));
        assert!(!has_update("1.0.12", "1.0.12"));
    }

    #[test]
    fn backup_entries_sort_by_name() {
        // 备份目录名 {ts}-{version}，ts 定长 → 字典序即时间序
        let mut names = [
            "1700000000-v1.0.12",
            "1600000000-v1.0.10",
            "1650000000-v1.0.11",
        ];
        names.sort();
        assert_eq!(*names.last().unwrap(), "1700000000-v1.0.12");
    }

    /// 离线升级的元信息**只有文件名**：版本 / 架构全靠它，
    /// 解析错了就会把错的二进制换上去，所以这里把各种形态都钉一遍。
    #[test]
    fn pkg_name_parses() {
        let p = parse_pkg_name("/opt/zap/zap-v1.2.3-linux-amd64.tar.gz").unwrap();
        assert_eq!(p.version, "1.2.3");
        assert_eq!(p.arch, "amd64");

        let p = parse_pkg_name("zap-v1.2.3-linux-arm64.tar.gz").unwrap();
        assert_eq!(p.version, "1.2.3");
        assert_eq!(p.arch, "arm64");

        // 版本号里的 -linux- 不该被当成架构分隔符（rsplit 取最右一段）
        let p = parse_pkg_name("zap-v1.0.0-beta.1-linux-amd64.tar.gz").unwrap();
        assert_eq!(p.version, "1.0.0-beta.1");
        assert_eq!(p.arch, "amd64");

        // 拿错包要认不出：外层离线包、英文包名、光秃秃的 .tar.gz
        assert!(parse_pkg_name("zap-offline-v1.2.3-linux-amd64.tar.gz").is_none());
        assert!(parse_pkg_name("zap-1.2.3.tar.gz").is_none());
        assert!(parse_pkg_name("zap-v.tar.gz").is_none());
    }

    #[test]
    fn target_arch_is_release_arch() {
        let arch = target_arch();
        match std::env::consts::ARCH {
            "x86_64" => assert_eq!(arch.unwrap(), "amd64"),
            "aarch64" => assert_eq!(arch.unwrap(), "arm64"),
            _ => assert!(arch.is_err()),
        }
    }

    #[test]
    fn transient_http_errors_are_retried_but_404_is_not() {
        assert!(is_transient_http_error(
            "Download failed: Network Error: Resource temporarily unavailable (os error 11)"
        ));
        assert!(is_transient_http_error("status code 503"));
        assert!(!is_transient_http_error("status code 404"));
        assert!(!is_transient_http_error("sha256 mismatch"));
    }

    #[test]
    fn release_download_url_for_github_and_mirror() {
        let pkg = "zap-v1.8.3-linux-amd64.tar.gz";
        assert_eq!(
            release_download_url(DEFAULT_CHANNEL, "1.8.3", pkg),
            "https://github.com/zapsh/zap/releases/download/v1.8.3/zap-v1.8.3-linux-amd64.tar.gz"
        );
        // 渠道写法不同（尾斜杠 / 省略 releases）都规范化到同一 GitHub 资产地址
        assert_eq!(
            release_download_url("https://github.com/zapsh/zap/", "1.8.3", pkg),
            "https://github.com/zapsh/zap/releases/download/v1.8.3/zap-v1.8.3-linux-amd64.tar.gz"
        );
        assert_eq!(
            release_download_url("https://github.com/zapsh/zap", "1.8.3", pkg),
            "https://github.com/zapsh/zap/releases/download/v1.8.3/zap-v1.8.3-linux-amd64.tar.gz"
        );
        // 镜像渠道仍然是 channel/<包名>
        assert_eq!(
            release_download_url("https://mirrors.zap.cn/zap/releases/", "1.8.3", pkg),
            "https://mirrors.zap.cn/zap/releases/zap-v1.8.3-linux-amd64.tar.gz"
        );
    }

    /// 升级器的数据库快照必须落到与二进制备份同目录、且内容一致（VACUUM INTO）。
    #[test]
    fn db_backup_before_upgrade_snapshots() {
        let base =
            std::env::temp_dir().join(format!("zap-test-up-{}-{}", std::process::id(), now_secs()));
        let _ = std::fs::remove_dir_all(&base);
        let data = base.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let db = data.join("zap.db");
        {
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.execute_batch("CREATE TABLE t(a); INSERT INTO t VALUES (42);")
                .unwrap();
        }
        let backup_dir = base.join("backup");
        std::fs::create_dir_all(&backup_dir).unwrap();

        // 与升级器同一步：快照 + 与二进制备份同目录
        super::backup_db_before_upgrade(&base, &backup_dir, "");

        let bak = backup_dir.join("zap.db");
        assert!(bak.is_file(), "数据库快照应已生成在与二进制备份同目录");
        let c2 = rusqlite::Connection::open(&bak).unwrap();
        let v: i64 = c2.query_row("SELECT a FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(v, 42, "快照内容应与升级前一致");

        let _ = std::fs::remove_dir_all(&base);
    }
}
