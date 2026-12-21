// SPDX-License-Identifier: AGPL-3.0-only
//! 包下载源配置：存在 `{data}/server_env.yaml` 的 `conf.pkg_mirror`。
//!
//! 三种源：国内 `https://mirrors.zap.cn/pkg`（默认）、Cloudflare `https://mirrors.zap.sh/pkg`
//! （海外）、本地目录 `/opt/zap-pkg` 或 `file:///opt/zap-pkg`（离线机房，运维预先按相同
//! 目录结构放包，如 `/opt/zap-pkg/php/php-8.3.6.tar.gz`）。
//!
//! 与功能开关等运行时设置共用 `server_env`：面板写、zapexec 读后注入 `ZAP_PKG_MIRROR`
//! （见 `verbs/appstore::base_env`），脚本侧由 `bash_utils::pkg_mirror()` 消费。
//! `fetch_file` 认得 `/path` 与 `file:///path`，本地目录源直接 `cp`，不发网络请求。

use std::path::PathBuf;

use crate::zap::server_env;

const CONF_KEY: &str = "pkg_mirror";
const REMARK: &str = "应用商店包下载源";
const LEGACY_FILE: &str = "mirror.yaml";

/// GitHub 加速模板配置：空串表示直连 GitHub。
const GH_CONF_KEY: &str = "github_proxy_template";
const GH_REMARK: &str = "GitHub 下载加速模板";
pub const DEFAULT_GITHUB_PROXY: &str = "";

/// 国内镜像（默认）。
pub const MIRROR_CN: &str = "https://mirrors.zap.cn/pkg";
/// Cloudflare 镜像：海外 / 国内源不通时的备选。
pub const MIRROR_CF: &str = "https://mirrors.zap.sh/pkg";
/// 未配置时的取值。
pub const DEFAULT_PKG_MIRROR: &str = MIRROR_CN;

const MAX_LEN: usize = 512;

/// 当前生效的下载源：优先 conf，未设置时迁移旧文件，再退回默认。
pub fn pkg_mirror() -> String {
    if let Some(v) = server_env::conf_get(CONF_KEY) {
        return validate(&v).unwrap_or_else(|_| DEFAULT_PKG_MIRROR.to_string());
    }
    migrate_legacy().unwrap_or_else(|| DEFAULT_PKG_MIRROR.to_string())
}

/// 当前 GitHub 加速模板；未配置或配置失效时直连。
pub fn github_proxy() -> String {
    server_env::conf_get(GH_CONF_KEY)
        .and_then(|v| validate_github_proxy(&v).ok())
        .unwrap_or_else(|| DEFAULT_GITHUB_PROXY.to_string())
}

/// 保存 GitHub 加速模板（空串表示恢复直连）。
pub fn save_github_proxy(raw: &str) -> Result<String, String> {
    let value = validate_github_proxy(raw)?;
    server_env::try_conf_set(GH_CONF_KEY, &value, GH_REMARK)
        .map_err(|e| format!("保存 GitHub 加速模板失败：{e}"))?;
    Ok(value)
}

/// 校验模板：只收 http(s)，支持 `{URL}` / `{ENC}` / `{PATH}` 三种占位符且至多一个。
/// 只填域名时按 `{PATH}` 自动补全（如 `https://gh.zap.dev` → `https://gh.zap.dev/{PATH}`）。
/// 空串合法（直连）；拒绝空白、控制字符和单引号，避免拼进 shell 命令时被注入。
pub fn validate_github_proxy(raw: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Ok(String::new());
    }
    if value.len() > MAX_LEN {
        return Err(format!("GitHub 加速模板过长（≤{MAX_LEN} 字符）"));
    }
    if value
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\'')
    {
        return Err("GitHub 加速模板不能包含空白、控制字符或单引号".to_string());
    }
    if !value.starts_with("https://") && !value.starts_with("http://") {
        return Err("GitHub 加速模板需以 http(s):// 开头".to_string());
    }
    let rest = value.split("://").nth(1).unwrap_or("");
    if rest.is_empty() || rest.starts_with('/') {
        return Err("GitHub 加速模板缺少主机名".to_string());
    }
    let placeholders = value.matches("{URL}").count()
        + value.matches("{ENC}").count()
        + value.matches("{ENCODED_URL}").count()
        + value.matches("{PATH}").count();
    if placeholders == 0 {
        // 裸域名按“路径透传”型代理处理：gh.zap.dev → gh.zap.dev/{PATH}
        return Ok(format!("{}/{{PATH}}", value.trim_end_matches('/')));
    }
    if placeholders != 1 {
        return Err("GitHub 加速模板只能包含一个占位符：{URL} / {ENC} / {PATH}".to_string());
    }
    Ok(value.to_string())
}

/// URL 安全编码（避免为渲染模板引入额外依赖）。
fn percent_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// 按加速模板渲染 GitHub URL，供系统更新与 fnm 安装共用同一套语义。
/// `{URL}` 原始地址，`{ENC}` 编码地址，`{PATH}` 去掉 github.com / codeload.github.com 的路径；
/// 空模板直连，裸域名自动补 `{PATH}`。
pub fn render_github_url(template: &str, raw_url: &str) -> Result<String, String> {
    let normalized = validate_github_proxy(template)?;
    if normalized.is_empty() {
        return Ok(raw_url.to_string());
    }
    let encoded = percent_encode(raw_url);
    let path = raw_url
        .strip_prefix("https://github.com/")
        .or_else(|| raw_url.strip_prefix("http://github.com/"))
        .or_else(|| raw_url.strip_prefix("https://codeload.github.com/"))
        .or_else(|| raw_url.strip_prefix("http://codeload.github.com/"))
        .unwrap_or_else(|| raw_url.trim_start_matches('/'));
    Ok(normalized
        .replace("{ENCODED_URL}", &encoded)
        .replace("{ENC}", &encoded)
        .replace("{PATH}", path)
        .replace("{URL}", raw_url))
}

/// 旧 `{data}/mirror.yaml` 迁到 conf：读到合法值就写入并删文件，之后不再看它。
fn migrate_legacy() -> Option<String> {
    let path = server_env::path().with_file_name(LEGACY_FILE);
    let text = std::fs::read_to_string(path).ok()?;
    let value = parse_legacy(&text)?;
    // 写不进 conf 就不能删旧文件，否则用户下次重启连旧配置也没了。
    server_env::try_conf_set(CONF_KEY, &value, REMARK).ok()?;
    let _ = std::fs::remove_file(server_env::path().with_file_name(LEGACY_FILE));
    Some(value)
}

/// 从旧 yaml 里只取 `pkg_mirror` 一个键，不引入完整反序列化：
/// 文件坏了就当没配，让安装回落到默认镜像，而不是让安装失败。
fn parse_legacy(text: &str) -> Option<String> {
    let raw = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("pkg_mirror:"))?
        .trim()
        .trim_matches('\'')
        .trim_matches('"')
        .trim();
    validate(raw).ok()
}

/// 面板可读的完整信息（含两个内置源的预设，前端直接拿去渲染下拉）。
pub fn info() -> serde_json::Value {
    let base = pkg_mirror();
    let updated_at = server_env::conf_entries()
        .get(CONF_KEY)
        .map(|e| e.updated_at)
        .unwrap_or(0);
    serde_json::json!({
        "pkgMirror": base,
        "updatedAt": updated_at,
        "path": server_env::path().to_string_lossy(),
        "isLocal": is_local(&base),
        "presets": [
            { "label": "国内镜像（mirrors.zap.cn）", "value": MIRROR_CN },
            { "label": "Cloudflare 镜像（mirrors.zap.sh）", "value": MIRROR_CF },
        ],
        "githubProxy": github_proxy(),
        "githubProxyPresets": [
            { "label": "GitHub", "value": DEFAULT_GITHUB_PROXY },
            { "label": "gh-proxy.org", "value": "https://gh-proxy.org/{URL}" },
        ],
    })
}

/// 保存下载源（先校验再写 conf）。
pub fn save(raw: &str) -> Result<String, String> {
    let base = validate(raw)?;
    server_env::try_conf_set(CONF_KEY, &base, REMARK)
        .map_err(|e| format!("保存下载源失败：{e}"))?;
    // 旧文件留着容易让人以为它仍在生效，顺手清掉。
    let legacy = server_env::path().with_file_name(LEGACY_FILE);
    if legacy.exists() {
        let _ = std::fs::remove_file(legacy);
    }
    Ok(base)
}

/// 本地目录源（离线环境）判断：绝对路径或 `file://` 前缀。
pub fn is_local(base: &str) -> bool {
    base.starts_with('/') || base.starts_with("file://")
}

/// 校验并规范化下载源：只收 http(s) 地址与本地目录（`/…` / `file:///…`，目录须已存在）。
/// 拒绝空白与控制字符——这个值会进包脚本的环境变量，脏字符等于注入面。
pub fn validate(raw: &str) -> Result<String, String> {
    let base = raw.trim();
    if base.is_empty() {
        return Err("下载源不能为空".to_string());
    }
    if base.len() > MAX_LEN {
        return Err(format!("下载源过长（≤{MAX_LEN} 字符）"));
    }
    if base.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("下载源不能包含空白或控制字符".to_string());
    }

    let path_part = if let Some(rest) = base.strip_prefix("file://") {
        Some(rest.to_string())
    } else if base.starts_with('/') {
        Some(base.to_string())
    } else {
        None
    };
    if let Some(p) = path_part {
        if p.trim().is_empty() || p == "/" {
            return Err("本地目录源不能是根目录".to_string());
        }
        let d = PathBuf::from(&p);
        if !d.is_dir() {
            return Err(format!(
                "本地目录不存在或不是目录: {p}（离线源需预先放好包）"
            ));
        }
        // 规范写法统一成 file:// 前缀，脚本侧与远端 URL 一眼可分
        return Ok(format!("file://{}", p.trim_end_matches('/')));
    }

    if !base.starts_with("https://") && !base.starts_with("http://") {
        return Err(
            "下载源需为 http(s):// 地址，或本地目录（绝对路径 / file:// 开头）".to_string(),
        );
    }
    let rest = base.split("://").nth(1).unwrap_or("");
    if rest.is_empty() || rest.starts_with('/') {
        return Err("下载源缺少主机名".to_string());
    }
    Ok(base.trim_end_matches('/').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_mirrors_pass_validation() {
        assert_eq!(validate(MIRROR_CN).unwrap(), MIRROR_CN);
        assert_eq!(validate(MIRROR_CF).unwrap(), MIRROR_CF);
        // 末尾多余斜杠被吃掉：脚本一律拼 "/xxx"
        assert_eq!(validate("https://mirrors.zap.cn/pkg/").unwrap(), MIRROR_CN);
    }

    #[test]
    fn local_dir_requires_existing_directory() {
        let dir = std::env::temp_dir().join("zap-mirror-test");
        std::fs::create_dir_all(&dir).unwrap();
        let got = validate(dir.to_string_lossy().as_ref()).unwrap();
        assert!(got.starts_with("file://"));
        assert!(is_local(&got));
        // 缺目录当场报错，别等装包时才发现。
        assert!(validate("/no/such/dir/for/zap").is_err());
        assert!(validate("file:///no/such/dir").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_dirty_inputs() {
        assert!(validate("").is_err());
        assert!(validate("   ").is_err());
        assert!(validate("ftp://mirrors.zap.cn/pkg").is_err());
        assert!(validate("https://").is_err());
        assert!(validate("https://a b/pkg").is_err());
        assert!(validate("/").is_err());
        assert!(validate("https://x/pkg\nZAP_USER=root").is_err());
    }

    #[test]
    fn github_proxy_template_validation() {
        assert_eq!(validate_github_proxy("").unwrap(), "");
        assert_eq!(
            validate_github_proxy(" https://gh-proxy.org/{URL} ").unwrap(),
            "https://gh-proxy.org/{URL}"
        );
        assert_eq!(
            validate_github_proxy("https://proxy.example.com/?url={ENC}").unwrap(),
            "https://proxy.example.com/?url={ENC}"
        );
        assert_eq!(
            validate_github_proxy("https://gh.zap.dev").unwrap(),
            "https://gh.zap.dev/{PATH}"
        );
        assert_eq!(
            validate_github_proxy("https://gh.zap.dev/{PATH}").unwrap(),
            "https://gh.zap.dev/{PATH}"
        );
        assert!(validate_github_proxy("gh-proxy.org/{URL}").is_err());
        assert!(validate_github_proxy("https://a/{URL}/{ENC}").is_err());
        assert!(validate_github_proxy("https://a/{URL}'").is_err());
    }

    #[test]
    fn github_proxy_renders_release_url_for_updater() {
        let raw =
            "https://github.com/zapsh/zap/releases/download/v1.8.6/zap-v1.8.6-linux-amd64.tar.gz";
        assert_eq!(render_github_url("", raw).unwrap(), raw);
        assert_eq!(
            render_github_url("https://gh.zap.dev", raw).unwrap(),
            "https://gh.zap.dev/zapsh/zap/releases/download/v1.8.6/zap-v1.8.6-linux-amd64.tar.gz"
        );
        assert_eq!(
            render_github_url("https://gh-proxy.org/{URL}", raw).unwrap(),
            format!("https://gh-proxy.org/{raw}")
        );
        assert!(
            render_github_url("https://proxy/?url={ENC}", raw)
                .unwrap()
                .starts_with("https://proxy/?url=https%3A%2F%2Fgithub.com")
        );
    }

    #[test]
    fn legacy_config_value_is_parsed() {
        let text = "version: 1\nupdated_at: 0\npkg_mirror: https://mirrors.zap.cn/pkg\n";
        assert_eq!(parse_legacy(text).as_deref(), Some(MIRROR_CN));
        // 脏值不迁：按没配处理，让脚本回落默认镜像。
        assert_eq!(parse_legacy("pkg_mirror: ftp://bad\n"), None);
        assert_eq!(parse_legacy("version: 1\n"), None);
    }
}
