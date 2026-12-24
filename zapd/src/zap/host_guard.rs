// SPDX-License-Identifier: AGPL-3.0-only
//! 面板访问域名白名单（Host 校验）与匹配规则。
//!
//! - 空清单 = 不限制（默认，兼容升级）；
//! - 条目支持精确域名、`*.` 通配（匹配任意多级子域）与 IP 字面量；
//! - Host 规范化：小写、去端口、去尾点、去 IPv6 方括号；
//! - 回环来源（127.0.0.1 / ::1）在中间件里直接放行，避免挡住本机运维与探活。
//!
//! 校验在启动时读取配置构建 [`HostGuard`]，保存到 zap.yaml 后需重启 zapd 生效
//! （与端口、绑定 IP、证书一致）。

use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use axum::{
    extract::{Extension, Request, State},
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use tracing::debug;

/// 规范化 Host：去空白、转小写、去端口与尾点、拆掉 IPv6 方括号。
pub fn normalize_host(raw: &str) -> String {
    let s = raw.trim().to_ascii_lowercase();
    let s = if let Some(rest) = s.strip_prefix('[') {
        match rest.split_once(']') {
            Some((ip, _)) => ip.to_string(),
            None => rest.to_string(),
        }
    } else if let Some((h, port)) = s.rsplit_once(':') {
        if !h.contains(':') && !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
            h.to_string()
        } else {
            s
        }
    } else {
        s
    };
    s.trim_end_matches('.').to_string()
}

/// 校验域名标签：字母数字与 `-`，非空标签、不以 `-` 开头/结尾、总长 ≤ 253。
fn valid_dns_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// 校验并规范化一条白名单条目，返回可存储的规范形式。
///
/// 允许：精确域名（`panel.example.com`）、通配（`*.example.com`，匹配任意多级子域）、
/// IPv4 / IPv6 字面量。拒绝协议前缀、端口、路径等误填。
pub fn normalize_entry(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return Err("域名不能为空".to_string());
    }
    if s.contains("://") || s.contains('/') || s.contains('?') || s.contains('#') || s.contains(' ')
    {
        return Err(format!(
            "域名格式不正确（只填主机名，不要带协议 / 端口 / 路径）：{raw}"
        ));
    }
    if s == "*" {
        return Err("不支持单独的 *，请使用 *.example.com 形式的通配".to_string());
    }
    if let Some(rest) = s.strip_prefix("*.") {
        let suffix = rest.trim_end_matches('.');
        if !valid_dns_name(suffix) || !suffix.contains('.') {
            return Err(format!("通配域名格式不正确：{raw}"));
        }
        return Ok(format!("*.{suffix}"));
    }
    if s.contains('*') {
        return Err(format!("通配符只能出现在最左侧（如 *.example.com）：{raw}"));
    }
    let s = s.trim_end_matches('.');
    if s.parse::<IpAddr>().is_ok() {
        return Ok(s.to_string());
    }
    if s.contains(':') {
        return Err(format!("域名不能带端口：{raw}"));
    }
    if valid_dns_name(s) {
        return Ok(s.to_string());
    }
    Err(format!("域名格式不正确：{raw}"))
}

/// 校验并规范化整份白名单：去空、去重、逐条校验。
pub fn normalize_allowed_hosts(raw: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        let norm = normalize_entry(item)?;
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    Ok(out)
}

/// 一条（已规范的）白名单条目是否匹配 host（host 需已 [`normalize_host`]）。
pub fn entry_matches(entry: &str, host: &str) -> bool {
    if let (Ok(eip), Ok(hip)) = (entry.parse::<IpAddr>(), host.parse::<IpAddr>()) {
        return eip == hip;
    }
    if let Some(suffix) = entry.strip_prefix("*.") {
        if host.len() > suffix.len() + 1 && host.ends_with(suffix) {
            // 确保边界是 `.`：`*.example.com` 不匹配 `evil-example.com`
            return host.as_bytes()[host.len() - suffix.len() - 1] == b'.';
        }
        return false;
    }
    entry == host
}

/// 字符串白名单整体匹配：空清单视为不限制。
pub fn is_host_allowed(host: &str, allowed: &[String]) -> bool {
    if allowed.is_empty() {
        return true;
    }
    let h = normalize_host(host);
    if h.is_empty() {
        return false;
    }
    allowed.iter().any(|e| {
        let norm = normalize_entry(e).unwrap_or_else(|_| e.trim().to_ascii_lowercase());
        entry_matches(&norm, &h)
    })
}

/// 启动时构建的访问域名守卫（读取 zap.yaml 的 `server.allowed_hosts` / `default_host`）。
#[derive(Debug, Clone, Default)]
pub struct HostGuard {
    /// 配置了非空清单即启用（即使条目全非法也保持启用，避免误配后静默放开）。
    enabled: bool,
    allowed: Vec<String>,
    default_host: String,
    port: u16,
}

impl HostGuard {
    pub fn new(allowed: &[String], default_host: &str, port: u16) -> Self {
        let enabled = !allowed.is_empty();
        let allowed = allowed
            .iter()
            .filter_map(|e| normalize_entry(e).ok())
            .collect();
        let dh = normalize_host(default_host);
        let default_host = if !dh.is_empty() && !dh.starts_with('*') && normalize_entry(&dh).is_ok()
        {
            dh
        } else {
            String::new()
        };
        Self {
            enabled,
            allowed,
            default_host,
            port,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn allows(&self, host: &str) -> bool {
        if !self.enabled {
            return true;
        }
        let h = normalize_host(host);
        if h.is_empty() {
            return false;
        }
        self.allowed.iter().any(|e| entry_matches(e, &h))
    }

    pub fn default_host(&self) -> &str {
        &self.default_host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// 非白名单 Host 的明文 HTTP 跳转地址；未配置 `default_host` 时返回 `None`。
    pub fn redirect_url(&self, path_and_query: &str) -> Option<String> {
        if self.default_host.is_empty() {
            return None;
        }
        let host = if self.default_host.parse::<Ipv6Addr>().is_ok() {
            format!("[{}]", self.default_host)
        } else {
            self.default_host.clone()
        };
        let authority = if self.port == 443 {
            host
        } else {
            format!("{host}:{}", self.port)
        };
        Some(format!("https://{authority}{path_and_query}"))
    }
}

/// 请求 Host：HTTP/2 下浏览器用 `:authority`（hyper 放到 URI authority），Host 头仅作回退。
pub fn request_host(req: &Request) -> String {
    req.uri()
        .authority()
        .map(|a| a.as_str().to_string())
        .or_else(|| {
            req.headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        })
        .unwrap_or_default()
}

/// axum 中间件：非回环来源且 Host 不在白名单时返回 421。
pub async fn guard_middleware(
    State(guard): State<Arc<HostGuard>>,
    Extension(client_addr): Extension<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    if !guard.is_enabled() || client_addr.ip().is_loopback() {
        return next.run(req).await;
    }
    let host = request_host(&req);
    if guard.allows(&host) {
        return next.run(req).await;
    }
    debug!(
        "host guard rejected request: host={} client={}",
        host, client_addr
    );
    (StatusCode::MISDIRECTED_REQUEST, "host not allowed").into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_host_strips_port_case_and_trailing_dot() {
        assert_eq!(
            normalize_host("Panel.Example.COM:2663"),
            "panel.example.com"
        );
        assert_eq!(normalize_host("panel.example.com."), "panel.example.com");
        assert_eq!(normalize_host("[2001:DB8::1]:2663"), "2001:db8::1");
        assert_eq!(normalize_host("2001:db8::1"), "2001:db8::1");
        assert_eq!(normalize_host("  127.0.0.1:80 "), "127.0.0.1");
    }

    #[test]
    fn normalize_entry_accepts_domain_wildcard_ip_and_rejects_junk() {
        assert_eq!(
            normalize_entry(" Panel.Example.com ").unwrap(),
            "panel.example.com"
        );
        assert_eq!(normalize_entry("*.Example.com").unwrap(), "*.example.com");
        assert_eq!(normalize_entry("203.0.113.10").unwrap(), "203.0.113.10");
        assert_eq!(normalize_entry("2001:db8::1").unwrap(), "2001:db8::1");
        assert!(normalize_entry("https://panel.example.com").is_err());
        assert!(normalize_entry("panel.example.com:2663").is_err());
        assert!(normalize_entry("panel.example.com/x").is_err());
        assert!(normalize_entry("*").is_err());
        assert!(normalize_entry("a.*.com").is_err());
        assert!(normalize_entry("*.com").is_err());
    }

    #[test]
    fn wildcard_matches_any_depth_but_not_apex_or_fake_suffix() {
        let entry = "*.example.com";
        assert!(entry_matches(entry, "a.example.com"));
        assert!(entry_matches(entry, "a.b.example.com"));
        assert!(!entry_matches(entry, "example.com"));
        assert!(!entry_matches(entry, "evil-example.com"));
        assert!(!entry_matches(entry, "example.com.evil.com"));
    }

    #[test]
    fn guard_allows_only_listed_hosts_and_empty_means_open() {
        let open = HostGuard::new(&[], "", 2663);
        assert!(!open.is_enabled());
        assert!(open.allows("anything.example.com"));

        let guard = HostGuard::new(
            &[
                "panel.example.com".to_string(),
                "*.example.org".to_string(),
                "2001:db8::1".to_string(),
            ],
            "panel.example.com",
            2663,
        );
        assert!(guard.is_enabled());
        assert!(guard.allows("panel.example.com"));
        assert!(guard.allows("PANEL.EXAMPLE.COM:2663"));
        assert!(guard.allows("sub.example.org"));
        assert!(guard.allows("a.b.example.org"));
        assert!(guard.allows("2001:0db8::1"));
        assert!(!guard.allows("evil.com"));
        assert!(!guard.allows(""));
    }

    #[test]
    fn redirect_url_keeps_configured_port_and_brackets_ipv6() {
        let g = HostGuard::new(&["panel.example.com".into()], "panel.example.com", 2663);
        assert_eq!(
            g.redirect_url("/login?x=1").as_deref(),
            Some("https://panel.example.com:2663/login?x=1")
        );
        let g443 = HostGuard::new(&["panel.example.com".into()], "panel.example.com", 443);
        assert_eq!(
            g443.redirect_url("/").as_deref(),
            Some("https://panel.example.com/")
        );
        let v6 = HostGuard::new(&["panel.example.com".into()], "2001:db8::1", 2663);
        assert_eq!(
            v6.redirect_url("/").as_deref(),
            Some("https://[2001:db8::1]:2663/")
        );
        let none = HostGuard::new(&["panel.example.com".into()], "", 2663);
        assert_eq!(none.redirect_url("/"), None);
    }
}
