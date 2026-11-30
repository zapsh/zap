// SPDX-License-Identifier: AGPL-3.0-only
//! 对外 URL 的基础 SSRF 校验：拒绝链路本地（含云元数据）与未指定地址。
//!
//! 内网（10/8、192.168/16）与环回刻意放行：节点纳管、本地 MinIO、内部服务
//! 反代都是正经用途。真正不能碰的是 `169.254.169.254`、`100.100.100.200`
//! 这类云元数据端点——拿到就是云账号的临时凭证。
//!
//! 非 http(s) 形态（nginx upstream 组名等）原样放行，由调用方另行判断。
//! zapd 在保存配置时校验，zapexec 在渲染脚本时再校验一遍，避免直接改库绕过。

use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};

/// 校验 URL 目标是否安全；`Err` 的理由可直接展示给用户。
pub fn check_url(raw: &str) -> Result<(), String> {
    let value = raw.trim();
    let Some(rest) = value
        .strip_prefix("http://")
        .or_else(|| value.strip_prefix("https://"))
    else {
        return Ok(());
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host_of(authority);
    if host.is_empty() {
        return Err("URL 缺少主机名".to_string());
    }

    // 域名要解析后再查：否则 `metadata.example.com` 指回 169.254 就能绕过。
    // 这一步只在配置保存 / 脚本渲染时跑，不在每请求路径上。
    let ips: Vec<IpAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![ip]
    } else {
        (host, 0)
            .to_socket_addrs()
            .map(|it| it.map(|a| a.ip()).collect())
            .unwrap_or_default()
    };
    if let Some(ip) = ips.iter().find(|ip| is_forbidden(ip)) {
        return Err(format!(
            "目标地址 {host}（{ip}）属于链路本地 / 云元数据地址，出于安全不允许"
        ));
    }
    Ok(())
}

fn host_of(authority: &str) -> &str {
    let authority = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    if let Some(inner) = authority
        .strip_prefix('[')
        .and_then(|s| s.split_once(']').map(|(host, _)| host))
    {
        return inner;
    }
    authority.split(':').next().unwrap_or(authority)
}

fn is_forbidden(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || *v4 == Ipv4Addr::new(100, 100, 100, 200)
        }
        IpAddr::V6(v6) => v6.is_unspecified() || v6.is_unicast_link_local(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_cloud_metadata_endpoints() {
        assert!(check_url("http://169.254.169.254/latest/meta-data/").is_err());
        assert!(check_url("http://100.100.100.200/latest/meta-data/").is_err());
        assert!(check_url("http://[fe80::1]:8080/").is_err());
    }

    #[test]
    fn rejects_decimal_ip_notation() {
        // 2852039166 == 169.254.169.254，glibc 的 getaddrinfo 认这种写法
        assert!(check_url("http://2852039166/").is_err());
    }

    #[test]
    fn allows_lan_and_loopback() {
        assert!(check_url("https://10.0.0.5:8443").is_ok());
        assert!(check_url("http://127.0.0.1:9000").is_ok());
        assert!(check_url("https://minio.internal:9000").is_ok());
    }

    #[test]
    fn allows_non_http_schemes() {
        assert!(check_url("upstream_backend").is_ok());
        assert!(check_url("").is_ok());
    }
}
