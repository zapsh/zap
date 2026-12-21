// SPDX-License-Identifier: AGPL-3.0-only
//! 离线下载管理器：把远程 URL 作为持久任务下载到用户自己的目录。
//!
//! 与浏览器的「下载到本地」不同，这里的文件由服务端直接写进目标账号的家目录，
//! 任务登记在 `task_queue`，进度与取消都走通用任务队列协议。用户退出登录、
//! 关掉页面都不影响下载，重新登录后仍能在任务面板里看到结果与日志。
//!
//! 安全边界：
//! - URL 仅允许 http/https 公网地址（禁止内网 / 回环 / 链路本地，防 SSRF）；
//! - 自动跳转也逐跳重新校验，且最多 5 跳；
//! - 目标目录由文件管理原有的用户沙箱校验；落盘与属主由 zapexec 的 `file.upload`
//!   按执行账号处理，面板进程本身不直接写用户家目录。

use reqwest::{Url, header::LOCATION, redirect::Policy};
use serde::Deserialize;
use std::{
    collections::HashMap,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    net::lookup_host,
    sync::{Mutex, watch},
};
use tracing::warn;

use crate::{
    db,
    routers::system_file::{actor_identity, check_access, resolve_path, user_private_prefixes},
    zap::{
        ZapError,
        jwt::Claims,
        task::{self, KIND_DOWNLOAD, STATUS_CANCELED, STATUS_FAILED, STATUS_SUCCESS, Task},
    },
    zapexec,
};
use zap_proto::Request;

/// 新建下载任务的请求体。
#[derive(Debug, Deserialize)]
pub struct StartPayload {
    pub url: String,
    /// 文件名；留空则从 URL 末段推断
    #[serde(default)]
    pub name: Option<String>,
    /// 保存目录；留空为家目录下的 `Downloads`
    #[serde(default)]
    pub dest_dir: Option<String>,
}

/// 正在运行的任务的取消开关（`task_id` → 通知接收端）。
static CANCELLERS: OnceLock<Mutex<HashMap<String, watch::Sender<bool>>>> = OnceLock::new();

fn cancellers() -> &'static Mutex<HashMap<String, watch::Sender<bool>>> {
    CANCELLERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 请求取消：写控制位之外，立刻把取消信号送到正在跑的下载流（见 `/task/cancel`）。
pub async fn cancel(task_id: &str) {
    let guard = cancellers().lock().await;
    if let Some(tx) = guard.get(task_id) {
        let _ = tx.send(true);
    }
}

/// 面板重启后的遗留任务：进程内取消开关已丢失，一律落失败并写清原因，
/// 避免任务永远停在「进行中」。
pub async fn recover() {
    let pool = db::get_db_pool().await;
    let rows: Vec<Task> = sqlx::query_as(
        "SELECT * FROM task_queue WHERE kind = ? AND status IN ('pending','running')",
    )
    .bind(KIND_DOWNLOAD)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    for t in rows {
        if let Ok(mut log) = tokio::fs::File::create(&t.log_path).await {
            append_log(
                &mut log,
                "面板已重新启动，下载流中断；请重新提交下载任务。\n__ZAP_DONE__ -1\n",
            )
            .await;
        }
        let part = part_path(&t.username, &t.task_id);
        let _ = tokio::fs::remove_file(&part).await;
        let _ = task::finish(&t.task_id, STATUS_FAILED, -1).await;
    }
}

/// 校验并登记下载任务；返回的任务记录可直接作为 API 响应。
pub async fn start(claims: &Claims, payload: StartPayload) -> Result<Task, ZapError> {
    let url = validate_url(&payload.url)?;
    let (home, tmp) = user_private_prefixes(claims).await;
    let target_dir = match payload.dest_dir.filter(|s| !s.trim().is_empty()) {
        Some(dir) => resolve_path(&dir)?,
        None => PathBuf::from(&home).join("Downloads"),
    };
    // 管理员可写入任意路径；普通用户仍限制在自己的 home / 私有 tmp 内
    check_access(claims, &target_dir, &home, &tmp)?;

    let task_id = task::new_id();
    let name = unique_name(
        &target_dir,
        &derive_name(&url, payload.name.as_deref()),
        &task_id,
    );
    let dest = target_dir.join(&name);
    let (as_user, skip_owner_check) = actor_identity(claims).await?;

    let log_path = task::log_path_in(&task::logs_dir(), &task_id);
    let t = task::enqueue(task::NewTask {
        task_id: task_id.clone(),
        kind: KIND_DOWNLOAD.to_string(),
        action: "download".to_string(),
        // pkg 存最终落地路径：结果接口 / 面板「查看文件」都用它
        pkg: dest.to_string_lossy().into_owned(),
        username: claims.sub.clone(),
        title: format!("下载 {name}"),
        log_path: log_path.clone(),
        job_key: String::new(),
        group_key: String::new(),
        group_limit: 0,
        payload: String::new(),
    })
    .await?;

    let part = part_path(&claims.sub, &task_id);
    if let Some(parent) = part.parent()
        && let Err(e) = tokio::fs::create_dir_all(parent).await
    {
        let _ = task::finish(&t.task_id, STATUS_FAILED, -1).await;
        return Err(e.into());
    }
    let (tx, rx) = watch::channel(false);
    cancellers().lock().await.insert(task_id.clone(), tx);

    let worker_task = t.clone();
    tokio::spawn(async move {
        run_worker(worker_task, url, part, dest, as_user, skip_owner_check, rx).await;
    });
    Ok(t)
}

/// 服务端下载暂存目录：`{data}/users/<user>/downloads`，属主归面板进程，
/// 同时落在 zapexec 的用户沙箱允许范围内，便于最后一步搬进目标目录。
fn part_path(username: &str, task_id: &str) -> PathBuf {
    crate::zap::appstore::data_dir()
        .join("users")
        .join(username)
        .join("downloads")
        .join(format!("{task_id}.part"))
}

fn validate_url(raw: &str) -> Result<Url, ZapError> {
    let url =
        Url::parse(raw.trim()).map_err(|e| ZapError::New(-1, format!("下载链接不合法: {e}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(ZapError::New(-1, "下载链接仅支持 http / https".to_string()));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ZapError::New(
            -1,
            "下载链接不允许携带用户名 / 密码".to_string(),
        ));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(ZapError::New(-1, "下载链接缺少主机名".to_string()));
    }
    Ok(url)
}

/// 只允许公网地址：内网探测、云元数据（169.254.169.254）、回环地址一律拒绝。
async fn ensure_public_host(url: &Url) -> Result<(), RunError> {
    let host = url.host_str().unwrap_or_default();
    let port = url
        .port_or_known_default()
        .unwrap_or(if url.scheme() == "https" { 443 } else { 80 });
    let addrs = lookup_host((host, port))
        .await
        .map_err(|e| RunError::Failed(format!("域名解析失败: {e}")))?;
    for addr in addrs {
        if !is_public_ip(addr.ip()) {
            return Err(RunError::Failed(format!(
                "出于安全考虑，禁止下载内网 / 本地地址（{host}）"
            )));
        }
    }
    Ok(())
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_multicast()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.is_documentation()
                // 0.0.0.0/8 是「本网络」，同样不可公网路由
                || a.octets()[0] == 0)
        }
        IpAddr::V6(a) => {
            let first = a.segments()[0];
            if a.is_unspecified()
                || a.is_loopback()
                || a.is_multicast()
                || a.is_unicast_link_local()
                // fc00::/7 唯一本地地址、fec0::/10 站点本地地址
                || first & 0xfe00 == 0xfc00
                || first & 0xffc0 == 0xfec0
            {
                return false;
            }
            // 兼容 / 映射的 IPv4 地址按 V4 规则判定（::1 已先被 loopback 拦下）
            match a.to_ipv4() {
                Some(v4) => is_public_ip(IpAddr::V4(v4)),
                None => true,
            }
        }
    }
}

fn derive_name(url: &Url, provided: Option<&str>) -> String {
    let raw = provided
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            url.path_segments()
                .and_then(|mut segs| segs.next_back())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "download".to_string());
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '\0'))
        .map(|c| if c.is_whitespace() { '_' } else { c })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == '_');
    if trimmed.is_empty() {
        "download".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 避免覆盖已有文件：冲突时在扩展名前加任务号后缀。
fn unique_name(dir: &Path, name: &str, task_id: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let suffix = format!("{}_{}", stem, &task_id[..task_id.len().min(8)]);
    if ext.is_empty() {
        suffix
    } else {
        format!("{suffix}.{ext}")
    }
}

/// 日志里不记录 query（可能带签名 / token）。
fn safe_url(url: &Url) -> String {
    format!(
        "{}://{}{}",
        url.scheme(),
        url.host_str().unwrap_or_default(),
        url.path()
    )
}

enum RunError {
    Canceled,
    Failed(String),
}

impl From<String> for RunError {
    fn from(value: String) -> Self {
        RunError::Failed(value)
    }
}

async fn append_log(log: &mut tokio::fs::File, text: &str) {
    let _ = log.write_all(text.as_bytes()).await;
    let _ = log.flush().await;
}

async fn run_worker(
    t: Task,
    url: Url,
    part: PathBuf,
    dest: PathBuf,
    as_user: Option<String>,
    skip_owner_check: bool,
    mut canceled: watch::Receiver<bool>,
) {
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".to_string());
    let dir = dest.parent().unwrap_or(Path::new("/"));
    let mut log = match tokio::fs::File::create(&t.log_path).await {
        Ok(f) => f,
        Err(e) => {
            warn!("创建下载日志失败 {}: {e}", t.task_id);
            let _ = task::finish(&t.task_id, STATUS_FAILED, -1).await;
            return;
        }
    };
    append_log(
        &mut log,
        &format!(
            "下载：{}\n目标：{}\n",
            safe_url(&url),
            dir.join(&name).display()
        ),
    )
    .await;

    let outcome = download_stream(&url, &part, &mut canceled, &t.task_id, &mut log).await;
    match outcome {
        Ok(bytes) => {
            append_log(
                &mut log,
                &format!("下载完成（{bytes} 字节），正在保存到目标目录…\n"),
            )
            .await;
            let resp = zapexec::call(Request::FileUpload {
                path: dir.to_string_lossy().into_owned(),
                name,
                tmp: part.to_string_lossy().into_owned(),
                as_user,
                skip_owner_check,
            })
            .await;
            match resp {
                Ok(r) if r.code == 0 => {
                    append_log(&mut log, "__ZAP_DONE__ 0\n").await;
                    let _ = task::finish(&t.task_id, STATUS_SUCCESS, 0).await;
                }
                Ok(r) => {
                    let _ = tokio::fs::remove_file(&part).await;
                    append_log(
                        &mut log,
                        &format!("保存失败：{}\n__ZAP_DONE__ {}\n", r.message, r.code),
                    )
                    .await;
                    let _ = task::finish(&t.task_id, STATUS_FAILED, r.code).await;
                }
                Err(e) => {
                    let _ = tokio::fs::remove_file(&part).await;
                    append_log(&mut log, &format!("保存失败：{e}\n__ZAP_DONE__ -1\n")).await;
                    let _ = task::finish(&t.task_id, STATUS_FAILED, -1).await;
                }
            }
        }
        Err(RunError::Canceled) => {
            let _ = tokio::fs::remove_file(&part).await;
            append_log(&mut log, "下载已取消\n__ZAP_DONE__ -1\n").await;
            let _ = task::finish(&t.task_id, STATUS_CANCELED, -1).await;
        }
        Err(RunError::Failed(e)) => {
            let _ = tokio::fs::remove_file(&part).await;
            append_log(&mut log, &format!("下载失败：{e}\n__ZAP_DONE__ -1\n")).await;
            let _ = task::finish(&t.task_id, STATUS_FAILED, -1).await;
        }
    }
    cancellers().lock().await.remove(&t.task_id);
}

/// 流式下载到 `.part` 文件：按块落盘、按块上报进度，随时响应取消信号。
async fn download_stream(
    url: &Url,
    part: &Path,
    canceled: &mut watch::Receiver<bool>,
    task_id: &str,
    log: &mut tokio::fs::File,
) -> Result<u64, RunError> {
    let client = reqwest::Client::builder()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| RunError::Failed(format!("创建 HTTP 客户端失败: {e}")))?;
    let mut current = url.clone();
    for _ in 0..5 {
        ensure_public_host(&current).await?;
        let mut resp = client
            .get(current.clone())
            .send()
            .await
            .map_err(|e| RunError::Failed(format!("请求失败: {e}")))?;
        let status = resp.status();
        if status.is_redirection() {
            let location = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| RunError::Failed("重定向响应缺少 Location".to_string()))?;
            current = current
                .join(location)
                .map_err(|e| RunError::Failed(format!("非法的重定向地址: {e}")))?;
            continue;
        }
        if !status.is_success() {
            return Err(RunError::Failed(format!("服务器返回 {}", status)));
        }

        let total = resp.content_length();
        let mut file = tokio::fs::File::create(part)
            .await
            .map_err(|e| RunError::Failed(format!("创建临时文件失败: {e}")))?;
        let mut bytes = 0u64;
        let mut last_report = 0u64;
        loop {
            if *canceled.borrow() {
                return Err(RunError::Canceled);
            }
            let chunk = resp
                .chunk()
                .await
                .map_err(|e| RunError::Failed(format!("读取响应失败: {e}")))?;
            let Some(chunk) = chunk else { break };
            file.write_all(&chunk)
                .await
                .map_err(|e| RunError::Failed(format!("写入文件失败: {e}")))?;
            bytes += chunk.len() as u64;
            let percent = match total {
                Some(n) if n > 0 => (bytes.saturating_mul(100) / n).min(100) as i64,
                _ => -1,
            };
            let should_report = bytes.saturating_sub(last_report) >= 1024 * 1024
                || total.is_some_and(|n| n > 0 && bytes >= n);
            if should_report {
                last_report = bytes;
                let _ = task::set_progress(task_id, percent).await;
                append_log(log, &format!("__ZAP_PROGRESS__ {percent}\n")).await;
            }
        }
        file.flush()
            .await
            .map_err(|e| RunError::Failed(format!("刷新文件缓冲失败: {e}")))?;
        let _ = task::set_progress(task_id, 100).await;
        return Ok(bytes);
    }
    Err(RunError::Failed("重定向次数过多".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn only_http_and_https_urls() {
        assert!(validate_url("https://example.com/a.zip?sig=1").is_ok());
        assert!(validate_url("http://example.com/a.zip").is_ok());
        assert!(validate_url("ftp://example.com/a.zip").is_err());
        assert!(validate_url("https://user:pwd@example.com/a.zip").is_err());
        assert!(validate_url("not a url").is_err());
    }

    #[test]
    fn filename_is_sanitized() {
        let url = validate_url("https://example.com/path/file%20name.zip").unwrap();
        assert_eq!(derive_name(&url, None), "file%20name.zip");
        assert_eq!(derive_name(&url, Some("../evil/name")), "evilname");
        assert_eq!(derive_name(&url, Some("  ")), "file%20name.zip");
    }

    #[test]
    fn private_addresses_are_not_public() {
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))));
        assert!(!is_public_ip(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))));
        assert!(is_public_ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))));
        assert!(!is_public_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    }
}
