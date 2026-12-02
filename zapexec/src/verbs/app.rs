// SPDX-License-Identifier: AGPL-3.0-only
//! 站点应用（Application Manager）：把 python / nodejs 之类的用户进程托管起来。
//!
//! 设计要点：
//! - **应用永远以站点归属的 unix 用户运行**：一个应用 = 一个 systemd unit，
//!   `[Service] User=<站点用户>`，绝不会以 root 身份启动用户代码
//! - 依赖安装（pip / npm）同样以站点用户身份跑，产物（`.venv` / `node_modules`）归站点用户
//! - 工作目录强制收敛在 `/home/<站点用户>/` 之内，越界直接拒绝
//! - 日志落到站点日志目录下的 `app-<name>.log`（面板可 tail）
//! - 新增应用类型 = `zap_proto::APP_TYPES` 加一项 + 本文件补一个「依赖准备 + 默认命令」分支
//!   + 前端 `web/src/utils/appTypeMeta.ts` 加一条描述（选型说明、占位符、必填项都读它）

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

use serde_json::json;
use zap_proto::{Response, app_type_supported};

use super::env::UV_PYTHON_INSTALL_DIR;
use super::env::uv_bin;
use super::log_line;
use super::root_cmd;

// 运行时版本探测

/// 版本号只允许 `3.11` / `3` / `20` 这种点分数字：它会被拼进命令里
/// （`python3.11 -m venv`），绝不能带空格或 shell 元字符。
fn valid_version(v: &str) -> bool {
    !v.is_empty() && v.len() <= 16 && v.chars().all(|c| c.is_ascii_digit() || c == '.')
}

// 构建阶段的工具链搜索路径

/// 编译型语言（Go / Rust / …）不单列应用类型，统一走「通用」，编译命令由用户自己填。
/// 但构建命令是以站点用户身份跑的，`su` 不继承 zapexec（root）的 PATH：工具链装在
/// `/usr/local/go/bin`、`~/.cargo/bin` 这类目录时，用户在自己终端里敲同一条命令是好的，
/// 面板里却报 command not found。这里把常见目录并进 PATH（只拼真实存在的），
/// 新增一门语言不必再改代码。运行阶段不需要——systemd 起的是产物二进制。
fn build_path_prefix(user: &str) -> String {
    let home = format!("/home/{user}");
    let mut dirs: Vec<String> = Vec::new();
    for dir in [
        "/usr/local/bin".to_string(),
        "/usr/local/go/bin".to_string(),
        format!("{home}/.cargo/bin"),
        format!("{home}/go/bin"),
        format!("{home}/.local/bin"),
    ] {
        if Path::new(&dir).is_dir() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    if dirs.is_empty() {
        return String::new();
    }
    format!("PATH={}:$PATH ", dirs.join(":"))
}

/// 扫目录里形如 `python3.11` 的可执行文件，收集次要版本号（降序去重）
fn scan_python_versions(dir: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut vs: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            let rest = n.strip_prefix("python")?;
            // 只收 `python3.x`（含 `python3`），跳过 python2 / python3-config 之类
            if !rest.starts_with('3') {
                return None;
            }
            if rest != "3" && !rest.starts_with("3.") {
                return None;
            }
            Some(rest.to_string())
        })
        .collect();
    vs.sort();
    vs.dedup();
    vs.reverse();
    vs
}

/// node 版本：系统 node + 常见的多版本安装目录（nvm / n / nodejs 官方包）
fn scan_node_versions() -> Vec<String> {
    let mut vs: Vec<String> = Vec::new();
    // 系统默认 node
    if let Some(v) = node_version_of("node") {
        vs.push(v);
    }
    // 多版本管理器 / 官方分发：每个子目录里的 bin/node
    for base in [
        "/usr/local/n/versions/node",
        "/usr/local/lib/nodejs",
        "/opt/nodejs",
    ] {
        if let Ok(rd) = std::fs::read_dir(base) {
            let mut subs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            subs.sort();
            for p in subs {
                let bin = p.join("bin/node");
                if bin.exists()
                    && let Some(v) = node_version_of(&bin.to_string_lossy())
                {
                    vs.push(v);
                }
            }
        }
    }
    // 各用户 home 下的 nvm（以 root 身份也能读到）
    if let Ok(rd) = std::fs::read_dir("/home") {
        for e in rd.flatten() {
            let nvm = e.path().join(".nvm/versions/node");
            if let Ok(inner) = std::fs::read_dir(&nvm) {
                let mut subs: Vec<PathBuf> = inner.flatten().map(|x| x.path()).collect();
                subs.sort();
                for p in subs {
                    let bin = p.join("bin/node");
                    if bin.exists()
                        && let Some(v) = node_version_of(&bin.to_string_lossy())
                    {
                        vs.push(v);
                    }
                }
            }
        }
    }
    // node 只认大版本（18 / 20 / 22）
    let mut major: Vec<String> = vs
        .iter()
        .filter_map(|v| v.split('.').next())
        .map(|s| s.to_string())
        .collect();
    major.sort();
    major.dedup();
    major.reverse();
    major
}

fn node_version_of(bin: &str) -> Option<String> {
    let o = std::process::Command::new(bin)
        .arg("--version")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&o.stdout).to_string();
    let t = text.trim().trim_start_matches('v');
    if t.is_empty() || !t.chars().next()?.is_ascii_digit() {
        return None;
    }
    Some(t.to_string())
}

/// `app.runtimes`：返回服务器上已安装的版本，供部署向导下拉
pub async fn runtimes() -> Response {
    blocking(move || {
        let mut py = scan_python_versions("/usr/bin");
        py.extend(scan_python_versions("/usr/local/bin"));
        // uv 管理的解释器也要列出来（系统 /usr/bin 下没有对应二进制）
        if let Some(v) = super::env::detect_python().get("versions")
            && let Some(arr) = v.as_array()
        {
            for item in arr {
                if let Some(ver) = item.get("version").and_then(|x| x.as_str()) {
                    py.push(ver.to_string());
                }
            }
        }
        py.sort();
        py.dedup();
        py.reverse();
        let data = json!({
        "python": py,
        "nodejs": scan_node_versions(),
        });
        Ok(Response::ok("运行时版本探测完成", Some(data)))
    })
    .await
}

// 校验

/// 应用名：只允许 systemd unit 名安全字符集（也决定 unit 文件名）
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// unix 用户名：小写开头，且**不允许 root**
fn valid_user(u: &str) -> bool {
    !u.is_empty()
        && u != "root"
        && u.len() <= 32
        && u.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && u.starts_with(|c: char| c.is_ascii_lowercase())
}

/// unit 是逐行解析的：任何写进去的字段都不能含换行，否则等于给用户一个
/// 「追加任意 systemd 指令」的口子（`ExecStart=` 后面再塞一行 `ExecStart=` 之类）
fn no_newline(s: &str) -> bool {
    !s.contains('\n') && !s.contains('\r')
}

fn systemd_quote(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// 工作目录必须真实存在，且落在站点用户的家目录之内
fn check_workdir(workdir: &str, owner: &str) -> Result<PathBuf, String> {
    if !workdir.starts_with('/') {
        return Err("工作目录必须是绝对路径".to_string());
    }
    let home = format!("/home/{owner}");
    let p = PathBuf::from(workdir);
    let real = p
        .canonicalize()
        .map_err(|_| format!("工作目录不存在或不可访问：{workdir}"))?;
    let home_real = PathBuf::from(&home)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(&home));
    if !real.starts_with(&home_real) {
        return Err(format!("工作目录必须在 {home} 之内"));
    }
    Ok(real)
}

/// 越权防护（defense-in-depth）：普通用户部署的应用，其运行账号必须等于请求方本人，
/// 否则可借 `owner_user` 把应用以他人站点用户身份拉起（跨站点篡改 / 提权）。
/// 管理员（`skip_owner_check`）不受此约束（但其站点归属仍由 zapd 校验）。
fn ensure_owner_matches(
    owner_user: &str,
    requester: &Option<String>,
    skip_owner_check: bool,
) -> Result<(), String> {
    if skip_owner_check {
        return Ok(());
    }
    match requester.as_deref() {
        Some(r) if r == owner_user => Ok(()),
        _ => Err("应用必须以请求方本人的站点用户部署（owner_user 与请求用户不一致）".to_string()),
    }
}

/// 应用日志超过这个体积就在重新部署时归档一份（100 MB）
const APP_LOG_MAX_BYTES: u64 = 100 * 1024 * 1024;

/// 面板部署的应用 unit 都落在这里（见 `unit_path`），也是 `installed()` 唯一的扫描目录
const UNIT_DIR: &str = "/etc/systemd/system";
/// unit 名前缀：`zap-app-{site_id}-{name}.service`
const UNIT_PREFIX: &str = "zap-app-";

fn unit_name(site_id: i64, name: &str) -> String {
    format!("{UNIT_PREFIX}{site_id}-{name}.service")
}

fn unit_path(site_id: i64, name: &str) -> PathBuf {
    PathBuf::from(UNIT_DIR).join(unit_name(site_id, name))
}

/// 反解 unit 文件名 → `(site_id, 应用名)`。站点号非正或应用名不合法（即不是面板装的）
/// 一律 `None`，让调用方跳过目录里其它陌生文件。
fn parse_unit_file(fname: &str) -> Option<(i64, &str)> {
    let rest = fname.strip_prefix(UNIT_PREFIX)?.strip_suffix(".service")?;
    let (site, name) = rest.split_once('-')?;
    let site_id: i64 = site.parse().ok()?;
    if site_id <= 0 || !valid_name(name) {
        return None;
    }
    Some((site_id, name))
}

// 以站点用户身份执行命令

/// 解析表单「环境变量」（每行 `KEY=VALUE`，空行与 `#` 开头视为注释）。
/// 只收合法变量名，值原样保留；平台自己占用的几个名字忽略——一行 `HOME=` 会把
/// 切身份和 uv 找解释器全带偏，`ZAP_RUN_*` 是命令传递通道，更不能被覆盖。
fn env_pairs(env: &str) -> Vec<(String, String)> {
    env.lines()
        .filter_map(|line| {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                return None;
            }
            let (k, v) = t.split_once('=')?;
            let k = k.trim();
            let valid = !k.is_empty()
                && k.chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !valid || matches!(k, "HOME" | "PATH" | "ZAP_RUN_USER" | "ZAP_RUN_CMD") {
                return None;
            }
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

/// 以 `user` 身份在 `workdir` 下执行一条 shell。root 端只负责切身份，不留 shell 注入面
/// （命令通过环境变量传递，不做字符串拼接）。
fn run_as(user: &str, workdir: &Path, cmd: &str) -> Result<(bool, String), String> {
    let bash = if Path::new("/bin/bash").exists() {
        "/bin/bash"
    } else {
        "/bin/sh"
    };
    let mut c = root_cmd(bash);
    c.arg("-c")
        .arg(format!(
            "if command -v runuser >/dev/null 2>&1; then \
               exec runuser -u \"$ZAP_RUN_USER\" -- {bash} -c \"$ZAP_RUN_CMD\"; \
             fi; \
             exec su -s {bash} -c \"$ZAP_RUN_CMD\" \"$ZAP_RUN_USER\""
        ))
        .env("ZAP_RUN_USER", user)
        .env("ZAP_RUN_CMD", cmd)
        .env("HOME", format!("/home/{user}"))
        // uv 默认只看执行者家目录：带上共享解释器目录，站点用户建 .venv
        // 时才能找到 root 统一安装的 Python 版本（目录本身只读）。
        .env("UV_PYTHON_INSTALL_DIR", UV_PYTHON_INSTALL_DIR)
        .current_dir(workdir);
    let out = c.output().map_err(|e| format!("执行命令失败: {e}"))?;
    let merged = if out.status.success() {
        String::from_utf8_lossy(&out.stdout).to_string()
    } else {
        let mut s = String::from_utf8_lossy(&out.stdout).to_string();
        s.push_str(&String::from_utf8_lossy(&out.stderr));
        s
    };
    Ok((out.status.success(), merged))
}

/// 把可能很长的命令输出裁剪到末尾 N 个字符，避免一次性把 npm/pip 的万字输出灌进部署日志。
/// 诊断时真正有用的报错通常在尾部，故保留末尾。
fn clip(s: &str) -> String {
    const MAX: usize = 4000;
    let n: usize = s.chars().count();
    if n <= MAX {
        return s.to_string();
    }
    let skip = n - MAX;
    format!(
        "…（前 {skip} 字符已省略）\n{}",
        s.chars().skip(skip).collect::<String>()
    )
}

/// 部署被取消时 `app_deploy_stop` 写下的哨兵文案：所有步骤失败/返回时据此判断是否已取消。
const DEPLOY_CANCELED: &str = "部署已取消";

/// 把 `log` 路径的 `.log` 后缀换成 `ext`（同目录下生成 `.pid` / `.cancel` 哨兵）。
fn swap_ext(log: &str, ext: &str) -> String {
    if let Some(s) = log.strip_suffix(".log") {
        format!("{s}.{ext}")
    } else {
        format!("{log}.{ext}")
    }
}

/// 部署任务日志会被三方写入：zapexec(root)、zapd(面板用户)、站点用户
/// （`run_as_stream` 里 `( cmd ) >> log` 的重定向以站点用户身份执行）。
/// 这里以 root 预创建并放开为 0o666，同时**逐层给日志路径的祖先目录补 `o+x`（穿越位）**——
/// 否则这些目录若落在受限 home 内（如开发机 `/home/zap` 为 0700），站点用户无 `x` 位便无法
/// 访问日志文件，表现为 `( cmd ) >> log` 报 `Permission denied`，git/npm 输出全丢、失败原因
/// 与 `__ZAP_DONE__` 完成标记都写不进日志。
fn prepare_task_log(log: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = std::path::Path::new(log);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
        // 逐层确保 others 有执行(x)位，让站点用户能穿透到日志文件。
        // 只加 x 不加 w/r，不开放目录的写/列读权限。
        let mut cur = Some(parent.to_path_buf());
        while let Some(mut p) = cur {
            if let Ok(meta) = std::fs::metadata(&p) {
                let mode = meta.permissions().mode();
                if mode & 0o001 == 0 {
                    let _ =
                        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode | 0o001));
                }
            }
            if !p.pop() {
                break;
            }
            cur = Some(p);
        }
    }
    if !path.exists() {
        let _ = std::fs::write(path, "");
    }
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666));
}

/// 部署任务是否被请求取消：zapd 的 `AppDeployStop` 会写 `<log>.cancel` 哨兵。
fn deploy_canceled(log: &str) -> bool {
    std::path::Path::new(&swap_ext(log, "cancel")).exists()
}

/// 以站点用户身份跑一条命令，输出**实时追加**到 `log` 文件（前端 WebSocket 边跑边看）；
/// 命令以 `setsid` 自立进程组，当前子进程 pid 写入 `pid_path`，便于 `AppDeployStop`
/// 按进程组 `kill(-pid)` 整组终止（git clone / npm install 这类分钟级任务需要可中断）。
/// 返回命令是否成功退出；若进程是被取消信号打死的且已取消，返回 `Err(DEPLOY_CANCELED)`。
fn run_as_stream(
    log: &str,
    user: &str,
    workdir: &Path,
    cmd: &str,
    pid_path: &str,
    env: &str,
) -> Result<bool, String> {
    let bash = if Path::new("/bin/bash").exists() {
        "/bin/bash"
    } else {
        "/bin/sh"
    };
    // 把用户命令包进子 shell，确保末尾的重定向对整个复合命令生效；
    // 日志路径做单引号转义，避免路径里出现引号 / 空格 / 特殊字符破坏命令。
    let safe = log.replace('\\', "\\\\").replace('\'', "'\\''");
    let redirected = format!("( {cmd} ) >> '{safe}' 2>&1");
    let mut c = root_cmd(bash);
    c.arg("-c")
        .arg(format!(
            "if command -v runuser >/dev/null 2>&1; then \
               exec runuser -u \"$ZAP_RUN_USER\" -- {bash} -c \"$ZAP_RUN_CMD\" 2>> '{safe}'; \
             fi; \
             exec su -s {bash} -c \"$ZAP_RUN_CMD\" \"$ZAP_RUN_USER\" 2>> '{safe}'"
        ))
        .env("ZAP_RUN_USER", user)
        .env("ZAP_RUN_CMD", redirected)
        .env("HOME", format!("/home/{user}"))
        .env("UV_PYTHON_INSTALL_DIR", UV_PYTHON_INSTALL_DIR)
        .current_dir(workdir);
    // 表单里的环境变量也带进依赖安装与构建命令：静态站点不起进程，env 只有在这一步
    // 才有意义（VitePress / vite 构建期读 VITE_*、NODE_ENV）。
    for (k, v) in env_pairs(env) {
        c.env(k, v);
    }
    // 自立进程组（setsid）：取消时 `kill(-pid)` 才能精准只杀本步的子树，
    // 不会误伤 zapexec 主进程或其它并发任务。
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = c.spawn().map_err(|e| format!("启动命令失败: {e}"))?;
    // 记录当前步骤的进程组 leader pid，供取消逻辑整组终止
    let _ = std::fs::write(pid_path, child.id().to_string());
    let out = child.wait().map_err(|e| format!("等待命令失败: {e}"))?;
    if !out.success() && !deploy_canceled(log) {
        // 失败时把退出码落进日志：上游只报"git 拉取失败"这类笼统信息，
        // 退出码（如 127=命令不存在、128=git 致命错误）是关键排查线索。
        let code = out
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "被信号终止".to_string());
        log_line(log, &format!("（命令退出码：{code}）"));
    }
    if !out.success() && deploy_canceled(log) {
        return Err(DEPLOY_CANCELED.to_string());
    }
    Ok(out.success())
}

fn systemctl(args: &[&str]) -> Result<(bool, String), String> {
    let mut c = root_cmd("/usr/bin/systemctl");
    let out = c
        .args(args)
        .output()
        .map_err(|e| format!("systemctl 执行失败: {e}"))?;
    let s = if out.status.success() {
        String::from_utf8_lossy(&out.stdout).to_string()
    } else {
        let mut s = String::from_utf8_lossy(&out.stdout).to_string();
        s.push_str(&String::from_utf8_lossy(&out.stderr));
        s
    };
    Ok((out.status.success(), s.trim().to_string()))
}

// 类型相关：依赖准备 + 默认启动命令

/// 安装依赖（以站点用户身份）。返回人类可读的进度说明。
/// python 解释器：指定版本时用 `python3.11`，否则用系统默认 `python3`
fn python_bin(version: &str) -> String {
    if version.is_empty() {
        return "python3".to_string();
    }
    if version == "3" {
        return "python3".to_string();
    }
    format!("python{version}")
}

/// Python 项目要不要补装 WSGI/ASGI 服务器，装哪个。
///
/// 返回 `None` = 不需要（普通脚本，直接 `python3 app.py` 就行）。
/// ASGI（FastAPI）用 uvicorn，其余（Flask / Django / 裸 WSGI）用 gunicorn。
fn server_pkg(entry: &str, src: &str, req: &str) -> Option<&'static str> {
    let entry = entry.trim();
    let is_asgi = src.contains("FastAPI(")
        || req.to_lowercase().contains("fastapi")
        || entry.contains("uvicorn");
    let needs_server = entry.contains(':')
        || (entry.ends_with(".py") && (src.contains("Flask(") || src.contains("FastAPI(")));
    if !needs_server {
        return None;
    }
    Some(if is_asgi { "uvicorn" } else { "gunicorn" })
}

// 依赖安装：用哪个管理器、怎么拼命令

/// Node 侧包管理器。选错不是「慢一点」而是「装不上」：`npm ci` 没有 package-lock.json
/// 直接报错，`pnpm install --frozen-lockfile` 缺 pnpm-lock.yaml 同理，
/// 所以判定依据必须是仓库里的证据（packageManager / 锁文件），而不是机器上装了啥。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodePm {
    Npm,
    Pnpm,
    Yarn,
    Bun,
}

impl NodePm {
    fn bin(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Yarn => "yarn",
            Self::Bun => "bun",
        }
    }

    /// 有对应锁文件就冻结安装（可复现），没有才放开版本解析
    fn install_args(self, workdir: &Path) -> &'static str {
        let locked = match self {
            Self::Npm => {
                workdir.join("package-lock.json").is_file()
                    || workdir.join("npm-shrinkwrap.json").is_file()
            }
            Self::Pnpm => workdir.join("pnpm-lock.yaml").is_file(),
            Self::Yarn => workdir.join("yarn.lock").is_file(),
            Self::Bun => workdir.join("bun.lockb").is_file() || workdir.join("bun.lock").is_file(),
        };
        match (self, locked) {
            (Self::Npm, true) => "ci",
            (Self::Pnpm, true) | (Self::Bun, true) => "install --frozen-lockfile",
            (Self::Yarn, true) if yarn_lock_is_v1(workdir) => "install --frozen-lockfile",
            // berry（v2+）用 --immutable，v1 不认这个参数
            (Self::Yarn, true) => "install --immutable",
            (Self::Npm, false) | (Self::Pnpm, false) | (Self::Yarn, false) | (Self::Bun, false) => {
                "install"
            }
        }
    }
}

/// yarn v1 与 berry（v2+）的锁文件格式不同，冻结参数也不同：
/// berry 首行是 `__metadata:`，v1 是 `# yarn lockfile v1`。读首行即可判定。
fn yarn_lock_is_v1(workdir: &Path) -> bool {
    let head = std::fs::read_to_string(workdir.join("yarn.lock")).unwrap_or_default();
    match head.lines().next() {
        Some(l) => !l.starts_with("__metadata:"),
        // 读不到内容时按 v1 处理：v1 仓库仍占多数
        None => true,
    }
}

/// `packageManager`（corepack 约定，形如 `pnpm@9.1.0`）是项目最明确的自述，优先于锁文件
fn pm_from_manifest(workdir: &Path) -> Option<NodePm> {
    let raw = std::fs::read_to_string(workdir.join("package.json")).ok()?;
    let name = serde_json::from_str::<serde_json::Value>(&raw)
        .ok()?
        .get("packageManager")?
        .as_str()?
        .split('@')
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    match name.as_str() {
        "npm" => Some(NodePm::Npm),
        "pnpm" => Some(NodePm::Pnpm),
        "yarn" => Some(NodePm::Yarn),
        "bun" => Some(NodePm::Bun),
        _ => None,
    }
}

/// 该用哪个包管理器，以及凭什么这么判（第二个返回值进部署日志，方便排查「为什么不是我以为的」）
fn detect_node_pm(workdir: &Path) -> Option<(NodePm, &'static str)> {
    if !workdir.join("package.json").is_file() {
        return None;
    }
    if let Some(pm) = pm_from_manifest(workdir) {
        return Some((pm, "package.json 的 packageManager"));
    }
    if workdir.join("bun.lockb").is_file() || workdir.join("bun.lock").is_file() {
        return Some((NodePm::Bun, "bun.lock / bun.lockb"));
    }
    if workdir.join("pnpm-lock.yaml").is_file() {
        return Some((NodePm::Pnpm, "pnpm-lock.yaml"));
    }
    if workdir.join("yarn.lock").is_file() {
        return Some((NodePm::Yarn, "yarn.lock"));
    }
    if workdir.join("package-lock.json").is_file() || workdir.join("npm-shrinkwrap.json").is_file()
    {
        return Some((NodePm::Npm, "package-lock.json"));
    }
    Some((NodePm::Npm, "只有 package.json，无锁文件"))
}

/// 管理器可能装在哪：`run_as` 走 `su`，不继承 zapexec 的 PATH，所以按目录找绝对路径，
/// 而不是赌 `command not found`。fnm 的版本目录里通常还放着 corepack 与全局 npm 包。
fn pm_search_dirs(owner: &str, version: &str) -> Vec<PathBuf> {
    let home = format!("/home/{owner}");
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(p) = super::env::node_bin_for(version)
        && let Some(d) = p.parent()
    {
        dirs.push(d.to_path_buf());
    }
    for d in [
        "/usr/local/bin",
        "/usr/bin",
        &format!("{home}/.bun/bin"),
        &format!("{home}/.npm-global/bin"),
        &format!("{home}/.local/bin"),
        "/opt/yarn/bin",
    ] {
        let p = PathBuf::from(d);
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    dirs
}

fn find_in_dirs(bin: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter().map(|d| d.join(bin)).find(|p| p.is_file())
}

/// 拼出 node 侧依赖安装命令，返回 (命令, 日志说明)；命令为空 = 没有 package.json，不用装。
/// 机器上找不到判定出的管理器时退回 npm 并写明原因：直接失败对用户没有可操作性，
/// 换 npm 至少能装出来；真要按原管理器装，日志会告诉他该执行什么（或改用自定义依赖命令）。
fn node_deps_cmd(workdir: &Path, owner: &str, version: &str) -> Result<(String, String), String> {
    let Some((pm, why)) = detect_node_pm(workdir) else {
        return Ok((String::new(), String::new()));
    };
    let dirs = pm_search_dirs(owner, version);
    let (used, bin_path, note) = match find_in_dirs(pm.bin(), &dirs) {
        Some(p) => (pm, p, format!("按 {} 安装依赖（依据：{why}）", pm.bin())),
        None => {
            let npm = find_in_dirs("npm", &dirs)
                .ok_or_else(|| format!("机器上既找不到 {} 也找不到 npm，无法安装依赖", pm.bin()))?;
            let bin = pm.bin();
            (
                NodePm::Npm,
                npm,
                format!(
                    "仓库用 {bin}（{why}），但机器上找不到 {bin}：本次退回 npm 安装。 \
                     要按 {bin} 安装，请管理员执行 corepack enable {bin}，\
                     或在「自定义依赖命令」里填 `npx {bin}@latest install`"
                ),
            )
        }
    };
    // node 也得在 PATH 里：npm/pnpm 都是 `#!/usr/bin/env node` 的脚本
    let prefix =
        match super::env::node_bin_for(version).and_then(|p| p.parent().map(Path::to_path_buf)) {
            Some(d) => format!("PATH={}:$PATH ", d.display()),
            None => String::new(),
        };
    Ok((
        format!(
            "{prefix}{} {}",
            bin_path.display(),
            used.install_args(workdir)
        ),
        note,
    ))
}

/// 自定义依赖命令优先于一切探测：pnpm workspace、`--without dev`、私有源、
/// `requirements-prod.txt` 这类项目差异不该靠面板加代码来猜。
fn custom_deps_cmd(deps_cmd: &str, owner: &str) -> String {
    format!("{}{}", build_path_prefix(owner), deps_cmd.trim())
}

/// 跑一条依赖安装命令：失败即中断部署（带取消判定），成功与否都由调用方补一行日志
fn run_deps_cmd(
    task_log: &str,
    owner: &str,
    workdir: &Path,
    pid_path: &str,
    cmd: &str,
    env: &str,
) -> Result<(), String> {
    log_line(task_log, &format!("开始安装依赖（{cmd}）…\n"));
    if !run_as_stream(task_log, owner, workdir, cmd, pid_path, env)? {
        if deploy_canceled(task_log) {
            return Err(DEPLOY_CANCELED.to_string());
        }
        return Err(format!("依赖安装失败（{cmd}）"));
    }
    Ok(())
}

struct PrepareDepsArgs<'a> {
    task_log: &'a str,
    app_type: &'a str,
    version: &'a str,
    create_venv: bool,
    workdir: &'a Path,
    owner: &'a str,
    install: bool,
    /// 非空 = 用户指定的依赖安装命令，跳过一切自动探测
    deps_cmd: &'a str,
    entry: &'a str,
    pid_path: &'a str,
    /// 表单「环境变量」原文，透传给依赖安装命令
    env: &'a str,
}

fn prepare_deps(a: PrepareDepsArgs) -> Result<String, String> {
    let PrepareDepsArgs {
        task_log,
        app_type,
        version,
        create_venv,
        workdir,
        owner,
        install,
        deps_cmd,
        entry,
        pid_path,
        env,
    } = a;
    let mut log = String::new();
    // 写了自定义依赖命令就等于要装依赖：别让「开关没拨」把用户的输入静默吞掉
    let install = install || !deps_cmd.trim().is_empty();
    let custom = !deps_cmd.trim().is_empty();
    match app_type {
        "python" => {
            let venv = workdir.join(".venv");
            let need_venv = create_venv || install;
            let req = workdir.join("requirements.txt");
            let uv = uv_bin();

            // 明确要求建环境、或要装依赖时都要有 .venv。
            // 优先 uv：它能按指定版本现拉一个解释器，不依赖系统装没装 pythonX-venv。
            if need_venv && !venv.join("bin/python").exists() {
                // 指定版本时先确保共享目录里有该解释器（root 补装）：
                // 共享目录站点用户只读，缺版本时他们自己装不进去。
                if !version.is_empty() && uv.is_some() {
                    super::env::ensure_python_shared(version)?;
                }
                let (cmd, how) = match &uv {
                    Some(uv) => {
                        if version.is_empty() {
                            (format!("{uv} venv .venv"), "uv（默认版本）".to_string())
                        } else {
                            (
                                format!("{uv} venv --python {version} .venv"),
                                format!("uv --python {version}"),
                            )
                        }
                    }
                    None => {
                        let py = python_bin(version);
                        (format!("{py} -m venv .venv"), format!("{py} -m venv"))
                    }
                };
                if !run_as_stream(task_log, owner, workdir, &cmd, pid_path, env)? {
                    if deploy_canceled(task_log) {
                        return Err(DEPLOY_CANCELED.to_string());
                    }
                    return Err(format!("创建虚拟环境失败（{cmd}）"));
                }
                log.push_str(&format!("已创建 .venv（{how}）\n"));
            }
            if install {
                if custom {
                    let cmd = custom_deps_cmd(deps_cmd, owner);
                    run_deps_cmd(task_log, owner, workdir, pid_path, &cmd, env)?;
                    log.push_str("依赖安装完成（自定义依赖命令）\n");
                } else if req.exists() {
                    // 装依赖：uv pip > .venv/bin/pip > ensurepip 兜底。
                    // 早先固定走 .venv/bin/pip，而很多发行版的 venv 里压根没 pip
                    // （缺 pythonX-venv），于是直接 `.venv/bin/pip: No such file`。
                    let cmd = match &uv {
                        Some(uv) => format!(
                            "VIRTUAL_ENV={} {uv} pip install -r requirements.txt",
                            venv.to_string_lossy()
                        ),
                        None if venv.join("bin/pip").exists() => {
                            ".venv/bin/pip install -r requirements.txt".to_string()
                        }
                        None => {
                            // venv 里没 pip：先补装，再走 pip
                            let (ok, out) =
                                run_as(owner, workdir, ".venv/bin/python -m ensurepip --upgrade")?;
                            if !ok {
                                return Err(format!(
                                    "虚拟环境里没有 pip，且 ensurepip 失败：{out}\\n\
                                     建议安装 uv（curl -LsSf https://astral.sh/uv/install.sh | sh），\\
                                     或给系统补上 pythonX-venv"
                                ));
                            }
                            ".venv/bin/pip install -r requirements.txt".to_string()
                        }
                    };
                    run_deps_cmd(task_log, owner, workdir, pid_path, &cmd, env)?;
                    log.push_str(if uv.is_some() {
                        "依赖安装完成（uv pip install -r requirements.txt）\n"
                    } else {
                        "依赖安装完成（pip install -r requirements.txt）\n"
                    });
                } else if let Some(uv) = uv.as_deref().filter(|_| workdir.join("uv.lock").is_file())
                {
                    // uv 项目：认 uv.lock，装进项目内的 .venv
                    let cmd = format!("{uv} sync");
                    run_deps_cmd(task_log, owner, workdir, pid_path, &cmd, env)?;
                    log.push_str("依赖安装完成（uv sync，依据 uv.lock）\n");
                } else if let Some(uv) = uv
                    .as_deref()
                    .filter(|_| workdir.join("pyproject.toml").is_file())
                {
                    // 只有 pyproject.toml：取 [project] 依赖，不构建本地包、不改写仓库文件。
                    // poetry / pipenv 各有各的环境语义，那类项目交给「自定义依赖命令」
                    let cmd = format!(
                        "VIRTUAL_ENV={} {uv} pip install -r pyproject.toml",
                        venv.to_string_lossy()
                    );
                    run_deps_cmd(task_log, owner, workdir, pid_path, &cmd, env)?;
                    log.push_str("依赖安装完成（uv pip install -r pyproject.toml）\n");
                } else {
                    log.push_str(
                        "未发现 requirements.txt / uv.lock / pyproject.toml，已跳过依赖安装；\
                         需要别的装法就填「自定义依赖命令」\n",
                    );
                }
            }
            // 需要生产级服务器但 venv 里没有 → 自动补装，
            // 别让用户为了能部署去改 requirements.txt。
            if venv.join("bin/python").exists() {
                let src = if !entry.is_empty() && !entry.contains(':') {
                    std::fs::read_to_string(workdir.join(entry)).unwrap_or_default()
                } else {
                    String::new()
                };
                let req_txt = std::fs::read_to_string(&req).unwrap_or_default();
                if let Some(pkg) = server_pkg(entry, &src, &req_txt)
                    && !venv.join(format!("bin/{pkg}")).exists()
                {
                    let cmd = match &uv {
                        Some(uv) => format!(
                            "VIRTUAL_ENV={} {uv} pip install {pkg}",
                            venv.to_string_lossy()
                        ),
                        _ if venv.join("bin/pip").exists() => {
                            format!(".venv/bin/pip install {pkg}")
                        }
                        _ => String::new(),
                    };
                    if !cmd.is_empty() {
                        match run_as(owner, workdir, &cmd) {
                                Ok((true, _)) => log.push_str(&format!("已自动安装 {pkg}\n")),
                                Ok((false, out)) => log.push_str(&format!(
                                    "自动安装 {pkg} 失败（可写进 requirements.txt 或自定义启动命令）：{out}\n"
                                )),
                                Err(e) => log.push_str(&format!("自动安装 {pkg} 出错：{e}\n")),
                            }
                    }
                }
            }
        }
        // node 侧与静态站点走同一套：静态站点现在大量用 yarn / pnpm / bun 构建，
        // 写死 npm 会在只有 yarn.lock 的仓库上直接炸（npm ci 要求 package-lock.json）
        "nodejs" | "static" => {
            if !install {
                return Ok(log);
            }
            let (cmd, note) = if custom {
                (custom_deps_cmd(deps_cmd, owner), String::new())
            } else {
                node_deps_cmd(workdir, owner, version)?
            };
            if cmd.is_empty() {
                log.push_str("未发现 package.json，已跳过依赖安装\n");
                return Ok(log);
            }
            if !note.is_empty() {
                log.push_str(&format!("{note}\n"));
            }
            run_deps_cmd(task_log, owner, workdir, pid_path, &cmd, env)?;
            log.push_str("依赖安装完成\n");
        }
        "generic" => {
            // 通用型不猜依赖：构建与启动命令都由用户填，编译型语言（Go / Rust 等）也从这里走
            // （`go build` / `cargo build` 自己会拉），面板再猜一次 go.mod / Cargo.toml
            // 只是多一处会猜错的代码。例外：用户明确写了自定义依赖命令，那就照办。
            if custom {
                let cmd = custom_deps_cmd(deps_cmd, owner);
                run_deps_cmd(task_log, owner, workdir, pid_path, &cmd, env)?;
                log.push_str("依赖安装完成（自定义依赖命令）\n");
            }
            return Ok(log);
        }
        _ => {}
    }
    // npm 11 起默认跳过未批准的 install 脚本（install-scripts 白名单机制），
    // 这类告警不影响安装成功（@parcel/watcher / esbuild 等通过 optionalDependencies
    // 自带预编译二进制）。检测到时在日志里给出为什么跳过、以及如何消除告警。
    if let Ok(content) = std::fs::read_to_string(task_log)
        && content.contains("npm warn install-scripts")
    {
        log.push_str(&build_install_scripts_hint(&content));
    }
    Ok(log)
}

/// 从任务日志里找出被 npm 11 跳过 install 脚本的包（形如 `@parcel/watcher@2.6.0`），
/// 生成一段中文提示 + 可直接复制进 package.json 的 `allowScripts` 片段。
fn build_install_scripts_hint(content: &str) -> String {
    let mut pkgs: Vec<String> = Vec::new();
    for line in content.lines() {
        if let Some(rest) = line.split_once("npm warn install-scripts") {
            // 形如：`  @parcel/watcher@2.6.0 (install: node scripts/build-from-source.js)`
            if let Some(tok) = rest.1.split_whitespace().next()
                && tok.contains('@')
                && !tok.starts_with('(')
            {
                pkgs.push(tok.to_string());
            }
        }
    }
    if pkgs.is_empty() {
        return String::new();
    }
    let mut msg = String::from(
        "提示：npm 11 默认跳过未批准 install 脚本（install-scripts 白名单），本次跳过了：",
    );
    msg.push_str(&pkgs.join("、"));
    msg.push_str(
        "。这些包通常通过 optionalDependencies 自带预编译二进制，一般不影响运行。\n\
         若想消除该告警，可在 package.json 增加：\n  \"allowScripts\": { ",
    );
    let entries: Vec<String> = pkgs.iter().map(|p| format!("\"{p}\": true")).collect();
    msg.push_str(&entries.join(", "));
    msg.push_str(" }\n或运行：npm install-scripts approve <包名>\n");
    msg
}

/// 推导默认启动命令（用户填了 `command` 就不走这里）
fn default_command(
    app_type: &str,
    workdir: &Path,
    entry: &str,
    port: i64,
    version: &str,
) -> Result<String, String> {
    // node 优先用 fnm 装的对应版本（绝对路径），免得 unit 跑成系统默认那一个
    let node = super::env::node_bin_for(version)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "node".to_string());
    match app_type {
        "python" => {
            let venv_py = workdir.join(".venv/bin/python");
            let py = if venv_py.exists() {
                workdir
                    .join(".venv/bin/python")
                    .to_string_lossy()
                    .to_string()
            } else {
                "python3".to_string()
            };
            // 未填入口：按常见文件名探测，别生成一条 `python3 ` 空命令
            let entry = if entry.is_empty() {
                [
                    "app.py",
                    "main.py",
                    "wsgi.py",
                    "manage.py",
                    "run.py",
                    "server.py",
                ]
                .iter()
                .find(|f| workdir.join(f).exists())
                .map(|f| f.to_string())
                .ok_or_else(|| {
                    "未找到入口：请填写入口（如 app.py、wsgi:app），或在「启动命令」里自定义"
                        .to_string()
                })?
            } else {
                entry.to_string()
            };
            // 是 .py 文件时，尽量走生产级服务器：Flask / FastAPI + gunicorn / uvicorn
            if entry.ends_with(".py") {
                let module = entry.trim_end_matches(".py").to_string();
                let src = std::fs::read_to_string(workdir.join(&entry)).unwrap_or_default();
                let gunicorn = workdir.join(".venv/bin/gunicorn");
                let uvicorn = workdir.join(".venv/bin/uvicorn");
                if (src.contains("Flask(") || src.contains("FastAPI(")) && gunicorn.exists() {
                    return Ok(format!(
                        "{} -b 127.0.0.1:{} {}:app",
                        gunicorn.to_string_lossy(),
                        port,
                        module
                    ));
                }
                if src.contains("FastAPI(") && uvicorn.exists() {
                    return Ok(format!(
                        "{} --host 127.0.0.1 --port {} {}:app",
                        uvicorn.to_string_lossy(),
                        port,
                        module
                    ));
                }
            }
            if entry.contains(':') {
                // module:app 形态：优先 gunicorn，其次 uvicorn
                let gunicorn = workdir.join(".venv/bin/gunicorn");
                let uvicorn = workdir.join(".venv/bin/uvicorn");
                if gunicorn.exists() {
                    return Ok(format!(
                        "{} -b 127.0.0.1:{} {}",
                        gunicorn.to_string_lossy(),
                        port,
                        entry
                    ));
                }
                if uvicorn.exists() {
                    return Ok(format!(
                        "{} --host 127.0.0.1 --port {} {}",
                        uvicorn.to_string_lossy(),
                        port,
                        entry
                    ));
                }
                return Err("入口是 `模块:应用` 形态，需要 gunicorn 或 uvicorn：\\
                     部署时已尝试自动安装但没装上（见部署日志），\\
                     请把它写进 requirements.txt，或在「启动命令」里自定义"
                    .to_string());
            }
            Ok(format!("{py} {entry}"))
        }
        "nodejs" => {
            if !entry.is_empty() {
                return Ok(format!("{node} {entry}"));
            }
            // 未填入口：优先 package.json 的 start 脚本，其次常见入口文件
            if let Ok(txt) = std::fs::read_to_string(workdir.join("package.json"))
                && txt.contains("\"start\"")
            {
                return Ok("npm start".to_string());
            }
            for f in ["server.js", "app.js", "index.js", "main.js"] {
                if workdir.join(f).exists() {
                    return Ok(format!("{node} {f}"));
                }
            }
            Err("未找到入口：请填写入口文件（如 server.js）或在「启动命令」里自定义".to_string())
        }
        "generic" => {
            // 通用型没有「入口文件」概念（向导上也不显示这个框），但历史行里存的就是产物
            // 路径——曾经的 go / rust 应用转成通用后 entry 还在，拿它兜底比直接报错好：
            // 那些 unit 本来跑得好好的，不该因为类型下线就重新部署失败。
            let bin = entry.trim();
            if bin.is_empty() {
                return Err(
                    "通用部署必须填写启动命令：解释型如 `java -jar app.jar`；编译型填产物路径 \
                     （如 `./bin/app`），编译命令写在「构建命令」里"
                        .to_string(),
                );
            }
            // systemd 的 ExecStart 不过 shell：绝对路径原样用，相对路径补 `./` 交给
            // WorkingDirectory 解析（用户习惯把产物写成 `./bin/app`，别拼成 `.//bin/app`）
            if bin.starts_with('/') {
                return Ok(bin.to_string());
            }
            Ok(format!("./{}", bin.trim_start_matches("./")))
        }
        _ => Err(format!("不支持的应用类型：{app_type}")),
    }
}

// unit 渲染

struct RenderUnitArgs<'a> {
    site_id: i64,
    name: &'a str,
    owner: &'a str,
    workdir: &'a Path,
    exec: &'a str,
    port: i64,
    env: &'a str,
    log_file: Option<&'a Path>,
}

fn render_unit(a: RenderUnitArgs) -> String {
    let RenderUnitArgs {
        site_id,
        name,
        owner,
        workdir,
        exec,
        port,
        env,
        log_file,
    } = a;
    let mut u = String::new();
    u.push_str("[Unit]\n");
    u.push_str(&format!("Description=Zap App {name} (site {site_id})\n"));
    u.push_str("After=network.target\n\n");
    u.push_str("[Service]\n");
    u.push_str("Type=simple\n");
    // 关键：用户代码以站点用户身份运行
    u.push_str(&format!("User={owner}\n"));
    u.push_str(&format!("WorkingDirectory={}\n", workdir.to_string_lossy()));
    for line in env.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        u.push_str(&format!("Environment=\"{}\"\n", systemd_quote(t)));
    }
    if port > 0 {
        u.push_str(&format!("Environment=\"PORT={port}\"\n"));
    }
    u.push_str(&format!("ExecStart={exec}\n"));
    u.push_str("Restart=always\n");
    u.push_str("RestartSec=3\n");
    // 加固：不允许提权、独立 /tmp
    u.push_str("NoNewPrivileges=yes\n");
    u.push_str("PrivateTmp=yes\n");
    if let Some(f) = log_file {
        let p = f.to_string_lossy();
        u.push_str(&format!("StandardOutput=append:{p}\n"));
        u.push_str(&format!("StandardError=append:{p}\n"));
    }
    u.push_str("\n[Install]\n");
    u.push_str("WantedBy=multi-user.target\n");
    u
}

fn app_log_file(log_dir: &str, name: &str) -> Option<PathBuf> {
    if log_dir.is_empty() {
        return None;
    }
    Some(PathBuf::from(log_dir).join(format!("app-{name}.log")))
}

async fn blocking<F>(f: F) -> Response
where
    F: FnOnce() -> Result<Response, String> + Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => Response::err(-1, e),
        Err(e) => Response::err(-1, format!("任务执行失败: {e}")),
    }
}

// 对外动词

/// 分支 / 提交 / 子目录：只允许字母数字与 `/ - _ .`，杜绝 git 参数注入
fn git_token_ok(s: &str) -> bool {
    s.is_empty()
        || s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
}

/// 仓库地址：限 http(s)/git 协议，不得含空白或 `--`（防参数注入）
fn valid_repo(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || t.chars().any(|c| c.is_whitespace()) || t.contains("--") {
        return false;
    }
    t.starts_with("http://")
        || t.starts_with("https://")
        || t.starts_with("git@")
        || t.starts_with("git://")
}

/// 把仓库拉取到 `dest`：若 `dest/.git` 已存在则 pull，否则 clone。
/// 各 git 步骤的输出**实时追加**到 `log`（部署任务日志），方便前端边跑边看；
/// 返回最终工作目录（在 `dest` 基础上叠加 `git_subdir`）与当前 HEAD 短哈希。
struct GitCloneArgs<'a> {
    log: &'a str,
    repo_url: &'a str,
    branch: &'a str,
    git_ref: &'a str,
    git_subdir: &'a str,
    git_depth: i64,
    dest: &'a Path,
    owner: &'a str,
    pid_path: &'a str,
}

/// 目标目录能不能直接 `git clone` 进去：非空又不是仓库时，返回一句可操作的说明。
///
/// 存在的意义就是把 git 那句
/// `fatal: destination path '.' already exists and is not an empty directory`（退出码 128）
/// 翻译成人话——它只说「目录不是空的」，看不出根因是**工作目录选错了**（站点根目录里
/// 通常已经有 `index.html` 之类）。读不到目录（不存在 / 没权限）时返回 `None`，
/// 不抢先下定论，交给 git 自己报错。
fn clone_blocker(dest: &Path) -> Option<String> {
    let rd = std::fs::read_dir(dest).ok()?;
    let mut count = 0usize;
    let mut sample: Vec<String> = Vec::new();
    for e in rd.flatten() {
        count += 1;
        if sample.len() < 3 {
            sample.push(e.file_name().to_string_lossy().into_owned());
        }
    }
    if count == 0 {
        return None;
    }
    Some(format!(
        "工作目录 {} 不是空目录（已有 {count} 项，如 {}），也不是 git 仓库，git 无法克隆到这里。\
         请改用一个空目录（可在目录选择窗口里现建一个），或把代码来源换成「站点已有目录」。",
        dest.display(),
        sample.join("、")
    ))
}

fn git_clone(a: GitCloneArgs) -> Result<(PathBuf, String), String> {
    let GitCloneArgs {
        log,
        repo_url,
        branch,
        git_ref,
        git_subdir,
        git_depth,
        dest,
        owner,
        pid_path,
    } = a;
    log_line(log, &format!("== 同步仓库 {repo_url} =="));
    // 目标目录由调用方以站点用户身份建好（保证属主正确、clone 可写）
    let ok = if dest.join(".git").exists() {
        // 已克隆：fetch 后用 reset --hard 对齐到远程分支，不依赖本地分支的 tracking 配置
        // （否则 git pull 会因 "no tracking information" 失败，例如首次部署超时打断后残留的仓库）。
        let _ = run_as_stream(
            log,
            owner,
            dest,
            "git fetch --progress --all --tags",
            pid_path,
            "",
        )?;
        let target = if !branch.is_empty() {
            format!("origin/{branch}")
        } else {
            // 未指定分支：对齐到 FETCH_HEAD（即远程默认分支）
            "FETCH_HEAD".to_string()
        };
        run_as_stream(
            log,
            owner,
            dest,
            &format!("git reset --hard {target}"),
            pid_path,
            "",
        )?
    } else {
        if let Some(blocker) = clone_blocker(dest) {
            // 写进部署日志再退回：任务失败时日志是用户第一眼看到的地方
            log_line(log, &blocker);
            return Err(blocker);
        }
        let mut cmd = String::from("git clone --progress");
        if git_depth > 0 {
            cmd.push_str(&format!(" --depth {git_depth}"));
        }
        if !branch.is_empty() {
            cmd.push_str(&format!(" --branch {branch}"));
        }
        cmd.push_str(&format!(" {repo_url} ."));
        run_as_stream(log, owner, dest, &cmd, pid_path, "")?
    };
    if !ok {
        if deploy_canceled(log) {
            return Err(DEPLOY_CANCELED.to_string());
        }
        return Err("git 拉取失败（详见部署日志）".to_string());
    }
    if !git_ref.is_empty()
        && !run_as_stream(
            log,
            owner,
            dest,
            &format!("git checkout {git_ref}"),
            pid_path,
            "",
        )?
    {
        if deploy_canceled(log) {
            return Err(DEPLOY_CANCELED.to_string());
        }
        return Err(format!("git checkout 失败（{git_ref}）"));
    }
    let (_, head) = run_as(owner, dest, "git rev-parse --short HEAD")?;
    let commit = head.lines().next().unwrap_or("").trim().to_string();
    let wd = if git_subdir.is_empty() {
        dest.to_path_buf()
    } else {
        dest.join(git_subdir)
    };
    if !wd.exists() {
        return Err(format!("仓库子目录不存在：{git_subdir}"));
    }
    Ok((wd, commit))
}

/// 静态型构建产物目录：显式指定优先，否则按常见约定自动探测
fn resolve_static_output(wd: &Path, build_output: &str) -> PathBuf {
    if !build_output.is_empty() {
        return wd.join(build_output);
    }
    for cand in [
        "dist",
        "build",
        "public",
        "_site",
        "out",
        ".output/public",
        ".next",
        ".vuepress/dist",
        "docs/.vuepress/dist",
    ] {
        let p = wd.join(cand);
        if p.is_dir() {
            return p;
        }
    }
    wd.to_path_buf()
}

/// 部署（幂等）：准备依赖 -> 渲染 unit -> daemon-reload -> 重启
#[allow(clippy::too_many_arguments)]
pub async fn deploy(
    site_id: i64,
    name: &str,
    app_type: &str,
    runtime_version: &str,
    build_cmd: &str,
    create_venv: bool,
    workdir: &str,
    entry: &str,
    command: &str,
    port: i64,
    env: &str,
    autostart: bool,
    install_deps: bool,
    deps_cmd: &str,
    owner_user: &str,
    log_dir: &str,
    task_log: &str,
    requester: Option<String>,
    skip_owner_check: bool,
    repo_url: &str,
    branch: &str,
    git_ref: &str,
    git_subdir: &str,
    git_depth: i64,
    build_output: &str,
) -> Response {
    let (
        name,
        app_type,
        runtime_version,
        build_cmd,
        deps_cmd,
        workdir,
        entry,
        command,
        env,
        owner_user,
        log_dir,
        task_log,
        requester,
        skip_owner_check,
        repo_url,
        branch,
        git_ref,
        git_subdir,
        build_output,
    ) = (
        name.to_string(),
        app_type.to_string(),
        runtime_version.to_string(),
        build_cmd.to_string(),
        deps_cmd.to_string(),
        workdir.to_string(),
        entry.to_string(),
        command.to_string(),
        env.to_string(),
        owner_user.to_string(),
        log_dir.to_string(),
        task_log.to_string(),
        requester.clone(),
        skip_owner_check,
        repo_url.to_string(),
        branch.to_string(),
        git_ref.to_string(),
        git_subdir.to_string(),
        build_output.to_string(),
    );
    blocking(move || {
        if !valid_name(&name) {
            return Err("应用名只能包含字母、数字、- 和 _".to_string());
        }
        if !valid_user(&owner_user) {
            return Err("站点用户不合法（且不能是 root）".to_string());
        }
        // 越权防护（defense-in-depth）：普通用户部署的应用，其运行账号必须等于请求方本人，
        // 否则可借 `owner_user` 把应用以他人站点用户身份拉起（跨站点篡改 / 提权）。
        // 管理员（skip_owner_check）不受此约束，但 zapd 侧仍会校验站点归属。
        ensure_owner_matches(&owner_user, &requester, skip_owner_check)?;
        if !app_type_supported(&app_type) {
            return Err(format!("不支持的应用类型：{app_type}"));
        }
        if !runtime_version.is_empty() && !valid_version(&runtime_version) {
            return Err(format!("运行时版本号不合法：{runtime_version}"));
        }
        for (f, v) in [
            ("工作目录", workdir.as_str()),
            ("入口", entry.as_str()),
            ("启动命令", command.as_str()),
            ("构建命令", build_cmd.as_str()),
            ("环境变量", env.as_str()),
        ] {
            if !no_newline(v) {
                return Err(format!("{f} 不能包含换行"));
            }
        }
        prepare_task_log(&task_log);
        log_line(&task_log, "开始部署…");
        // 当前步骤进程组 leader 的 pid 写到这里，供 AppDeployStop 整组终止；
        // 取消哨兵 <task_log>.cancel 由 zapd 的 stop 请求写入。
        let pid_path = swap_ext(&task_log, "pid");
        // 源代码：有仓库地址时先 clone / pull（以站点用户身份），否则沿用现有 workdir
        let (wd, git_commit) = if !repo_url.is_empty() {
            if !git_token_ok(&branch) || !git_token_ok(&git_ref) || !git_token_ok(&git_subdir) {
                return Err("分支 / 提交 / 子目录含非法字符".to_string());
            }
            if !valid_repo(&repo_url) {
                return Err(format!("非法的仓库地址：{repo_url}"));
            }
            let dest = PathBuf::from(&workdir);
            // 越界防护：clone 目标必须落在站点用户家目录之内
            let home = format!("/home/{owner_user}");
            if !dest.starts_with(&home) {
                return Err(format!("代码目录必须在 {home} 之内"));
            }
            // 目标目录以站点用户身份创建，确保后续 clone 可写（绝不 root 建目录）
            if let Some(parent) = dest.parent() {
                let _ = run_as(&owner_user, parent, &format!("mkdir -p {}", dest.display()))?;
            }
            let (wd, git_commit) = git_clone(GitCloneArgs {
                log: &task_log,
                repo_url: &repo_url,
                branch: &branch,
                git_ref: &git_ref,
                git_subdir: &git_subdir,
                git_depth,
                dest: &dest,
                owner: &owner_user,
                pid_path: &pid_path,
            })?;
            (wd, git_commit)
        } else {
            (check_workdir(&workdir, &owner_user)?, String::new())
        };

        if deploy_canceled(&task_log) {
            return Ok(Response::err(-130, DEPLOY_CANCELED));
        }
        log_line(
            &task_log,
            &prepare_deps(PrepareDepsArgs {
                task_log: &task_log,
                app_type: &app_type,
                version: &runtime_version,
                create_venv,
                workdir: &wd,
                owner: &owner_user,
                install: install_deps,
                deps_cmd: &deps_cmd,
                entry: &entry,
                pid_path: &pid_path,
                env: &env,
            })?,
        );

        if deploy_canceled(&task_log) {
            return Ok(Response::err(-130, DEPLOY_CANCELED));
        }
        // 构建命令：在装完依赖之后、拉起进程之前跑（npm run build / 迁移脚本之类）
        let bc = build_cmd.trim();
        if !bc.is_empty() {
            // 不分类型一律补一次工具链搜索路径：编译型语言现在走「通用」，构建命令是以
            // 站点用户身份跑的，`su` 不继承 zapexec 的 PATH，cargo / go 装在标准目录会找不到。
            // 日志里只打用户写的那条命令，PATH 前缀是实现细节。
            let full = format!("{}{}", build_path_prefix(&owner_user), bc);
            log_line(&task_log, &format!("== 构建：{bc} =="));
            if !run_as_stream(&task_log, &owner_user, &wd, &full, &pid_path, &env)? {
                if deploy_canceled(&task_log) {
                    return Ok(Response::err(-130, DEPLOY_CANCELED));
                }
                return Err("构建命令失败（详见部署日志）".to_string());
            }
            log_line(&task_log, "构建命令执行完成");
        }

        // 静态型：构建出静态文件后直接返回产物目录（由面板改写站点 web_root），
        // 不托管 systemd 进程
        if app_type == "static" {
            let output = resolve_static_output(&wd, &build_output);
            if !output.is_dir() {
                return Err(format!(
                    "未找到静态构建产物目录（已尝试 dist/build/public/_site/out 等，\
                     或请在表单指定 build_output）：{}",
                    output.display()
                ));
            }
            log_line(&task_log, "已构建静态产物");
            return Ok(Response::ok(
                "部署完成（静态站点）",
                Some(json!({
                    "output_dir": output.to_string_lossy(),
                    "git_commit": git_commit,
                })),
            ));
        }

        let exec = if !command.trim().is_empty() {
            command.trim().to_string()
        } else {
            default_command(&app_type, &wd, &entry, port, &runtime_version)?
        };

        // 应用日志落站点日志目录，属主给站点用户（否则 systemd 以该用户写不进去）
        let log_file = app_log_file(&log_dir, &name);
        if let Some(f) = &log_file {
            if let Some(parent) = f.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            // 重部署时若日志已过大就先归档一份，避免长期运行的站点被日志撑爆磁盘
            // （应用日志不参与站点日志轮转，这里是最省事的兜底）
            if let Ok(meta) = f.metadata()
                && meta.len() > APP_LOG_MAX_BYTES
            {
                let old = f.with_extension("log.1");
                let _ = std::fs::rename(f, old);
            }
            if !f.exists() {
                let _ = std::fs::write(f, "");
            }
            let _ = std::process::Command::new("chown")
                .args([format!("{owner_user}:{owner_user}")])
                .arg(f)
                .output();
        }

        let unit = render_unit(RenderUnitArgs {
            site_id,
            name: &name,
            owner: &owner_user,
            workdir: &wd,
            exec: &exec,
            port,
            env: &env,
            log_file: log_file.as_deref(),
        });
        let path = unit_path(site_id, &name);
        std::fs::write(&path, unit).map_err(|e| format!("写入 unit 失败: {e}"))?;

        let unit = unit_name(site_id, &name);
        systemctl(&["daemon-reload"])?;
        if autostart {
            let _ = systemctl(&["enable", &unit]);
        } else {
            let _ = systemctl(&["disable", &unit]);
        }
        let (ok, out) = systemctl(&["restart", &unit])?;
        if !ok {
            return Err(format!("启动失败：{out}"));
        }
        log_line(
            &task_log,
            &format!("== 启动 ==\n{}\n已部署并启动", clip(&out)),
        );
        Ok(Response::ok(
            "部署完成",
            Some(json!({
                "unit": unit,
                "git_commit": git_commit,
            })),
        ))
    })
    .await
}

/// 终止运行中的部署任务：读取 `<log>.pid` 里的进程组 leader pid，向整个进程组发
/// SIGTERM，宽限 5 秒后 SIGKILL；并写 `<log>.cancel` 哨兵供执行侧各步骤间识别“已取消”。
pub async fn app_deploy_stop(log_path: String) -> Response {
    tokio::task::spawn_blocking(move || {
        let pid_path = swap_ext(&log_path, "pid");
        let cancel_path = swap_ext(&log_path, "cancel");
        let pid: i32 = std::fs::read_to_string(&pid_path)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .ok_or_else(|| "部署进程不存在或已结束".to_string())?;
        // 先写哨兵，确保执行侧即使本步已结束、下步即将开始时也能感知取消
        let _ = std::fs::write(&cancel_path, "");
        let mut alive = unsafe { libc::kill(-pid, libc::SIGTERM) } == 0;
        for _ in 0..5 {
            if !alive {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
            alive = unsafe { libc::kill(-pid, 0) } == 0;
        }
        if alive {
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
        Ok::<_, String>(Response::ok("已发送停止信号", None))
    })
    .await
    .unwrap_or_else(|e| Ok(Response::err(-1, format!("任务执行失败: {e}"))))
    .unwrap_or_else(|e| Response::err(-1, e))
}

/// start | stop | restart | enable | disable
pub async fn action(site_id: i64, name: &str, action: &str) -> Response {
    let (name, action) = (name.to_string(), action.to_string());
    blocking(move || {
        if !valid_name(&name) {
            return Err("应用名不合法".to_string());
        }
        let unit = unit_name(site_id, &name);
        match action.as_str() {
            "start" | "stop" | "restart" | "enable" | "disable" | "mask" | "unmask" => {
                // 静态站点压根没写 unit（只构建产物、由 nginx 发文件）：给一句人话，
                // 而不是让 systemctl 的 "Unit xxx.service not found" 直接冒到前端
                if !unit_path(site_id, &name).exists() {
                    return Err(format!(
                        "未找到服务单元 {unit}：静态站点没有常驻进程，无需启停；要更新内容请用「重新部署」"
                    ));
                }
                let (ok, out) = systemctl(&[action.as_str(), &unit])?;
                if !ok {
                    return Err(format!("{action} 失败：{out}"));
                }
            }
            other => return Err(format!("未知动作：{other}")),
        }
        Ok(Response::ok("ok", None))
    })
    .await
}

/// 探测单个 unit 的实时状态 → `(state, active, enabled, pid)`。
/// unit 不存在或 systemctl 不可用时降级为 unknown / false / false / 0，绝不报错。
fn probe_unit(unit: &str) -> (String, bool, bool, i64) {
    let (_, state) = systemctl(&["is-active", unit]).unwrap_or((false, "unknown".into()));
    let (_, enabled) = systemctl(&["is-enabled", unit]).unwrap_or((false, "disabled".into()));
    let (_, pid) =
        systemctl(&["show", "-p", "MainPID", "--value", unit]).unwrap_or((false, "0".into()));
    let active = state == "active";
    let enabled = enabled == "enabled";
    let pid = pid.trim().parse::<i64>().unwrap_or(0);
    (state, active, enabled, pid)
}

/// 批量查询实时状态：active / enabled / pid
pub async fn status(site_id: i64, names: &[String]) -> Response {
    let names = names.to_vec();
    blocking(move || {
        let mut list = Vec::new();
        for n in names {
            if !valid_name(&n) {
                continue;
            }
            let (state, active, enabled, pid) = probe_unit(&unit_name(site_id, &n));
            list.push(json!({
                "name": n,
                "active": active,
                "state": state,
                "enabled": enabled,
                "pid": pid,
            }));
        }
        Ok(Response::ok("ok", Some(json!({ "apps": list }))))
    })
    .await
}

/// 从 unit 文件里读两条展示用的线索：工作目录、监听端口。
/// 遗留服务在数据库里没有记录，面板只能靠 unit 自身说明它是谁、跑在哪。
fn unit_hint(path: &Path) -> (String, i64) {
    let mut workdir = String::new();
    let mut port = 0i64;
    let Ok(raw) = std::fs::read_to_string(path) else {
        return (workdir, port);
    };
    for line in raw.lines() {
        let l = line.trim();
        if let Some(v) = l.strip_prefix("WorkingDirectory=") {
            workdir = v.trim_matches('"').to_string();
        } else if let Some(v) = l.strip_prefix("Environment=") {
            // 两种写法都要认：Environment="PORT=10000" / Environment=PORT=10000
            for tok in v.split_whitespace() {
                if let Some(p) = tok.trim_matches('"').strip_prefix("PORT=") {
                    port = p.parse().unwrap_or(0);
                }
            }
        }
    }
    (workdir, port)
}

/// 枚举**已安装**的应用 unit（只读 `/etc/systemd/system`，不查数据库）。
///
/// 面板的列表与删除都以 `site_apps` 为准，记录一旦丢失（误删、DB 回档、老版本迁移），
/// unit 就再也扫不到——进程会一直跑着、开机自启，成为无人认领的遗留服务。这个动词把
/// 真实安装态交出去，让面板能做差集，也让删站点时能兜底清干净。
pub async fn installed() -> Response {
    blocking(|| {
        let dir = Path::new(UNIT_DIR);
        let rd = std::fs::read_dir(dir).map_err(|e| format!("读取 {UNIT_DIR} 失败: {e}"))?;
        let mut list = Vec::new();
        for entry in rd.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            let Some((site_id, name)) = parse_unit_file(&fname) else {
                continue;
            };
            let (state, active, enabled, pid) = probe_unit(&fname);
            let (workdir, port) = unit_hint(&dir.join(&fname));
            list.push(json!({
                "site_id": site_id,
                "name": name,
                "state": state,
                "active": active,
                "enabled": enabled,
                "pid": pid,
                "workdir": workdir,
                "port": port,
            }));
        }
        Ok(Response::ok("ok", Some(json!({ "apps": list }))))
    })
    .await
}

pub async fn remove(site_id: i64, name: &str) -> Response {
    let name = name.to_string();
    blocking(move || {
        if !valid_name(&name) {
            return Err("应用名不合法".to_string());
        }
        let unit = unit_name(site_id, &name);
        let _ = systemctl(&["stop", &unit]);
        let _ = systemctl(&["disable", &unit]);
        let p = unit_path(site_id, &name);
        if p.exists() {
            std::fs::remove_file(&p).map_err(|e| format!("删除 unit 失败: {e}"))?;
        }
        systemctl(&["daemon-reload"])?;
        Ok(Response::ok("已删除", None))
    })
    .await
}

pub async fn log(site_id: i64, name: &str, lines: usize) -> Response {
    let name = name.to_string();
    blocking(move || {
        let _ = site_id;
        if !valid_name(&name) {
            return Err("应用名不合法".to_string());
        }
        let unit = unit_name(site_id, &name);
        // 优先文件日志；没有配置日志目录时退回 journalctl
        let out = systemctl(&["show", "-p", "StandardOutput", &unit])
            .map(|(_, v)| v)
            .unwrap_or_default();
        let content = if let Some(p) = out.strip_prefix("append:") {
            std::fs::read_to_string(p).unwrap_or_default()
        } else {
            let mut c = root_cmd("/usr/bin/journalctl");
            let o = c
                .args(["-u", &unit, "-n", &lines.to_string(), "--no-pager"])
                .output();
            o.map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default()
        };
        let tail: Vec<&str> = content.lines().rev().take(lines).collect();
        let text: Vec<String> = tail.into_iter().rev().map(|l| l.to_string()).collect();
        Ok(Response::ok("ok", Some(json!({ "lines": text }))))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zap-app-test-{name}"));
        let _ = std::fs::create_dir_all(&d);
        d
    }

    #[test]
    fn parse_unit_file_only_recognises_panel_units() {
        assert_eq!(
            parse_unit_file("zap-app-1-appphp.service"),
            Some((1, "appphp"))
        );
        // 站点号是变长的：12 不能被当成 1（前缀带短横线才安全）
        assert_eq!(parse_unit_file("zap-app-12-api.service"), Some((12, "api")));
        // 应用名本身可以带短横线，只切第一刀
        assert_eq!(
            parse_unit_file("zap-app-1-my-app.service"),
            Some((1, "my-app"))
        );
        // 不是面板装的 / 名字不合规则一律忽略，避免把系统 unit 当成遗留应用报给用户
        assert_eq!(parse_unit_file("zap-app-x-api.service"), None);
        assert_eq!(parse_unit_file("zap-app-0-api.service"), None);
        assert_eq!(parse_unit_file("zap-app--api.service"), None);
        assert_eq!(parse_unit_file("zap-app-1-api.timer"), None);
        assert_eq!(parse_unit_file("zap-app-1-.service"), None);
        assert_eq!(parse_unit_file("nginx.service"), None);
        assert_eq!(parse_unit_file("zap-ssh-api.service"), None);
    }

    #[test]
    fn unit_hint_reads_workdir_and_port() {
        let d = tmp("unit-hint");
        let f = d.join("zap-app-1-demo.service");
        std::fs::write(
            &f,
            "[Service]\nUser=admin\nWorkingDirectory=/home/admin/www/w4u.cn/test\n\
             Environment=\"PORT=10000\"\n",
        )
        .unwrap();
        let (workdir, port) = unit_hint(&f);
        assert_eq!(workdir, "/home/admin/www/w4u.cn/test");
        assert_eq!(port, 10000);

        // 不带引号的写法同样要认
        let g = d.join("bare.service");
        std::fs::write(&g, "[Service]\nEnvironment=PORT=8080\n").unwrap();
        assert_eq!(unit_hint(&g), (String::new(), 8080));

        // 字段缺失 / 文件不存在都不能炸
        assert_eq!(unit_hint(&d.join("missing.service")), (String::new(), 0));
    }

    #[test]
    fn clone_blocker_explains_a_non_empty_directory() {
        // 站点根目录一般已经有 index.html 之类：直接 clone 只会被 git 用一句
        // "destination path '.' already exists"（128）挡回来。要挡在 git 前面，
        // 并且把「换空目录 / 改用站点已有目录」说清楚。
        let dir = tmp("clone-blocker-nonempty");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "<h1>hi</h1>").unwrap();
        std::fs::create_dir(dir.join("assets")).unwrap();

        let msg = clone_blocker(&dir).expect("非空目录应给出提示");
        assert!(msg.contains("不是空目录"), "{msg}");
        assert!(msg.contains("已有 2 项"), "{msg}");
        assert!(msg.contains("index.html"), "{msg}");
        assert!(msg.contains("站点已有目录"), "{msg}");

        // 空目录不拦（首次部署到新建的子目录正是这种）
        let empty = tmp("clone-blocker-empty");
        let _ = std::fs::remove_dir_all(&empty);
        std::fs::create_dir_all(&empty).unwrap();
        assert!(clone_blocker(&empty).is_none());

        // 读不到的目录不抢先下定论，交给 git 自己报错
        let missing =
            std::env::temp_dir().join(format!("zap-clone-blocker-missing-{}", std::process::id()));
        assert!(clone_blocker(&missing).is_none());

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn name_charset_is_enforced() {
        assert!(valid_name("my-app_1"));
        assert!(!valid_name(""));
        assert!(!valid_name("a/b"));
        assert!(!valid_name("../etc"));
        assert!(!valid_name("app name"));
    }

    #[test]
    fn root_is_never_a_valid_run_user() {
        assert!(!valid_user("root"));
        assert!(valid_user("admin"));
        assert!(!valid_user("Admin"));
    }

    #[test]
    fn workdir_must_stay_inside_site_user_home() {
        assert!(check_workdir("/etc", "admin").is_err());
        assert!(check_workdir("relative/path", "admin").is_err());
    }

    #[test]
    fn non_admin_cannot_deploy_as_other_user() {
        // 普通用户必须以本人站点账号部署
        assert!(ensure_owner_matches("alice", &Some("alice".into()), false).is_ok());
        // owner_user 与请求用户不一致 → 拒绝（跨站点篡改 / 提权）
        assert!(ensure_owner_matches("alice", &Some("bob".into()), false).is_err());
        // 请求方缺失系统账号也拒绝
        assert!(ensure_owner_matches("alice", &None, false).is_err());
        // 管理员不受此约束
        assert!(ensure_owner_matches("alice", &Some("bob".into()), true).is_ok());
        assert!(ensure_owner_matches("alice", &None, true).is_ok());
    }

    #[test]
    fn python_module_app_uses_gunicorn_when_present() {
        let d = tmp("py");
        std::fs::create_dir_all(d.join(".venv/bin")).unwrap();
        std::fs::write(d.join(".venv/bin/gunicorn"), "").unwrap();
        let cmd = default_command("python", &d, "wsgi:app", 8000, "").unwrap();
        assert!(cmd.contains("gunicorn"));
        assert!(cmd.contains("-b 127.0.0.1:8000"));
        assert!(cmd.ends_with("wsgi:app"));
    }

    #[test]
    fn python_script_uses_venv_python() {
        let d = tmp("py2");
        std::fs::create_dir_all(d.join(".venv/bin")).unwrap();
        std::fs::write(d.join(".venv/bin/python"), "").unwrap();
        let cmd = default_command("python", &d, "main.py", 0, "").unwrap();
        assert!(cmd.contains(".venv/bin/python"));
        assert!(cmd.ends_with("main.py"));
    }

    #[test]
    fn nodejs_falls_back_to_npm_start() {
        let d = tmp("node");
        std::fs::write(
            d.join("package.json"),
            r#"{"scripts":{"start":"node s.js"}}"#,
        )
        .unwrap();
        assert_eq!(
            default_command("nodejs", &d, "", 3000, "").unwrap(),
            "npm start"
        );
        std::fs::write(d.join("package.json"), r#"{"name":"x"}"#).unwrap();
        assert!(default_command("nodejs", &d, "", 3000, "").is_err());
    }

    /// 编译型应用（曾经的 go / rust）转成通用后仍要能起来：启动命令为空时拿 entry 兜底
    #[test]
    fn generic_falls_back_to_entry_binary() {
        let d = tmp("generic");
        assert_eq!(
            default_command("generic", &d, "bin/app", 0, "").unwrap(),
            "./bin/app"
        );
        assert_eq!(
            default_command("generic", &d, "./target/release/api", 0, "").unwrap(),
            "./target/release/api"
        );
        assert_eq!(
            default_command("generic", &d, "/opt/app/server", 0, "").unwrap(),
            "/opt/app/server"
        );
        assert!(default_command("generic", &d, "", 0, "").is_err());
    }

    /// go / rust 不再是应用类型：清单、执行端两边都要认，否则向导选了、caps 过了，
    /// 最后死在「不支持的应用类型」
    #[test]
    fn compiled_languages_are_no_longer_app_types() {
        for t in ["go", "rust"] {
            assert!(!zap_proto::app_type_supported(t), "{t} 不应再是应用类型");
            assert!(default_command(t, &tmp("off"), "bin/app", 0, "").is_err());
        }
    }

    /// 构建命令的 PATH 前缀要么没有、要么是一条能直接拼在命令前的 shell 赋值
    #[test]
    fn build_path_prefix_shape() {
        let p = build_path_prefix("zap-no-such-user");
        assert!(
            p.is_empty() || (p.starts_with("PATH=") && p.ends_with(":$PATH ")),
            "{p:?}"
        );
    }

    #[test]
    fn unit_renders_with_site_user_and_restart() {
        let u = render_unit(RenderUnitArgs {
            site_id: 1,
            name: "demo",
            owner: "admin",
            workdir: Path::new("/home/admin/w4u.cn/app"),
            exec: "/home/admin/w4u.cn/app/.venv/bin/python main.py",
            port: 8000,
            env: "DEBUG=1\nSECRET=x",
            log_file: Some(Path::new("/home/admin/logs/1-w4u-cn/app-demo.log")),
        });
        assert!(u.contains("User=admin"));
        assert!(u.contains("WorkingDirectory=/home/admin/w4u.cn/app"));
        assert!(u.contains("ExecStart=/home/admin/w4u.cn/app/.venv/bin/python main.py"));
        assert!(u.contains("Restart=always"));
        assert!(u.contains("Environment=\"DEBUG=1\""));
        assert!(u.contains("Environment=\"PORT=8000\""));
        assert!(u.contains("StandardOutput=append:/home/admin/logs/1-w4u-cn/app-demo.log"));
        assert!(u.contains("NoNewPrivileges=yes"));
        assert_eq!(u.matches("ExecStart=").count(), 1);
    }
}

#[cfg(test)]
mod runtime_tests {
    use super::*;

    #[test]
    fn python_scan_only_picks_python3() {
        let vs = scan_python_versions("/usr/bin");
        for v in &vs {
            assert!(v == "3" || v.starts_with("3."), "意外的版本号: {v}");
        }
        // 服务器上必然装了 python3，否则 python 应用类型无从跑起
        assert!(
            vs.iter().any(|v| v.starts_with('3')),
            "未探测到 python3: {vs:?}"
        );
    }

    #[test]
    fn version_format_guard() {
        assert!(valid_version("3.11"));
        assert!(valid_version("20"));
        // 会被拼进 `python{version} -m venv`，这些必须挡住
        assert!(!valid_version("3.11; rm -rf /"));
        assert!(!valid_version("$(id)"));
        assert!(!valid_version(""));
    }

    #[test]
    fn python_bin_maps_version() {
        assert_eq!(python_bin(""), "python3");
        assert_eq!(python_bin("3"), "python3");
        assert_eq!(python_bin("3.11"), "python3.11");
    }
}

#[cfg(test)]
mod detect_tests {
    use super::*;

    #[test]
    fn python_scan_only_picks_python3() {
        let vs = scan_python_versions("/usr/bin");
        for v in &vs {
            assert!(v == "3" || v.starts_with("3."), "unexpected version: {v}");
        }
        assert!(
            vs.iter().any(|v| v.starts_with('3')),
            "no python3 found: {vs:?}"
        );
    }

    #[test]
    fn version_format_guard() {
        assert!(valid_version("3.11"));
        assert!(valid_version("20"));
        assert!(!valid_version("3.11; rm -rf /"));
        assert!(!valid_version("$(id)"));
        assert!(!valid_version(""));
    }

    #[test]
    fn python_bin_maps_version() {
        assert_eq!(python_bin(""), "python3");
        assert_eq!(python_bin("3"), "python3");
        assert_eq!(python_bin("3.11"), "python3.11");
    }
}

#[cfg(test)]
mod entry_tests {
    use super::*;

    #[test]
    fn python_entry_is_detected_instead_of_empty_command() {
        let d = std::env::temp_dir().join("zap-app-entry-test");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("app.py"),
            "from flask import Flask\napp = Flask(__name__)\n",
        )
        .unwrap();

        // 没装 gunicorn：退回 `python3 app.py`，绝不能生成空的 `python3 `
        let cmd = default_command("python", &d, "", 8080, "").unwrap();
        assert!(cmd.ends_with("app.py"), "{cmd}");
        assert!(!cmd.trim().ends_with("python3"), "{cmd}");

        // 装了 gunicorn：Flask 项目自动走 gunicorn，端口来自 PORT
        std::fs::create_dir_all(d.join(".venv/bin")).unwrap();
        std::fs::write(d.join(".venv/bin/gunicorn"), "").unwrap();
        let cmd = default_command("python", &d, "", 8080, "").unwrap();
        assert!(cmd.contains("gunicorn"), "{cmd}");
        assert!(cmd.contains("127.0.0.1:8080"), "{cmd}");
        assert!(cmd.ends_with("app:app"), "{cmd}");

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn python_without_entry_file_errors_clearly() {
        let d = std::env::temp_dir().join("zap-app-entry-test-empty");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let err = default_command("python", &d, "", 8080, "").unwrap_err();
        assert!(err.contains("未找到入口"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod server_pkg_tests {
    use super::server_pkg;

    #[test]
    fn plain_script_needs_no_server() {
        assert_eq!(server_pkg("app.py", "print('hi')", ""), None);
    }

    #[test]
    fn flask_gets_gunicorn() {
        assert_eq!(
            server_pkg(
                "app.py",
                "from flask import Flask\napp = Flask(__name__)",
                "flask"
            ),
            Some("gunicorn")
        );
    }

    #[test]
    fn fastapi_gets_uvicorn() {
        assert_eq!(
            server_pkg(
                "main.py",
                "from fastapi import FastAPI\napp = FastAPI()",
                ""
            ),
            Some("uvicorn")
        );
        // 源码看不到时，requirements 里的 fastapi 也算数
        assert_eq!(
            server_pkg("wsgi:app", "", "fastapi\nuvicorn"),
            Some("uvicorn")
        );
    }

    /// `模块:应用` 形态裸跑不了，必须给服务器
    #[test]
    fn module_app_form_needs_server() {
        assert_eq!(server_pkg("wsgi:app", "", ""), Some("gunicorn"));
    }
}

#[cfg(test)]
mod deps_tests {
    use super::*;

    /// 这些用例断言的是「目录里有 / 没有某个锁文件」，
    /// 上一次跑剩的文件会让断言假失败，所以每次先清干净
    fn fresh(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zap-deps-test-{name}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn node_pm_detection_prefers_package_manager_field() {
        let d = fresh("pm-manifest");
        std::fs::write(
            d.join("package.json"),
            r#"{"name":"a","packageManager":"pnpm@9.1.0+sha512"}"#,
        )
        .unwrap();
        // 锁文件与 packageManager 冲突时听 packageManager：那是项目自己的声明
        std::fs::write(d.join("yarn.lock"), "# yarn lockfile v1\n").unwrap();
        let (pm, why) = detect_node_pm(&d).unwrap();
        assert_eq!(pm, NodePm::Pnpm);
        assert!(why.contains("packageManager"), "{why}");
    }

    #[test]
    fn node_pm_detection_follows_lockfile() {
        let d = fresh("pm-lock");
        std::fs::write(d.join("package.json"), r#"{"name":"a"}"#).unwrap();
        for (file, want) in [
            ("bun.lockb", NodePm::Bun),
            ("pnpm-lock.yaml", NodePm::Pnpm),
            ("yarn.lock", NodePm::Yarn),
            ("package-lock.json", NodePm::Npm),
        ] {
            std::fs::write(d.join(file), "x").unwrap();
            assert_eq!(detect_node_pm(&d).unwrap().0, want, "{file}");
            std::fs::remove_file(d.join(file)).unwrap();
        }
        // 什么锁文件都没有：仍要装，只是交给 npm 现场解析
        assert_eq!(detect_node_pm(&d).unwrap().0, NodePm::Npm);
        // 连 package.json 都没有 = 不需要装依赖
        std::fs::remove_file(d.join("package.json")).unwrap();
        assert!(detect_node_pm(&d).is_none());
    }

    #[test]
    fn frozen_flag_matches_the_lockfile_that_exists() {
        let d = fresh("pm-args");
        std::fs::write(d.join("package.json"), "{}").unwrap();
        // npm 没有 package-lock.json 时 `npm ci` 会直接报错，必须退回 install
        assert_eq!(NodePm::Npm.install_args(&d), "install");
        std::fs::write(d.join("package-lock.json"), "{}").unwrap();
        assert_eq!(NodePm::Npm.install_args(&d), "ci");
        // yarn v1 与 berry 的冻结参数不同
        std::fs::write(d.join("yarn.lock"), "# yarn lockfile v1\n").unwrap();
        assert_eq!(NodePm::Yarn.install_args(&d), "install --frozen-lockfile");
        std::fs::write(d.join("yarn.lock"), "__metadata:\n  version: \"8\"\n").unwrap();
        assert_eq!(NodePm::Yarn.install_args(&d), "install --immutable");
        std::fs::write(d.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
        assert_eq!(NodePm::Pnpm.install_args(&d), "install --frozen-lockfile");
        std::fs::write(d.join("bun.lock"), "{}").unwrap();
        assert_eq!(NodePm::Bun.install_args(&d), "install --frozen-lockfile");
    }

    #[test]
    fn node_deps_cmd_uses_the_manager_the_repo_asked_for() {
        let d = fresh("pm-use");
        std::fs::write(
            d.join("package.json"),
            r#"{"packageManager":"yarn@1.22.19"}"#,
        )
        .unwrap();
        std::fs::write(d.join("yarn.lock"), "# yarn lockfile v1\n").unwrap();
        let dirs = pm_search_dirs("zap-nonexistent-user", "");
        match node_deps_cmd(&d, "zap-nonexistent-user", "") {
            Ok((cmd, note)) => {
                if find_in_dirs("yarn", &dirs).is_some() {
                    assert!(cmd.contains("yarn install --frozen-lockfile"), "{cmd}");
                    assert!(note.contains("依据"), "{note}");
                } else {
                    // 机器上没有 yarn：退回 npm，且要把原因写清楚
                    assert!(cmd.contains("npm install"), "{cmd}");
                    assert!(note.contains("退回 npm"), "{note}");
                }
            }
            // 连 npm 都没有的机器：报错也要说人话
            Err(e) => assert!(e.contains("npm"), "{e}"),
        }
    }

    #[test]
    fn node_deps_cmd_without_manifest_installs_nothing() {
        let d = fresh("pm-none");
        let (cmd, note) = node_deps_cmd(&d, "zap-nonexistent-user", "").unwrap();
        assert!(cmd.is_empty() && note.is_empty());
    }

    #[test]
    fn custom_deps_cmd_is_trimmed_and_gets_toolchain_path() {
        let cmd = custom_deps_cmd("  npx pnpm@latest install  ", "someuser");
        assert!(cmd.ends_with("npx pnpm@latest install"), "{cmd}");
        assert!(!cmd.ends_with(' '), "{cmd}");
    }

    #[test]
    fn env_pairs_keeps_valid_names_and_drops_platform_owned_ones() {
        let pairs = env_pairs(
            "# 注释行\n\
             \n  \n\
             NODE_ENV=production\n\
             VITE_API_BASE=https://api.example.com/v1\n\
             DATABASE_URL=sqlite:///app.db\n\
             HOME=/tmp\n\
             PATH=/evil\n\
             bad-key=1\n\
             1ABC=2\n\
             =novalue\n\
             A=,\n",
        );
        assert_eq!(
            pairs,
            vec![
                ("NODE_ENV".to_string(), "production".to_string()),
                (
                    "VITE_API_BASE".to_string(),
                    "https://api.example.com/v1".to_string()
                ),
                ("DATABASE_URL".to_string(), "sqlite:///app.db".to_string()),
                ("A".to_string(), ",".to_string()),
            ]
        );
    }
}
