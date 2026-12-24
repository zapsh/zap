// SPDX-License-Identifier: AGPL-3.0-only
//! 「系统设置 → Zap 设置」后端：面板自身运行参数（zap.yaml 的 `server.*`）。
//!
//! 四个 Tab 一一对应配置字段：
//! - 服务设置：`server.address`（绑定 IP） / `server.port`（监听端口）
//! - SSL 证书：`server.cert_file` / `server.key_file`（自签 / 证书库 / 手动粘贴）
//! - 访问前缀：`server.url_prefix`
//! - 配置文件：只读展示 zap.yaml 实际路径与内容（排查"改了没生效"）
//!
//! 保存流程：校验 → 写入证书/私钥文件 → 更新内存配置 → 落盘 zap.yaml。
//! 端口、绑定 IP、证书、URL 前缀都在进程启动时生效，保存后需重启 zapd。
//!
//! 端点（均仅 admin）：
//! - GET  /system/config/zap               读取配置 / 当前证书信息 / 可选证书
//! - POST /system/config/zap               保存（按 Tab 部分提交）
//! - POST /system/config/zap/ssl/self-sign 重新生成自签证书

use std::net::{IpAddr, SocketAddr};
use std::path::Path;

use axum::{Json, extract::Extension};
use serde::Deserialize;
use serde_json::json;
use tracing::info;

use crate::db;
use crate::routers::ssl;
use crate::zap::ZapError;
use crate::zap::ZapJsonResult;
use crate::zap::audit;
use crate::zap::cache_clean;
use crate::zap::jwt::ValidatedClaims;
use crate::zap::jwt::is_admin;
use crate::zap::security_check;

// 证书来源持久化（{data}/server_env.yaml 的 conf 区，避免塞进 zap.yaml）

const K_SSL_SOURCE: &str = "zap_ssl_source";
const K_SSL_CERT_ID: &str = "zap_ssl_cert_id";

/// 证书来源：self-signed（自动生成）/ library（证书库）/ manual（手动粘贴）
const SRC_SELF: &str = "self-signed";
const SRC_LIBRARY: &str = "library";
const SRC_MANUAL: &str = "manual";

fn conf_get(key: &str) -> String {
    crate::zap::server_env::conf_get(key).unwrap_or_default()
}

fn conf_set(key: &str, value: &str) {
    crate::zap::server_env::conf_set(key, value, "Zap 设置");
}

/// 当前允许访问的域名清单（用于自签证书 SAN）。
fn current_allowed_hosts() -> Vec<String> {
    crate::config::get_config()
        .read()
        .map(|c| c.server.allowed_hosts.clone())
        .unwrap_or_default()
}

/// 当前生效的服务配置快照。
fn server_snapshot() -> Result<(String, u16, String, String, String), String> {
    let guard = crate::config::get_config()
        .read()
        .map_err(|_| "配置读取失败".to_string())?;
    Ok((
        guard.server.address.clone(),
        guard.server.port,
        guard.server.url_prefix.clone(),
        guard.server.cert_file.clone(),
        guard.server.key_file.clone(),
    ))
}

// GET /system/config/zap

#[derive(sqlx::FromRow, Debug, serde::Serialize)]
struct CertOption {
    id: i64,
    name: String,
    domains: String,
    cert_type: String,
    not_after: i64,
}

/// 证书库可选证书（供「证书库」来源下拉选择）。
async fn cert_options() -> Vec<CertOption> {
    let pool = db::get_db_pool().await;
    sqlx::query_as("SELECT id, name, domains, cert_type, not_after FROM ssl_cert ORDER BY id DESC")
        .fetch_all(pool)
        .await
        .unwrap_or_default()
}

/// 读取证书 / 私钥文件，解析出页面上展示的证书信息。
async fn inspect_ssl(cert_file: &str, key_file: &str) -> serde_json::Value {
    let cert_pem = tokio::fs::read_to_string(cert_file)
        .await
        .unwrap_or_default();
    let key_pem = tokio::fs::read_to_string(key_file)
        .await
        .unwrap_or_default();
    let exists = !cert_pem.trim().is_empty() && !key_pem.trim().is_empty();

    let mut info = json!({
        "exists": exists,
        "cert_file": cert_file,
        "key_file": key_file,
        "cert_exists": !cert_pem.trim().is_empty(),
        "key_exists": !key_pem.trim().is_empty(),
        "common_name": "",
        "domains": "",
        "issuer": "",
        "not_before": 0,
        "not_after": 0,
        "days_left": 0,
        "self_signed": false,
        "key_match": serde_json::Value::Null,
        "error": "",
    });

    let parsed = if cert_pem.trim().is_empty() {
        None
    } else {
        ssl::parse_certificate(&cert_pem)
    };
    let Some(p) = parsed else {
        if !cert_pem.trim().is_empty() {
            info["error"] = json!("证书文件无法解析，请确认是 PEM 格式证书");
        }
        return info;
    };

    let now = chrono::Local::now().timestamp();
    info["common_name"] = json!(p.common_name);
    info["domains"] = json!(p.domains_str);
    info["issuer"] = json!(p.issuer);
    info["not_before"] = json!(p.not_before);
    info["not_after"] = json!(p.not_after);
    info["days_left"] = json!((p.not_after - now) / 86400);
    info["self_signed"] = json!(!p.subject.is_empty() && p.subject == p.issuer);

    if !key_pem.trim().is_empty() {
        match ssl::key_matches(&cert_pem, &key_pem) {
            Ok(m) => info["key_match"] = json!(m),
            Err(e) => {
                info["key_match"] = json!(false);
                info["error"] = json!(e);
            }
        }
    }
    info
}

/// GET /system/config/zap —— Zap 设置面板的数据。
///
/// **只回路径，不回配置文件内容**：zap.yaml 里有 `jwt.jwt_secure`（签发管理员
/// JWT 的密钥），拿到它就能自行签一张永久有效的管理员 token，改密码、踢会话都
/// 挡不住。这个界面是只读展示，把文件摊开没有任何功能价值，却把密钥送进浏览器
/// （截图、投屏、HAR 导出、剪贴板都是泄露面）。要看完整内容请 SSH 直接读文件。
pub async fn zap_get(claims: ValidatedClaims) -> ZapJsonResult {
    if !is_admin(&claims) {
        return Err(ZapError::New(-1, "仅管理员可查看 Zap 设置".to_string()));
    }
    let (address, port, url_prefix, cert_file, key_file) =
        server_snapshot().map_err(|e| ZapError::New(-1, e))?;
    let (allowed_hosts, default_host) = {
        let guard = crate::config::get_config()
            .read()
            .map_err(|_| ZapError::New(-1, "配置读取失败".to_string()))?;
        (
            guard.server.allowed_hosts.clone(),
            guard.server.default_host.clone(),
        )
    };
    let path = crate::config::config_path();

    let source = conf_get(K_SSL_SOURCE);
    let source = if source.is_empty() {
        SRC_SELF.to_string()
    } else {
        source
    };
    let cert_id: i64 = conf_get(K_SSL_CERT_ID).parse().unwrap_or(0);

    Ok(Json(json!({
        "code": 0,
        "message": "OK",
        "data": {
            "config_path": path.display().to_string(),
            "config_exists": path.exists(),
            "server": {
                "address": address,
                "port": port,
                "url_prefix": url_prefix,
                "url_prefix_path": crate::config::url_prefix_path(),
                "allowed_hosts": allowed_hosts,
                "default_host": default_host,
            },
            "ssl": {
                "source": source,
                "cert_id": cert_id,
                // 当前面板实际加载的证书信息（来自 cert_file/key_file）
                "current": inspect_ssl(&cert_file, &key_file).await,
            },
            "certs": cert_options().await,
        }
    })))
}

// POST /system/config/zap

#[derive(Debug, Default, Deserialize)]
pub struct ZapServerPane {
    pub address: Option<String>,
    pub port: Option<u16>,
    pub url_prefix: Option<String>,
    /// 允许访问面板的域名 / IP 白名单（空 = 不限制）
    pub allowed_hosts: Option<Vec<String>>,
    /// 非白名单明文 HTTP 访问跳转到的默认域名（留空 = 拒绝）
    pub default_host: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ZapSslPane {
    /// self-signed / library / manual
    pub source: Option<String>,
    /// 来源为 library 时选择的证书库证书 ID
    pub cert_id: Option<i64>,
    pub cert_file: Option<String>,
    pub key_file: Option<String>,
    /// 来源为 manual 时粘贴的 PEM（证书可含中间链）
    pub cert_content: Option<String>,
    pub key_content: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ZapSavePayload {
    pub server: Option<ZapServerPane>,
    pub ssl: Option<ZapSslPane>,
}

/// 规范化 URL 前缀并校验字符集：只允许字母数字与 `._-~/`。
fn validate_prefix(raw: &str) -> Result<String, String> {
    let p = crate::config::normalize_url_prefix(raw);
    if p.is_empty() {
        return Ok(String::new());
    }
    if p.len() > 64 {
        return Err("URL 前缀过长（最多 64 个字符）".to_string());
    }
    for seg in p.split('/') {
        if seg.is_empty()
            || !seg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
        {
            return Err("URL 前缀只能包含字母、数字以及 . _ - ~ /".to_string());
        }
    }
    Ok(p)
}

/// 校验并应用「服务设置」Tab。
fn apply_server(pane: &ZapServerPane) -> Result<String, String> {
    let mut address: Option<String> = None;
    if let Some(a) = &pane.address {
        let a = a.trim().to_string();
        if a.is_empty() {
            return Err("绑定 IP 不能为空".to_string());
        }
        if a.parse::<IpAddr>().is_err() {
            return Err("绑定 IP 格式不正确（示例：0.0.0.0、192.168.1.10、::）".to_string());
        }
        address = Some(a);
    }
    let mut port: Option<u16> = None;
    if let Some(p) = pane.port {
        if p == 0 {
            return Err("监听端口需在 1 - 65535 之间".to_string());
        }
        port = Some(p);
    }
    let mut prefix: Option<String> = None;
    if let Some(u) = &pane.url_prefix {
        prefix = Some(validate_prefix(u)?);
    }
    let mut allowed_hosts: Option<Vec<String>> = None;
    if let Some(list) = &pane.allowed_hosts {
        allowed_hosts = Some(crate::zap::host_guard::normalize_allowed_hosts(list)?);
    }
    let mut default_host: Option<String> = None;
    if let Some(dh) = &pane.default_host {
        let raw = dh.trim();
        if raw.is_empty() {
            default_host = Some(String::new());
        } else {
            let norm = crate::zap::host_guard::normalize_entry(raw)?;
            if norm.starts_with('*') {
                return Err("默认跳转域名不能使用通配符".to_string());
            }
            default_host = Some(norm);
        }
    }

    if address.is_none()
        && port.is_none()
        && prefix.is_none()
        && allowed_hosts.is_none()
        && default_host.is_none()
    {
        return Ok("服务设置未变更".to_string());
    }

    // 默认跳转域名必须在（保存后的）允许清单内，且非空清单不配默认域名时拒绝非白名单访问
    {
        let (cur_allowed, cur_default) = {
            let guard = crate::config::get_config()
                .read()
                .map_err(|_| "配置读取失败".to_string())?;
            (
                guard.server.allowed_hosts.clone(),
                guard.server.default_host.clone(),
            )
        };
        let eff_allowed = allowed_hosts.as_ref().unwrap_or(&cur_allowed);
        let eff_default = default_host.as_ref().unwrap_or(&cur_default);
        if !eff_default.is_empty()
            && !crate::zap::host_guard::is_host_allowed(eff_default, eff_allowed)
        {
            return Err("默认跳转域名必须包含在允许访问的域名清单中".to_string());
        }
    }

    let mut detail = Vec::new();
    if let Some(a) = &address {
        detail.push(format!("address={a}"));
    }
    if let Some(p) = port {
        detail.push(format!("port={p}"));
    }
    if let Some(u) = &prefix {
        detail.push(format!(
            "url_prefix={}",
            if u.is_empty() { "(空)" } else { u }
        ));
    }
    if let Some(list) = &allowed_hosts {
        detail.push(format!(
            "allowed_hosts={}",
            if list.is_empty() {
                "(空)".to_string()
            } else {
                list.join("|")
            }
        ));
    }
    if let Some(dh) = &default_host {
        detail.push(format!(
            "default_host={}",
            if dh.is_empty() { "(空)" } else { dh }
        ));
    }

    crate::config::mutate_config(|c| {
        if let Some(a) = &address {
            c.server.address = a.clone();
        }
        if let Some(p) = port {
            c.server.port = p;
        }
        if let Some(u) = &prefix {
            c.server.url_prefix = u.clone();
        }
        if let Some(list) = &allowed_hosts {
            c.server.allowed_hosts = list.clone();
        }
        if let Some(dh) = &default_host {
            c.server.default_host = dh.clone();
        }
    })?;

    Ok(detail.join(","))
}

/// 路径校验：非空、长度受限，禁止空字节。
fn normalize_path(raw: &str, label: &str) -> Result<String, String> {
    let p = raw.trim().to_string();
    if p.is_empty() {
        return Err(format!("{label}不能为空"));
    }
    if p.len() > 512 {
        return Err(format!("{label}路径过长（最多 512 个字符）"));
    }
    if p.contains('\0') {
        return Err(format!("{label}路径不合法"));
    }
    Ok(p)
}

/// 写 PEM 文件（自动建目录；私钥落 600，证书落 644）。
async fn write_pem(path: &str, content: &str, secret: bool) -> Result<(), String> {
    if let Some(parent) = Path::new(path).parent()
        && !parent.as_os_str().is_empty()
        && let Err(e) = tokio::fs::create_dir_all(parent).await
    {
        return Err(format!("创建目录失败 {}: {e}", parent.display()));
    }
    let mut text = content.trim_end().to_string();
    text.push('\n');
    tokio::fs::write(path, text)
        .await
        .map_err(|e| format!("写入 {path} 失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if secret { 0o600 } else { 0o644 };
        let _ = tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).await;
    }
    Ok(())
}

/// 解析「SSL 证书」Tab，返回 `(证书文件路径, 私钥文件路径, 证书PEM, 私钥PEM, 来源, 证书ID)`。
async fn resolve_ssl(
    pane: &ZapSslPane,
) -> Result<(String, String, String, String, String, i64), String> {
    let (cur_cert, _, _, _, cur_key) = server_snapshot()?;
    let cert_file = match &pane.cert_file {
        Some(v) => normalize_path(v, "证书文件路径")?,
        None => cur_cert,
    };
    let key_file = match &pane.key_file {
        Some(v) => normalize_path(v, "私钥文件路径")?,
        None => cur_key,
    };
    if cert_file == key_file {
        return Err("证书文件与私钥文件不能是同一个文件".to_string());
    }

    let source = pane
        .source
        .clone()
        .unwrap_or_else(|| SRC_SELF.to_string())
        .trim()
        .to_lowercase();

    match source.as_str() {
        SRC_SELF => {
            if !crate::zap::certmgr::ensure_certs_with_hosts(
                &cert_file,
                &key_file,
                &current_allowed_hosts(),
            ) {
                return Err("自签证书生成失败，请检查目标目录是否可写".to_string());
            }
            let cert = tokio::fs::read_to_string(&cert_file)
                .await
                .unwrap_or_default();
            let key = tokio::fs::read_to_string(&key_file)
                .await
                .unwrap_or_default();
            if cert.trim().is_empty() || key.trim().is_empty() {
                return Err("自签证书生成后仍读取不到内容，请检查文件权限".to_string());
            }
            Ok((cert_file, key_file, cert, key, SRC_SELF.to_string(), 0))
        }
        SRC_LIBRARY => {
            let id = pane.cert_id.unwrap_or(0);
            if id <= 0 {
                return Err("请选择要使用的证书".to_string());
            }
            let pool = db::get_db_pool().await;
            let row: Option<(String, String, String)> = sqlx::query_as(
                "SELECT cert_content, key_content, ca_bundle FROM ssl_cert WHERE id = ?",
            )
            .bind(id)
            .fetch_optional(pool)
            .await
            .map_err(|e| format!("读取证书失败: {e}"))?;
            let (cert, key, ca) = row.ok_or_else(|| "所选证书不存在".to_string())?;
            // 私钥解密（历史明文行兼容）；磁盘/备份中始终为密文
            let key = crate::zap::crypto::decrypt_at_rest(&key);
            if cert.trim().is_empty() {
                return Err("所选证书缺少证书内容".to_string());
            }
            if key.trim().is_empty() {
                return Err("所选证书缺少私钥内容".to_string());
            }
            match ssl::key_matches(&cert, &key) {
                Ok(true) => {}
                Ok(false) => return Err("所选证书与它的私钥不匹配，无法用于面板".to_string()),
                Err(e) => return Err(format!("证书校验失败：{e}")),
            }
            // 中间链拼在叶子证书之后，构成 Nginx/OpenSSL 习惯的 fullchain
            let full = if ca.trim().is_empty() {
                cert
            } else {
                format!("{}\n{}", cert.trim_end(), ca.trim_end())
            };
            Ok((cert_file, key_file, full, key, SRC_LIBRARY.to_string(), id))
        }
        SRC_MANUAL => {
            let cert = pane.cert_content.clone().unwrap_or_default();
            let key = pane.key_content.clone().unwrap_or_default();
            if cert.trim().is_empty() {
                return Err("请粘贴证书内容（PEM 格式）".to_string());
            }
            if key.trim().is_empty() {
                return Err("请粘贴私钥内容（PEM 格式）".to_string());
            }
            if ssl::parse_certificate(&cert).is_none() {
                return Err("证书无法解析，请粘贴 PEM 格式的证书".to_string());
            }
            match ssl::key_matches(&cert, &key) {
                Ok(true) => {}
                Ok(false) => return Err("证书与私钥不匹配，请检查后重试".to_string()),
                Err(e) => return Err(e),
            }
            Ok((cert_file, key_file, cert, key, SRC_MANUAL.to_string(), 0))
        }
        other => Err(format!("不支持的证书来源：{other}")),
    }
}

pub async fn zap_save(
    claims: ValidatedClaims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<ZapSavePayload>,
) -> ZapJsonResult {
    if !is_admin(&claims) {
        return Err(ZapError::New(-1, "仅管理员可修改 Zap 设置".to_string()));
    }
    if payload.server.is_none() && payload.ssl.is_none() {
        return Err(ZapError::New(-1, "没有需要保存的内容".to_string()));
    }

    let mut details: Vec<String> = Vec::new();

    if let Some(s) = &payload.server {
        details.push(apply_server(s).map_err(|e| ZapError::New(-1, e))?);
    }
    if let Some(s) = &payload.ssl {
        let (cert_file, key_file, cert, key, source, cert_id) =
            resolve_ssl(s).await.map_err(|e| ZapError::New(-1, e))?;
        write_pem(&cert_file, &cert, false)
            .await
            .map_err(|e| ZapError::New(-1, e))?;
        write_pem(&key_file, &key, true)
            .await
            .map_err(|e| ZapError::New(-1, e))?;
        crate::config::mutate_config(|c| {
            c.server.cert_file = cert_file.clone();
            c.server.key_file = key_file.clone();
        })
        .map_err(|e| ZapError::New(-1, e))?;
        conf_set(K_SSL_SOURCE, &source);
        conf_set(K_SSL_CERT_ID, &cert_id.to_string());
        details.push(format!(
            "ssl={source},cert_file={cert_file},key_file={key_file}"
        ));
        info!("panel ssl updated: source={source} cert={cert_file} key={key_file}");
    }

    let detail = details.join(" | ");
    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "zap_config_save",
        "system",
        &detail,
    )
    .await;

    let message = "已保存到 zap.yaml，重启 Zap 服务后生效".to_string();

    Ok(Json(json!({ "code": 0, "message": message })))
}

// POST /system/config/zap/ssl/self-sign

/// 重新生成自签证书：删除现有文件后由 certmgr 重新签发（10 年，CN=zap-local）。
pub async fn ssl_self_sign(
    claims: ValidatedClaims,
    Extension(client_addr): Extension<SocketAddr>,
) -> ZapJsonResult {
    if !is_admin(&claims) {
        return Err(ZapError::New(-1, "仅管理员可操作面板证书".to_string()));
    }
    let (_, _, _, cert_file, key_file) = server_snapshot().map_err(|e| ZapError::New(-1, e))?;
    let _ = tokio::fs::remove_file(&cert_file).await;
    let _ = tokio::fs::remove_file(&key_file).await;
    if !crate::zap::certmgr::ensure_certs_with_hosts(
        &cert_file,
        &key_file,
        &current_allowed_hosts(),
    ) {
        return Err(ZapError::New(
            -1,
            "自签证书生成失败，请检查目标目录是否可写".to_string(),
        ));
    }
    conf_set(K_SSL_SOURCE, SRC_SELF);
    conf_set(K_SSL_CERT_ID, "0");

    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "zap_ssl_self_sign",
        "system",
        &format!("cert_file={cert_file}"),
    )
    .await;

    Ok(Json(json!({
        "code": 0,
        "message": "已重新生成自签证书，重启 Zap 服务后生效"
    })))
}

// 缓存清理（appstore 安装日志 / 编译产物 / 下载缓存）

/// 清理目标列表（与 cache_clean 模块的 TARGET_* 常量一致）。
#[derive(Debug, Default, Deserialize)]
pub struct CacheCleanPayload {
    pub targets: Vec<String>,
}

/// GET /system/config/zap/cache —— 预览各目标可清理量与"运行中"保护数。
pub async fn zap_cache_get(claims: ValidatedClaims) -> ZapJsonResult {
    if !is_admin(&claims) {
        return Err(ZapError::New(-1, "仅管理员可查看缓存清理".to_string()));
    }
    let stats = cache_clean::analyze_all().await;
    Ok(Json(json!({
        "code": 0,
        "message": "OK",
        "data": { "targets": stats }
    })))
}

/// POST /system/config/zap/cache/clean —— 清理所选目标，跳过正在运行的任务。
pub async fn zap_cache_clean(
    claims: ValidatedClaims,
    Json(payload): Json<CacheCleanPayload>,
) -> ZapJsonResult {
    if !is_admin(&claims) {
        return Err(ZapError::New(-1, "仅管理员可清理缓存".to_string()));
    }
    if payload.targets.is_empty() {
        return Err(ZapError::New(-1, "请选择要清理的项目".to_string()));
    }
    let results = cache_clean::clean(&payload.targets)
        .await
        .map_err(|e| ZapError::New(-1, e.to_string()))?;
    let total_freed: u64 = results.iter().map(|r| r.freed).sum();
    let total_removed: u64 = results.iter().map(|r| r.removed).sum();
    let skipped: u64 = results.iter().map(|r| r.skipped_running).sum();
    let failed: u64 = results.iter().map(|r| r.failed).sum();

    let detail = format!(
        "targets={:?} removed={} freed={} skipped_running={} failed={}",
        payload.targets, total_removed, total_freed, skipped, failed
    );
    audit::log(Some(&claims), None, "zap_cache_clean", "system", &detail).await;

    Ok(Json(json!({
        "code": 0,
        "message": "清理完成",
        "data": {
            "results": results,
            "total_freed": total_freed,
            "total_removed": total_removed,
            "skipped_running": skipped,
            "failed": failed,
        }
    })))
}

// 安全检测（Zap 运行环境权限 / 配置安全）

/// GET /system/config/zap/security —— 运行安全检测，返回分类后的检查结果。
pub async fn zap_security(claims: ValidatedClaims) -> ZapJsonResult {
    if !is_admin(&claims) {
        return Err(ZapError::New(-1, "仅管理员可运行安全检测".to_string()));
    }
    let checks = security_check::run_all().await;
    Ok(Json(json!({
        "code": 0,
        "message": "OK",
        "data": { "checks": checks }
    })))
}
