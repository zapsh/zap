// SPDX-License-Identifier: AGPL-3.0-only
//! 系统更新（zapd / zapexec 自升级）服务层：
//! 自动更新配置读写、远端版本检查、发行包下载/校验/解包规整、
//! 升级触发（RPC → zapexec → 独立 zapupgrade）、运行记录收尾。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde::Serialize;
use serde_json::Value;

use crate::zap::{ZapError, appstore as ast, mirror, release_key, task, update_config};
use crate::{config, db, zapexec};
use sha2::Digest;
use tracing::warn;
use zap_proto::Request;

/// 升级启动阶段互斥（防止手动/自动并发触发）；
/// 下载/安装转后台后由运行记录（task_queue）表达「正在升级」，
/// 本标志仅覆盖「检查版本 → 登记运行」的窗口，run 登记完成后靠记录判断。
pub static UPGRADING: AtomicBool = AtomicBool::new(false);
/// UPGRADING 置位时刻（unix 秒），用于卡死自救（后台任务意外死亡时自动复位）。
static UPGRADING_AT: AtomicU64 = AtomicU64::new(0);
/// 运行记录是否已登记（登记后以 task_queue 为准，不再依赖本进程标志）。
static RUN_REGISTERED: AtomicBool = AtomicBool::new(false);

/// 随发行包分发的二进制清单（与 build.sh / zapupgrade 保持一致）。
pub const UPGRADE_BINS: [&str; 4] = ["zapd", "zapexec", "zapctl", "zapupgrade"];
/// task_queue 中系统升级运行的 action 标识。
pub const ACTION_ZAP_UPDATE: &str = "zap_update";
/// 用户取消升级时的内部退出码（区别于普通下载/校验失败）。
const UPGRADE_CANCELED: i64 = -8;
/// 取消控制位的轮询间隔（下载在 spawn_blocking 中，靠原子标志打断）。
const CANCEL_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);
/// 下载连续这么久没有任何字节进展就中止，避免弱网假死把任务挂几小时。
const DOWNLOAD_STALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// 默认更新渠道（与 build.sh 上传目录一致）。
pub const DEFAULT_CHANNEL: &str = update_config::DEFAULT_CHANNEL;

/// 自动更新配置（来自 `{data}/update_config.yaml`）。
pub use update_config::UpdateConfigFile as UpdateConfig;

#[derive(Debug, Clone, Serialize)]
pub struct LaunchInfo {
    pub run_id: String,
    pub log_path: String,
    pub latest: String,
}

// 目录（与 zap.db 同级的 upgrade/ 数据区；zapexec 端校验前缀一致）

pub fn upgrade_dir() -> PathBuf {
    let cfg = config::get_config().read().unwrap();
    let db_path = Path::new(&cfg.db.path);
    db_path
        .parent()
        .map(|p| p.join("upgrade"))
        .unwrap_or_else(|| PathBuf::from("data/upgrade"))
}

pub fn stage_dir_for(run_id: &str) -> PathBuf {
    upgrade_dir().join("stage").join(run_id)
}

pub fn logs_dir() -> PathBuf {
    upgrade_dir().join("logs")
}

pub fn log_path_for(run_id: &str) -> String {
    logs_dir()
        .join(format!("run-{run_id}.log"))
        .to_string_lossy()
        .into_owned()
}

// 配置读写（`{data}/update_config.yaml`）

/// 当前自动更新配置（同步：直接读 YAML 缓存，无需 DB）。
pub fn load_config() -> UpdateConfig {
    update_config::load()
}

/// 保存自动更新开关 / cron / 渠道。
pub fn save_config(auto: bool, cron: &str, channel: &str) -> Result<(), ZapError> {
    update_config::save(auto, cron, channel);
    Ok(())
}

/// 记录最近一次远端检查结果（不覆盖 auto/cron/channel）。
pub fn record_check(version: &str, has_update: bool, error: &str) {
    update_config::record_check(version, has_update, error);
}

// 版本比较

/// 版本号数值化（容忍 `v` 前缀与非数字尾）。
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

/// latest 是否严格大于 current。
pub fn has_update(current: &str, latest: &str) -> bool {
    let a = parse_version(current);
    let b = parse_version(latest);
    if a.is_empty() || b.is_empty() {
        return latest != current;
    }
    b > a
}

pub fn current_zapd_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// 渠道地址是否允许：insecure 模式放行任意 scheme；否则必须 `https://`。
///
/// 自动更新以 root / zapadm 权限执行升级器，明文 http 渠道可被中间人直接投毒，
/// 因此默认强制 https，仅在 `update_config.yaml` 显式 `allow_insecure_update: 1`
/// （离线 / 内网可信源）时放开。
pub fn channel_allowed(channel: &str, allow_insecure: bool) -> bool {
    allow_insecure || channel.starts_with("https://")
}

// 网络与下载

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .user_agent("zap-updater")
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(120))
        .timeout_write(std::time::Duration::from_secs(120))
        .build()
}

/// 小文件（latest.txt / .sig / .sha256）请求次数与退避基数。
const HTTP_RETRY_ATTEMPTS: usize = 4;
const HTTP_RETRY_BASE_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

/// 只对网络类瞬时错误重试；404 等确定性失败不再浪费请求。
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
        || m.contains("response body closed")
        || m.contains("closed before all bytes")
        || m.contains("unexpected eof")
}

/// 带重试的小文件请求；调用方统一拿到最后一次错误信息。
fn http_get_text_retry(fetch: impl Fn() -> Result<String, String>) -> Result<String, ZapError> {
    let mut last = String::new();
    for attempt in 1..=HTTP_RETRY_ATTEMPTS {
        match fetch() {
            Ok(text) => return Ok(text),
            Err(e) => {
                last = e;
                if attempt == HTTP_RETRY_ATTEMPTS || !is_transient_http_error(&last) {
                    break;
                }
                std::thread::sleep(HTTP_RETRY_BASE_DELAY * attempt as u32);
            }
        }
    }
    Err(ZapError::New(-1, last))
}

fn http_get_text(url: &str) -> Result<String, ZapError> {
    http_get_text_retry(|| {
        let resp = http_agent()
            .get(url)
            .call()
            .map_err(|e| format!("请求失败 {url}: {e}"))?;
        resp.into_string()
            .map_err(|e| format!("读取响应失败 {url}: {e}"))
    })
}

/// 追加一行到升级日志（下载进度用，弱网下让用户看到「还在动」）。
fn append_log_line(path: &Path, line: &str) {
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let _ = writeln!(f, "[{ts}] {line}");
    }
}

/// 用户取消升级：控制位在 task_queue 里，后台下载通过原子标志感知后尽快退出，
/// 不再把“已请求取消”停留在界面上直到整包下载完。
fn canceled_error() -> ZapError {
    ZapError::New(UPGRADE_CANCELED, "升级已取消".to_string())
}

fn is_upgrade_canceled(e: &ZapError) -> bool {
    matches!(e, ZapError::New(code, _) if *code == UPGRADE_CANCELED)
}

fn ensure_not_canceled(cancel: &AtomicBool) -> Result<(), ZapError> {
    if cancel.load(Ordering::SeqCst) {
        Err(canceled_error())
    } else {
        Ok(())
    }
}

/// 控制位是否已请求取消（含已被其它路径落为 canceled 的记录）。
pub async fn cancel_requested(run_id: &str) -> bool {
    matches!(
        task::get(run_id).await,
        Ok(Some(t))
            if t.control == task::CONTROL_CANCEL || t.status == task::STATUS_CANCELED
    )
}

/// 轮询取消控制位与下载字节进展；停滞超时也写入原子标志，让阻塞读取循环退出。
async fn watch_cancel(
    run_id: String,
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicU64>,
    log_path: String,
) {
    let mut last_bytes = 0u64;
    let mut changed_at = std::time::Instant::now();
    loop {
        if cancel_requested(&run_id).await {
            cancel.store(true, Ordering::SeqCst);
            return;
        }
        let bytes = progress.load(Ordering::SeqCst);
        if bytes != last_bytes {
            last_bytes = bytes;
            changed_at = std::time::Instant::now();
        }
        if changed_at.elapsed() >= DOWNLOAD_STALL_TIMEOUT {
            append_log_line(
                Path::new(&log_path),
                "Download stalled for 10 minutes, aborting upgrade",
            );
            cancel.store(true, Ordering::SeqCst);
            return;
        }
        tokio::time::sleep(CANCEL_POLL_INTERVAL).await;
    }
}

/// 下载到内存；`log` 传入时把进度（开始 / 每 8MB / 完成）追加进日志。
///
/// 大包走断点续传：连接中断后用 `Range` 从已收字节继续，避免 36MB 包每次从头下；
/// 服务端忽略 Range（返回 200）时退回整包重下。`cancel` 置位后立即中断。
fn http_get_bytes_progress(
    url: &str,
    log: Option<&Path>,
    cancel: &AtomicBool,
    progress: &AtomicU64,
) -> Result<Vec<u8>, ZapError> {
    ensure_not_canceled(cancel)?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    let mut last_error = String::new();

    for attempt in 1..=HTTP_RETRY_ATTEMPTS {
        let start = buf.len() as u64;
        let mut req = http_agent().get(url);
        if start > 0 {
            let range = format!("bytes={start}-");
            req = req.set("Range", &range);
        }
        let resp = match req.call() {
            Ok(r) => r,
            Err(e) => {
                last_error = format!("下载失败 {url}: {e}");
                if attempt == HTTP_RETRY_ATTEMPTS || !is_transient_http_error(&last_error) {
                    return Err(ZapError::New(-1, last_error));
                }
                if let Some(p) = log {
                    append_log_line(
                        p,
                        &format!(
                            "Download request failed after {} MB, retrying ({}/{HTTP_RETRY_ATTEMPTS}) …",
                            start / 1024 / 1024,
                            attempt + 1
                        ),
                    );
                }
                std::thread::sleep(HTTP_RETRY_BASE_DELAY * attempt as u32);
                continue;
            }
        };

        let status = resp.status();
        if start > 0 && status == 200 {
            // 服务端不支持 Range：只能从头来过。
            buf.clear();
            if let Some(p) = log {
                append_log_line(p, "Server ignored Range, restarting download …");
            }
        } else if status != 200 && status != 206 {
            return Err(ZapError::New(
                -1,
                format!("下载失败 {url}: 服务端返回 HTTP {status}"),
            ));
        }
        let mut last_report = buf.len() as u64;
        let content_len = resp
            .header("Content-Length")
            .and_then(|v| v.parse::<u64>().ok());
        let expected_total = if status == 206 {
            buf.len() as u64 + content_len.unwrap_or(0)
        } else {
            content_len.unwrap_or(0)
        };
        if let Some(p) = log {
            if attempt == 1 {
                match expected_total {
                    t if t > 0 => append_log_line(
                        p,
                        &format!("Download started (~{} MB)", t / 1024 / 1024 + 1),
                    ),
                    _ => append_log_line(p, "Download started …"),
                }
            } else {
                append_log_line(
                    p,
                    &format!(
                        "Resuming download from {} MB (attempt {attempt}/{HTTP_RETRY_ATTEMPTS}) …",
                        buf.len() / 1024 / 1024
                    ),
                );
            }
        }

        let mut reader = resp.into_reader();
        let mut read_error = None;
        loop {
            ensure_not_canceled(cancel)?;
            let n = match reader.read(&mut chunk) {
                Ok(n) => n,
                Err(e) => {
                    read_error = Some(format!("读取响应体失败 {url}: {e}"));
                    break;
                }
            };
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            progress.store(buf.len() as u64, Ordering::SeqCst);
            if let Some(p) = log
                && buf.len() as u64 - last_report >= 8 * 1024 * 1024
            {
                last_report = buf.len() as u64;
                append_log_line(p, &format!("Downloaded {} MB …", buf.len() / 1024 / 1024));
            }
        }
        ensure_not_canceled(cancel)?;

        if let Some(e) = read_error {
            last_error = e;
        } else if expected_total > 0 && (buf.len() as u64) < expected_total {
            last_error = format!(
                "读取响应体失败 {url}: response body closed before all bytes were read ({} / {} bytes)",
                buf.len(),
                expected_total
            );
        } else {
            if let Some(p) = log {
                append_log_line(
                    p,
                    &format!(
                        "Download complete, {} MB total",
                        buf.len() / 1024 / 1024 + 1
                    ),
                );
            }
            return Ok(buf);
        }

        if attempt == HTTP_RETRY_ATTEMPTS || !is_transient_http_error(&last_error) {
            return Err(ZapError::New(-1, last_error));
        }
        std::thread::sleep(HTTP_RETRY_BASE_DELAY * attempt as u32);
    }
    Err(ZapError::New(-1, last_error))
}

pub fn target_arch() -> Result<&'static str, ZapError> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("amd64"),
        "aarch64" => Ok("arm64"),
        other => Err(ZapError::New(
            -1,
            format!("暂不支持该架构自动升级: {other}"),
        )),
    }
}

/// 是否为 GitHub Release 渠道（GitHub 没有 latest.txt，需走 API 取最新 tag，
/// 且包体在 `.../download/v{ver}/` 路径下）。
fn is_github_channel(channel: &str) -> bool {
    channel.contains("github.com")
}

/// 从 GitHub 渠道 URL 解析 owner/repo。
///
/// `https://github.com/<owner>/<repo>/releases`（`/releases` 与尾斜杠可省）。
/// 注意先过滤空段再取下标：`https://` 里的 `//` 会切出空串，若不过滤
/// 会导致索引整体偏移，把 owner 当成 host 校验（曾因此误判格式非法）。
fn github_owner_repo(channel: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = channel.split('/').filter(|s| !s.is_empty()).collect();
    // 过滤空段后：["https:", "github.com", owner, repo, ...]
    if parts.len() < 4 || parts[1] != "github.com" {
        return None;
    }
    Some((parts[2].to_string(), parts[3].to_string()))
}

/// 查 GitHub 最新版本：解析 `https://github.com/<owner>/<repo>/releases` 推出
/// owner/repo，再调 api.github.com 读 latest release 的 tag_name。
async fn github_latest_version(channel: &str) -> Result<String, ZapError> {
    let (owner, repo) = github_owner_repo(channel).ok_or_else(|| {
        ZapError::New(
            -1,
            format!(
                "GitHub 渠道格式应为 https://github.com/<owner>/<repo>/releases，实际: {channel}"
            ),
        )
    })?;
    let api = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
    tokio::task::spawn_blocking(move || -> Result<String, ZapError> {
        let text = http_get_text(&api).map_err(|e| {
            ZapError::New(
                -1,
                format!("查询 GitHub 最新版本失败（需联网且未触发 API 限流）: {e}"),
            )
        })?;
        let tag = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| {
                v.get("tag_name")
                    .and_then(|t| t.as_str())
                    .map(|s| s.to_string())
            })
            .ok_or_else(|| {
                ZapError::New(
                    -1,
                    "GitHub API 未返回 tag_name（可能触发限流或非公开仓库）".to_string(),
                )
            })?;
        let v = tag.trim_start_matches('v').to_string();
        if v.is_empty() {
            return Err(ZapError::New(-1, "GitHub 最新版本号为空".to_string()));
        }
        Ok(v)
    })
    .await
    .map_err(|e| ZapError::New(-1, format!("GitHub 查询任务异常: {e}")))?
}

/// 镜像 latest.txt 地址：版本号来源。二者均在发布包生成并同步完成后才更新。
const MIRROR_CF_LATEST: &str = "https://mirrors.zap.sh/zap/releases/latest.txt";
const MIRROR_CN_LATEST: &str = "https://mirrors.zap.cn/zap/releases/latest.txt";

/// 版本号来源（镜像 latest.txt 顺序：cf 优先，再 cn）。仅用于版本解析，
/// 与「下载渠道」解耦——下载默认 GitHub，用户也可在面板切到 cf/cn 镜像，
/// 但版本号始终以镜像 latest.txt 为准。
pub(crate) fn version_source_urls() -> [&'static str; 2] {
    [MIRROR_CF_LATEST, MIRROR_CN_LATEST]
}

/// 查询远端渠道的最新版本号。
///
/// 版本号一律从镜像 latest.txt 取（cf 优先，再 cn），与「下载渠道」无关：
/// 镜像在发布包生成并同步完成后才更新 latest.txt，而 GitHub 刚打 tag 时安装包
/// 尚未生成，直接查 API 会拿到未就绪版本导致下载 404。因此版本号绝不依赖 GitHub。
/// 仅当两个镜像都不可达、且当前是显式 GitHub 下载渠道时，才兜底查 GitHub API。
pub async fn check_remote_version(channel: &str) -> Result<String, ZapError> {
    let channel = channel.trim_end_matches('/').to_string();
    // 渠道强制 https（insecure 模式除外）：与下载路径一致
    if !channel_allowed(&channel, load_config().allow_insecure_update != 0) {
        return Err(ZapError::New(-1, "更新渠道必须为 https://".to_string()));
    }
    // 1) 版本号从镜像 latest.txt 取（cf 优先，再 cn）
    for url in version_source_urls() {
        if let Ok(Ok(v)) = tokio::task::spawn_blocking(move || {
            let text = http_get_text(url)?;
            let v = text.trim().to_string();
            if v.is_empty() {
                Err(ZapError::New(-1, format!("{url} 返回空内容")))
            } else {
                Ok(v)
            }
        })
        .await
        {
            return Ok(v);
        }
    }
    // 2) 兜底：仅显式 GitHub 下载渠道、且两个镜像都不可达时，才查 GitHub API 取最新 tag
    if is_github_channel(&channel) {
        return github_latest_version(&channel).await;
    }
    Err(ZapError::New(
        -1,
        "无法从镜像 latest.txt 获取最新版本号（非 GitHub 渠道不会兜底查 API）".to_string(),
    ))
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// tar 包内可能带 `zap/` 顶层目录：把其中同名二进制规整到 stage 根。
fn normalize_stage(stage: &Path) {
    for bin in UPGRADE_BINS {
        let dst = stage.join(bin);
        if dst.exists() {
            continue;
        }
        if let Ok(entries) = std::fs::read_dir(stage) {
            for e in entries.flatten() {
                let src = e.path().join(bin);
                if src.is_file() {
                    let _ = std::fs::copy(&src, &dst);
                    break;
                }
            }
        }
    }
}

/// 下载发行包 → sha256 校验 → 解包 → 规整到 `stage/{run_id}/`（含 version 文件）。
/// 返回绝对路径（zapexec 端的前缀白名单校验需要绝对路径）。
pub async fn download_and_stage(
    channel: &str,
    version: &str,
    run_id: &str,
) -> Result<PathBuf, ZapError> {
    let channel = channel.trim_end_matches('/').to_string();
    // 渠道强制 https（insecure 模式除外）：避免明文渠道被中间人投毒
    let allow_insecure = load_config().allow_insecure_update != 0;
    if !channel_allowed(&channel, allow_insecure) {
        return Err(ZapError::New(
            -1,
            "更新渠道必须为 https://（离线 / 内网 http 源请在 update_config.yaml 设置 allow_insecure_update: 1）"
                .to_string(),
        ));
    }
    let version = version.trim_start_matches('v').to_string();
    let arch = target_arch()?.to_string();
    let pkg = format!("zap-v{version}-linux-{arch}.tar.gz");
    let stage = stage_dir_for(run_id);
    // 在闭包外算好并 move 进去：闭包需 'static，不能捕获 run_id(&str)
    let log_path = log_path_for(run_id);
    // 下载在 spawn_blocking 中，普通 tokio 取消无法打断；用控制位驱动原子标志，
    // 让阻塞读取循环能在下一次分片时立即退出，而不是等到整包下完。
    if cancel_requested(run_id).await {
        return Err(canceled_error());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let progress = Arc::new(AtomicU64::new(0));
    let github_proxy = mirror::github_proxy();
    let watcher = tokio::spawn(watch_cancel(
        run_id.to_string(),
        cancel.clone(),
        progress.clone(),
        log_path.clone(),
    ));
    let joined = tokio::task::spawn_blocking(move || -> Result<PathBuf, ZapError> {
        let base = if is_github_channel(&channel) {
            let direct = format!("{channel}/download/v{version}/{pkg}");
            mirror::render_github_url(&github_proxy, &direct)
                .map_err(|e| ZapError::New(-1, format!("GitHub 加速模板无效: {e}")))?
        } else {
            format!("{channel}/{pkg}")
        };
        let data = http_get_bytes_progress(
            &base,
            Some(Path::new(&log_path)),
            &cancel,
            &progress,
        )?;

        // Tier 2：发布签名（Ed25519 分离签名 {pkg}.sig）
        // 签名由 CI 私钥签署，二进制内固化发布公钥；比 sha256 更强（抗中间人替换包体）。
        if let Some(pk) = release_key::release_pubkey() {
            match http_get_text(&format!("{base}.sig")) {
                Ok(sig_hex) => release_key::verify_release_signature(&data, &sig_hex, &pk)
                    .map_err(|e| ZapError::New(-1, format!("发布签名校验失败：{e}")))?,
                Err(_) => {
                    if allow_insecure {
                        warn!("未找到发布签名 {base}.sig，insecure 模式：跳过签名校验");
                    } else {
                        return Err(ZapError::New(
                            -1,
                            format!(
                                "缺少发布签名文件 {base}.sig，拒绝安装（开启 allow_insecure_update 可跳过）"
                            ),
                        ));
                    }
                }
            }
        } else {
            warn!("未配置发布公钥，跳过签名校验（仅依赖 sha256）");
        }
        ensure_not_canceled(&cancel)?;

        // Tier 1：sha256 强校验（fail-closed，缺失 / 不匹配均拒绝）
        // 旧实现用 unwrap_or_default() 在 .sha256 取不到时静默跳过，已被绕过；
        // 现在缺失即拒绝安装（insecure 模式除外）。
        // .sha256 是 sha256sum 输出格式 "<hex>  <文件名>"（--sync 从仓库根生成时带
        // dist/ 前缀），只取第一个字段做比较，裸 hex 与带文件名两种都兼容。
        let expected = http_get_text(&format!("{base}.sha256"))
            .map_err(|e| ZapError::New(-1, format!("下载校验文件 .sha256 失败: {e}")))?
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if expected.is_empty() {
            if allow_insecure {
                warn!("缺少 .sha256，insecure 模式：跳过完整性校验");
            } else {
                return Err(ZapError::New(
                    -1,
                    format!("缺少校验文件 {base}.sha256，拒绝安装（开启 allow_insecure_update 可跳过）"),
                ));
            }
        } else {
            let actual = to_hex(&sha2::Sha256::digest(&data)).to_ascii_lowercase();
            if !actual.eq_ignore_ascii_case(&expected) {
                return Err(ZapError::New(
                    -1,
                    format!("发行包校验失败：sha256 不匹配（期望 {expected}，实际 {actual}）"),
                ));
            }
        }
        ensure_not_canceled(&cancel)?;
        // 解包（发行包来自可信渠道，Archive::unpack 足够）
        std::fs::create_dir_all(&stage).map_err(|e| {
            // 只说「Permission denied」没人修得动：升级区被 zapd（zapadm）与
            // zapupgrade（root）两种身份混写，属主一旦不一致就是这里炸。
            ZapError::New(
                -1,
                format!(
                    "创建升级目录失败: {e}（{}）—— 该目录必须对运行 zapd 的账号可写；\
                     修复：chown -R zapadm:zapadm {}",
                    stage.display(),
                    upgrade_dir().display()
                ),
            )
        })?;
        let decoder = flate2::read::GzDecoder::new(std::io::Cursor::new(data));
        let mut archive = tar::Archive::new(decoder);
        archive
            .unpack(&stage)
            .map_err(|e| ZapError::New(-1, format!("解压发行包失败: {e}")))?;
        normalize_stage(&stage);
        std::fs::write(stage.join("version"), format!("v{version}"))
            .map_err(|e| ZapError::New(-1, format!("写入版本文件失败: {e}")))?;
        ensure_not_canceled(&cancel)?;
        if stage.is_absolute() {
            Ok(stage)
        } else {
            Ok(std::env::current_dir()
                .map_err(|e| ZapError::New(-1, format!("获取工作目录失败: {e}")))?
                .join(stage))
        }
    })
    .await;
    watcher.abort();
    joined.map_err(|e| ZapError::New(-1, format!("下载升级包任务异常: {e}")))?
}

// 升级触发与收尾

/// 启动一次系统升级（手动 / 自动共用）。
///
/// 设计要点（修复「点击升级无状态、弱网请求超时、刷新卡在『正在升级』」）：
/// - 快速预检（仅拉 `latest.txt`，秒级）+ 登记运行记录后**立即返回**；
/// - 下载整包 + 拉起升级器转后台 `tokio::spawn` 执行，前端轮询日志/状态；
///   这样不会让 HTTP 请求长时间挂起被网关或前端超时掐断，用户也能实时看到进度。
pub async fn launch_update(username: &str) -> Result<LaunchInfo, ZapError> {
    if UPGRADING.swap(true, Ordering::SeqCst) {
        return Err(ZapError::New(
            -1,
            "已有升级任务正在进行中，请稍后再试".to_string(),
        ));
    }
    UPGRADING_AT.store(now_secs(), Ordering::SeqCst);

    // 快速预检（仅碰 latest.txt）+ 登记运行记录，让升级立刻在「状态/历史」可见
    let prepared = match prepare_update(username).await {
        Ok(p) => p,
        Err(e) => {
            UPGRADING.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    RUN_REGISTERED.store(true, Ordering::SeqCst);

    let info = LaunchInfo {
        run_id: prepared.run_id.clone(),
        log_path: prepared.log_path.clone(),
        latest: prepared.latest.clone(),
    };
    tokio::spawn(run_update_background(prepared));
    Ok(info)
}

/// 升级所需参数（HTTP 请求内同步准备好，下载/安装转后台执行）。
struct PreparedUpdate {
    channel: String,
    latest: String,
    run_id: String,
    log_path: String,
}

/// 快速预检：读配置、比对远端版本、登记运行记录。任何失败直接返回、不进后台。
async fn prepare_update(username: &str) -> Result<PreparedUpdate, ZapError> {
    let cfg = load_config();
    let channel = cfg.channel.clone();
    let current = current_zapd_version();

    let latest = match check_remote_version(&channel).await {
        Ok(v) => v,
        Err(e) => {
            record_check("", false, &e.to_string());
            return Err(e);
        }
    };
    if !has_update(current, &latest) {
        record_check(&latest, false, "");
        return Err(ZapError::New(-1, format!("当前已是最新版本 v{current}")));
    }
    record_check(&latest, true, "");

    let run_id = ast::generate_run_id();
    let log_path = log_path_for(&run_id);
    if let Some(parent) = Path::new(&log_path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // 先登记 running：点击后立即在升级状态/历史可见，下载进度也实时写入该日志
    ast::register_run(&run_id, ACTION_ZAP_UPDATE, &latest, username, &log_path).await?;
    Ok(PreparedUpdate {
        channel,
        latest,
        run_id,
        log_path,
    })
}

/// 用户取消：落 canceled 终态，避免队列一直停在“进行中”。
async fn finish_canceled(p: &PreparedUpdate) {
    append_log_line(Path::new(&p.log_path), "Upgrade canceled");
    ast::finish_run(&p.run_id, task::STATUS_CANCELED, -1).await;
    record_check(&p.latest, true, "");
    UPGRADING.store(false, Ordering::SeqCst);
}

/// 后台执行：下载+校验+解包 → 拉起 zapupgrade 安装。失败写日志并收尾。
async fn run_update_background(p: PreparedUpdate) {
    append_log_line(
        Path::new(&p.log_path),
        &format!(
            "New version v{} detected, downloading upgrade package (may take a few minutes on slow networks) …",
            p.latest
        ),
    );
    let stage = match download_and_stage(&p.channel, &p.latest, &p.run_id).await {
        Ok(s) => s,
        Err(e) => {
            if is_upgrade_canceled(&e) {
                finish_canceled(&p).await;
            } else {
                append_log_line(
                    Path::new(&p.log_path),
                    &format!("Download or unpack failed: {e}"),
                );
                ast::finish_run(&p.run_id, "failed", -1).await;
                record_check(&p.latest, true, &e.to_string());
                UPGRADING.store(false, Ordering::SeqCst);
            }
            return;
        }
    };
    // 包刚下载完就点取消：不再拉起安装器，直接落 canceled。
    if cancel_requested(&p.run_id).await {
        finish_canceled(&p).await;
        return;
    }
    append_log_line(
        Path::new(&p.log_path),
        "Upgrade package ready, launching the upgrader to install (the panel restarts automatically when done) …",
    );
    let resp = match zapexec::call(Request::UpgradeRun {
        run_id: p.run_id.clone(),
        stage_dir: stage.to_string_lossy().into_owned(),
        log_path: p.log_path.clone(),
    })
    .await
    {
        Ok(r) => r,
        Err(e) => {
            append_log_line(
                Path::new(&p.log_path),
                &format!("Failed to launch the upgrader: {e}"),
            );
            ast::finish_run(&p.run_id, "failed", -1).await;
            record_check(&p.latest, true, &e.to_string());
            UPGRADING.store(false, Ordering::SeqCst);
            return;
        }
    };
    if resp.code != 0 {
        let msg = format!("Failed to start the upgrader: {}", resp.message);
        append_log_line(Path::new(&p.log_path), &msg);
        ast::finish_run(&p.run_id, "failed", resp.code as i64).await;
        record_check(&p.latest, true, &msg);
        UPGRADING.store(false, Ordering::SeqCst);
        return;
    }
    // 成功：zapupgrade 会自行停服、替换二进制并重启 zapd，本进程随后退出，
    // UPGRADING 随进程自然清零，无需在此复位。
    ast::watch_log(p.run_id.clone(), p.log_path.clone());
}

/// 是否处于升级中（供状态接口使用）。
///
/// 以 `task_queue` 的 running 记录为准，并对 UPGRADING 标志做卡死自愈：
/// 后台任务意外死亡、或 zapd 在重启前异常退出时，标志可能残留为 true；
/// 此时若已无 running 记录且（已登记过 / 卡死超 180s），则自动复位，
/// 避免页面永远停在「正在升级」且无法再次触发升级。
pub async fn upgrade_in_progress() -> bool {
    if running_run().await.is_some() {
        return true;
    }
    if !UPGRADING.load(Ordering::SeqCst) {
        return false;
    }
    let elapsed = now_secs().saturating_sub(UPGRADING_AT.load(Ordering::SeqCst));
    if RUN_REGISTERED.load(Ordering::SeqCst) || elapsed > 180 {
        UPGRADING.store(false, Ordering::SeqCst);
        return false;
    }
    true
}

/// 当前 unix 秒（用于卡死超时判定）。
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 当前正在进行的系统升级（`task_queue` 中 action=zap_update 且 status=running 的最新一条）。
///
/// 进程重启后遗留的 running 记录若已写入 cancel 控制位，后台下载/安装任务已不存在，
/// 直接落 canceled，避免页面永久卡在“进行中”且无法再发起新升级。
pub async fn running_run() -> Option<ast::AppstoreRun> {
    let pool = db::get_db_pool().await;
    let run = sqlx::query_as::<_, ast::AppstoreRun>(
        "SELECT * FROM task_queue WHERE action = ? AND status = 'running' ORDER BY id DESC LIMIT 1",
    )
    .bind(ACTION_ZAP_UPDATE)
    .fetch_optional(pool)
    .await
    .ok()??;
    if run.control == task::CONTROL_CANCEL && !UPGRADING.load(Ordering::SeqCst) {
        let _ = ast::finish_run(&run.task_id, task::STATUS_CANCELED, -1).await;
        UPGRADING.store(false, Ordering::SeqCst);
        return None;
    }
    Some(run)
}

/// 系统升级历史（按时间倒序）。
pub async fn recent_update_runs(limit: i64) -> Vec<Value> {
    let pool = db::get_db_pool().await;
    let rows = sqlx::query_as::<_, ast::AppstoreRun>(
        "SELECT * FROM task_queue WHERE action = ? ORDER BY id DESC LIMIT ?",
    )
    .bind(ACTION_ZAP_UPDATE)
    .bind(limit)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    rows.into_iter().map(|r| r.to_json()).collect()
}

/// 惰性收尾：zapd 若在升级中重启，watch_log 任务会丢失，
/// 遗留 running 记录在下次访问状态时据日志 DONE 标记补全状态。
pub async fn finalize_stale_updates() {
    let pool = db::get_db_pool().await;
    let Ok(rows) = sqlx::query_as::<_, (String, String)>(
        "SELECT task_id, log_path FROM task_queue WHERE action = ? AND status = 'running'",
    )
    .bind(ACTION_ZAP_UPDATE)
    .fetch_all(pool)
    .await
    else {
        return;
    };
    for (run_id, log_path) in rows {
        let Ok(content) = std::fs::read_to_string(&log_path) else {
            continue;
        };
        if let Some(code) = content
            .rsplit(ast::DONE_MARKER)
            .next()
            .and_then(|tail| tail.split_whitespace().next())
            .and_then(|c| c.parse::<i64>().ok())
        {
            let status = if code == 0 { "success" } else { "failed" };
            ast::finish_run(&run_id, status, code).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_allowed_requires_https_unless_insecure() {
        // 默认（insecure=false）只允许 https
        assert!(channel_allowed(
            "https://mirrors.zap.cn/zap/releases",
            false
        ));
        assert!(!channel_allowed(
            "http://mirrors.zap.cn/zap/releases",
            false
        ));
        assert!(!channel_allowed("ftp://example.com/releases", false));
        assert!(!channel_allowed("mirrors.zap.cn/zap/releases", false));
        // insecure 模式放行任意 scheme
        assert!(channel_allowed("http://10.0.0.5/releases", true));
        assert!(channel_allowed("https://mirrors.zap.cn/zap/releases", true));
    }

    #[test]
    fn github_owner_repo_parses_github_url() {
        // 显式 GitHub 渠道（含 /releases 结尾）：曾因空段过滤后索引偏移被误判非法
        assert_eq!(
            github_owner_repo("https://github.com/zapsh/zap/releases"),
            Some(("zapsh".into(), "zap".into()))
        );
        // 尾斜杠 / 不带 /releases 也应可解析
        assert_eq!(
            github_owner_repo("https://github.com/zapsh/zap/"),
            Some(("zapsh".into(), "zap".into()))
        );
        assert_eq!(
            github_owner_repo("https://github.com/zapsh/zap"),
            Some(("zapsh".into(), "zap".into()))
        );
        // 非 github / 缺 owner 或 repo：拒绝
        assert_eq!(
            github_owner_repo("https://mirrors.zap.cn/zap/releases"),
            None
        );
        assert_eq!(github_owner_repo("https://github.com/zapsh"), None);
        assert_eq!(github_owner_repo("github.com/zapsh/zap/releases"), None);
    }

    #[test]
    fn transient_http_errors_are_retried_but_404_is_not() {
        assert!(is_transient_http_error(
            "请求失败 https://x: Network Error: Resource temporarily unavailable (os error 11)"
        ));
        assert!(is_transient_http_error("status code 502"));
        assert!(is_transient_http_error("operation timed out"));
        assert!(is_transient_http_error(
            "response body closed before all bytes were read"
        ));
        assert!(!is_transient_http_error("status code 404"));
        assert!(!is_transient_http_error("sha256 mismatch"));
    }

    #[test]
    fn cancel_flag_stops_staging_checks() {
        let cancel = AtomicBool::new(false);
        assert!(ensure_not_canceled(&cancel).is_ok());

        cancel.store(true, Ordering::SeqCst);
        let err = ensure_not_canceled(&cancel).unwrap_err();
        assert!(is_upgrade_canceled(&err));
        assert!(!is_upgrade_canceled(&ZapError::New(
            -1,
            "普通失败".to_string()
        )));
    }

    #[test]
    fn default_channel_is_github_but_version_from_mirror() {
        // 下载默认走 GitHub；但版本号始终从镜像 latest.txt 取（绝不依赖 GitHub API）：
        // GitHub 刚打 tag 时安装包尚未生成，查 API 会拿到未就绪版本导致下载 404。
        assert_eq!(DEFAULT_CHANNEL, "https://github.com/zapsh/zap/releases");
        assert!(is_github_channel(DEFAULT_CHANNEL));
        // 版本源顺序：cf 优先，再 cn（与 download 渠道解耦）
        assert_eq!(
            version_source_urls(),
            [
                "https://mirrors.zap.sh/zap/releases/latest.txt",
                "https://mirrors.zap.cn/zap/releases/latest.txt"
            ]
        );
    }
}
