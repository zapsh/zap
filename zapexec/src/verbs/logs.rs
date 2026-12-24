// SPDX-License-Identifier: AGPL-3.0-only
//! 站点 nginx 日志：轮转 / 读取 / 归档列表 / 清空（root 执行）。
//!
//! 面板自管日志轮转，替代外部 logrotate：
//! - **轮转**：按天把 `access.log` / `error.log` 切成 `{kind}.log-YYYYMMDD` 并 gzip；
//!   删除超过保留天数的归档；最后 `nginx -s reopen`（USR1）让 nginx 重新打开日志
//!   —— 比 reload 更轻，不断开现有连接。
//! - **读取**：只回扫文件尾部（大日志避免整体读入），支持关键词 / 状态码过滤。
//! - **清空**：truncate 当前日志后同样 reopen。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use serde_json::{Value, json};
use zap_proto::Response;

use super::root_cmd;
use super::site;

/// 单次读取最多返回的行数（防止超大结果拖垮连接）
const MAX_LINES: usize = 2000;
/// 尾部回扫字节数：日志很大时只读最后一段
const TAIL_SCAN_BYTES: u64 = 8 * 1024 * 1024;
/// 归档解压上限（压缩后体积），超过则拒绝在线查看
const MAX_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;

// 工具

/// 日志目录校验：必须是绝对路径且不含 `..`
fn safe_log_root(raw: &str) -> Result<PathBuf, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("日志目录为空".to_string());
    }
    if !s.starts_with('/') {
        return Err("日志目录必须是绝对路径".to_string());
    }
    if s.contains("..") {
        return Err("日志目录不允许包含 ..".to_string());
    }
    Ok(PathBuf::from(s))
}

/// 归一化日志类型：error | access
fn kind_of(kind: &str) -> &'static str {
    let k = kind.trim();
    if k.eq_ignore_ascii_case("error") {
        "error"
    } else if k.eq_ignore_ascii_case("waf") {
        // WAF 审计日志并非独立文件：ModSecurity-nginx 把命中事件统一写进 nginx 的 error_log，
        // 这里的 waf 只是 error_log 中 "ModSecurity" 行的过滤视图（见 current_log / read）。
        "waf"
    } else {
        "access"
    }
}

fn current_log(dir: &Path, kind: &str) -> PathBuf {
    // waf 复用 error.log：ModSecurity-nginx 的审计日志是全局单例，命中事件统一落在
    // nginx 的 error_log 里，面板用 "waf" kind 过滤出其中的 ModSecurity 行来呈现。
    let file = if kind == "waf" { "error" } else { kind };
    dir.join(format!("{file}.log"))
}

fn gz_of(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_os_string();
    s.push(".gz");
    PathBuf::from(s)
}

/// 归档名校验：只允许日志目录内的普通文件名（禁止路径穿越）
fn archive_path(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let n = name.trim();
    if n.is_empty() || n.contains('/') || n.contains("..") || n.starts_with('.') {
        return Err("归档文件名不合法".to_string());
    }
    let p = dir.join(n);
    if !p.is_file() {
        return Err("归档文件不存在".to_string());
    }
    Ok(p)
}

/// 从 `access.log-20260915.gz` / `error.log-20260915` 取日期串（YYYYMMDD）
fn archive_date(name: &str) -> Option<String> {
    let base = name.strip_suffix(".gz").unwrap_or(name);
    let (_, tail) = base.split_once("-")?;
    let d = tail.split('-').next().unwrap_or("");
    if d.len() == 8 && d.chars().all(|c| c.is_ascii_digit()) {
        Some(d.to_string())
    } else {
        None
    }
}

/// 取 access.log 行的状态码。
/// - 传统 combined / main：请求行结束引号后的第一个字段；
/// - JSON：`"status":200`（数字或字符串）。
fn status_of(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.starts_with('{') {
        return serde_json::from_str::<Value>(trimmed)
            .ok()
            .and_then(|v| v.get("status").cloned())
            .map(|v| match v {
                Value::Number(n) => n.to_string(),
                Value::String(s) => s,
                _ => String::new(),
            })
            .unwrap_or_default();
    }
    let Some(start) = trimmed.find('"') else {
        return String::new();
    };
    let rest = &trimmed[start + 1..];
    let Some(end) = rest.find('"') else {
        return String::new();
    };
    rest[end + 1..]
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string()
}

/// 通知 nginx 重新打开日志文件（USR1）：不断连接，比 reload 更轻。
fn reopen_nginx() -> bool {
    let Some(conf) = site::find_nginx_conf_file() else {
        return false;
    };
    if !site::nginx_running() {
        return false;
    }
    let bin = site::nginx_bin(&conf);
    let quoted = bin.to_string_lossy().replace('\'', "'\\''");
    let ok = root_cmd(super::platform::SHELL)
        .args(["-c"])
        .arg(format!("'{quoted}' -s reopen 2>&1"))
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if ok {
        return true;
    }
    // 兜底：直接给 master 进程发 USR1
    match std::fs::read_to_string("/var/run/nginx.pid") {
        Ok(pid_text) => {
            let pid = pid_text.trim().to_string();
            if pid.is_empty() {
                return false;
            }
            root_cmd("kill")
                .args(["-USR1", &pid])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        }
        Err(_) => false,
    }
}

/// 删除超过保留天数的归档，返回删除数量
fn prune_archives(dir: &Path, keep_days: u32) -> usize {
    let cutoff = (Local::now() - chrono::Duration::days(keep_days as i64))
        .format("%Y%m%d")
        .to_string();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for e in rd.flatten() {
        let path = e.path();
        if !path.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let Some(date) = archive_date(&name) else {
            continue;
        };
        if date < cutoff && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// 读取文件尾部文本（大文件只回扫最后 `TAIL_SCAN_BYTES`）
fn tail_text(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("打开日志失败: {e}"))?;
    let size = f
        .metadata()
        .map_err(|e| format!("读取日志信息失败: {e}"))?
        .len();
    let start = size.saturating_sub(TAIL_SCAN_BYTES);
    f.seek(SeekFrom::Start(start))
        .map_err(|e| format!("定位日志失败: {e}"))?;
    let mut buf = Vec::new();
    f.take(TAIL_SCAN_BYTES)
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取日志失败: {e}"))?;
    let text = String::from_utf8_lossy(&buf).to_string();
    // 非从头开始时首行可能被截断，丢弃
    if start > 0 {
        return Ok(text
            .split_once('\n')
            .map(|(_, rest)| rest)
            .unwrap_or("")
            .to_string());
    }
    Ok(text)
}

/// 读取归档（.gz 走 `gzip -dc`）
fn archived_text(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("读取归档失败: {e}"))?;
    if meta.len() > MAX_ARCHIVE_BYTES {
        return Err("归档过大，请到服务器本地查看".to_string());
    }
    if path.extension().and_then(|e| e.to_str()) == Some("gz") {
        let o = root_cmd("gzip")
            .args(["-dc"])
            .arg(path)
            .output()
            .map_err(|e| format!("解压归档失败: {e}"))?;
        if !o.status.success() {
            return Err("解压归档失败".to_string());
        }
        Ok(String::from_utf8_lossy(&o.stdout).to_string())
    } else {
        std::fs::read_to_string(path).map_err(|e| format!("读取归档失败: {e}"))
    }
}

/// 取尾部 `want` 行（按关键词 / 状态码过滤），保持原始时间顺序
fn pick_lines(text: &str, want: usize, keyword: &str, status: &str) -> Vec<String> {
    let kw = keyword.trim();
    let st = status.trim();
    let mut out: Vec<String> = text
        .lines()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .filter(|l| kw.is_empty() || l.contains(kw))
        .filter(|l| st.is_empty() || status_of(l) == st)
        .take(want)
        .map(|l| l.to_string())
        .collect();
    out.reverse();
    out
}

// verbs

/// site.log_rotate：按天切割 + gzip + 清理超期归档 + nginx reopen
pub async fn rotate(log_roots: Vec<String>, keep_days: u32) -> Response {
    tokio::task::spawn_blocking(move || -> Result<Response, String> {
        let stamp = Local::now().format("%Y%m%d").to_string();
        let keep = if keep_days == 0 { 30 } else { keep_days };
        let mut rotated: Vec<serde_json::Value> = Vec::new();
        let mut removed = 0usize;
        let mut errors: Vec<String> = Vec::new();

        for raw in &log_roots {
            let dir = match safe_log_root(raw) {
                Ok(d) => d,
                Err(e) => {
                    errors.push(format!("{raw}: {e}"));
                    continue;
                }
            };
            if !dir.is_dir() {
                continue;
            }
            // waf 复用 error.log，不单独切割（error 已处理）
            for kind in ["access", "error"] {
                let cur = current_log(&dir, kind);
                let Ok(meta) = std::fs::metadata(&cur) else {
                    continue;
                };
                if meta.len() == 0 {
                    continue; // 空日志不产生归档
                }
                let mut dest = dir.join(format!("{kind}.log-{stamp}"));
                let mut n = 1;
                while dest.exists() || gz_of(&dest).exists() {
                    dest = dir.join(format!("{kind}.log-{stamp}-{n}"));
                    n += 1;
                }
                if let Err(e) = std::fs::rename(&cur, &dest) {
                    errors.push(format!("{raw} {kind}.log 切割失败: {e}"));
                    continue;
                }
                // gzip 失败不回滚（文件已切割，nginx reopen 后会重建当前日志）
                let archived = match root_cmd("gzip").arg("-f").arg(&dest).output() {
                    Ok(o) if o.status.success() => gz_of(&dest),
                    _ => dest,
                };
                rotated.push(json!({
                    "log_root": raw,
                    "kind": kind,
                    "archive": archived.display().to_string(),
                    "name": archived.file_name().and_then(|n| n.to_str()).unwrap_or_default(),
                    "bytes": meta.len(),
                }));
            }
            removed += prune_archives(&dir, keep);
        }

        // 全局 WAF 审计日志（/var/log/modsec_audit.log）：ModSecurity 模块持有 fd、不随
        // nginx USR1 重开，故用 copytruncate（拷贝→压缩→截断原文件），随主日志一并轮转。
        if let Some(log) = super::waf::audit_log_path()
            && let Some(a) = rotate_one_audit_log(&log, keep)
        {
            rotated.push(a);
        }

        let reopened = if rotated.is_empty() {
            false
        } else {
            reopen_nginx()
        };
        Ok(Response::ok(
            "ok",
            Some(json!({
                "rotated": rotated,
                "removed": removed,
                "reopened": reopened,
                "errors": errors,
            })),
        ))
    })
    .await
    .unwrap_or_else(|e| Ok(Response::err(-1, format!("任务执行失败: {e}"))))
    .unwrap_or_else(|e| Response::err(-1, e))
}

/// 轮转全局 WAF 审计日志（copytruncate：拷贝→压缩→截断原文件）。
///
/// 与站点 access/error 不同，审计日志由 ModSecurity 模块持有 fd、不会随 nginx `reopen`（USR1）
/// 重新打开——若用 rename 方式，ModSecurity 仍往旧 inode 追加，等于没切。copytruncate 保留
/// 原 inode、只把内容清空，ModSecurity 继续往同一文件写，不丢写也无需重启。
///
/// 返回归档信息；未安装 WAF / 未配置审计日志 / 日志为空时返回 `None`（空日志仍会清理过期归档）。
fn rotate_one_audit_log(log: &Path, keep: u32) -> Option<serde_json::Value> {
    if !log.is_file() {
        return None;
    }
    let dir = log.parent()?;
    let base = log.file_name()?.to_string_lossy().to_string();
    let meta = std::fs::metadata(log).ok()?;
    let bytes = meta.len();
    if bytes == 0 {
        // 空日志不产归档，但顺手清掉过期归档
        prune_named_archives(dir, &base, keep);
        return None;
    }
    let stamp = Local::now().format("%Y%m%d").to_string();
    let mut dest = dir.join(format!("{base}-{stamp}"));
    let mut n = 1;
    while dest.exists() || gz_of(&dest).exists() {
        dest = dir.join(format!("{base}-{stamp}-{n}"));
        n += 1;
    }
    // 拷贝当前内容到归档，再压缩
    let copied = match root_cmd("cp").arg("-f").arg(log).arg(&dest).output() {
        Ok(o) if o.status.success() => dest,
        _ => {
            tracing::warn!("拷贝 WAF 审计日志失败: {}", log.display());
            return None;
        }
    };
    let archived = match root_cmd("gzip").arg("-f").arg(&copied).output() {
        Ok(o) if o.status.success() => gz_of(&copied),
        _ => copied,
    };
    // 截断原审计日志：保留 inode，ModSecurity 继续往同一文件追加
    if std::fs::OpenOptions::new()
        .write(true)
        .open(log)
        .and_then(|f| f.set_len(0))
        .is_err()
    {
        tracing::warn!("截断 WAF 审计日志失败（归档已生成）: {}", log.display());
    }
    prune_named_archives(dir, &base, keep);
    Some(json!({
        "log_root": log.display().to_string(),
        "kind": "waf-audit",
        "archive": archived.display().to_string(),
        "name": archived.file_name().and_then(|n| n.to_str()).unwrap_or_default(),
        "bytes": bytes,
    }))
}

/// 只清理指定基础名的归档（如 `modsec_audit.log-*`），避免误删同目录其它日志文件。
fn prune_named_archives(dir: &Path, base: &str, keep_days: u32) -> usize {
    let cutoff = (Local::now() - chrono::Duration::days(keep_days as i64))
        .format("%Y%m%d")
        .to_string();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let prefix = format!("{base}-");
    let mut removed = 0;
    for e in rd.flatten() {
        let path = e.path();
        if !path.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with(&prefix) {
            continue;
        }
        let Some(date) = archive_date(&name) else {
            continue;
        };
        if date < cutoff && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// site.log_list：列出当前日志与归档
pub async fn list(log_root: String) -> Response {
    tokio::task::spawn_blocking(move || -> Result<Response, String> {
        let dir = safe_log_root(&log_root)?;
        let mut current: Vec<serde_json::Value> = Vec::new();
        for kind in ["access", "error", "waf"] {
            let p = current_log(&dir, kind);
            if std::fs::metadata(&p).is_ok() {
                let mut j = file_json(&p, kind, "current", "");
                // waf 视图实际读 error.log，UI 上仍呈现为 waf.log，避免用户困惑
                if kind == "waf" {
                    j["name"] = json!("waf.log");
                }
                current.push(j);
            }
        }
        let mut archives: Vec<serde_json::Value> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            let mut items: Vec<(String, serde_json::Value)> = Vec::new();
            for e in rd.flatten() {
                let path = e.path();
                if !path.is_file() {
                    continue;
                }
                let name = e.file_name().to_string_lossy().to_string();
                let Some(date) = archive_date(&name) else {
                    continue;
                };
                let is_error = name.starts_with("error.log-");
                let is_waf = name.starts_with("waf.log-");
                let is_access = name.starts_with("access.log-");
                if is_error || is_waf || is_access {
                    if is_error {
                        items.push((name.clone(), file_json(&path, "error", "archive", &date)));
                        // error.log 归档同时作为 WAF 审计视图的历史来源
                        items.push((
                            format!("{name}#waf"),
                            file_json(&path, "waf", "archive", &date),
                        ));
                    } else if is_waf {
                        items.push((name.clone(), file_json(&path, "waf", "archive", &date)));
                    } else {
                        items.push((name.clone(), file_json(&path, "access", "archive", &date)));
                    }
                }
            }
            items.sort_by(|a, b| b.0.cmp(&a.0)); // 名称倒序 = 日期倒序
            archives = items.into_iter().map(|(_, v)| v).collect();
        }
        Ok(Response::ok(
            "ok",
            Some(json!({ "current": current, "archives": archives })),
        ))
    })
    .await
    .unwrap_or_else(|e| Ok(Response::err(-1, format!("任务执行失败: {e}"))))
    .unwrap_or_else(|e| Response::err(-1, e))
}

fn file_json(p: &Path, kind: &str, scope: &str, date: &str) -> serde_json::Value {
    let meta = std::fs::metadata(p).ok();
    json!({
        "name": p.file_name().and_then(|n| n.to_str()).unwrap_or_default(),
        "kind": kind,
        "scope": scope,
        "date": date,
        "size": meta.as_ref().map(|m| m.len()).unwrap_or(0),
        "mtime": meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0),
    })
}

/// site.log_read：读取当前日志或归档的尾部行
pub async fn read(
    log_root: String,
    kind: String,
    archive: String,
    lines: usize,
    keyword: String,
    status: String,
) -> Response {
    tokio::task::spawn_blocking(move || -> Result<Response, String> {
        let dir = safe_log_root(&log_root)?;
        let kind = kind_of(&kind);
        let want = lines.clamp(1, MAX_LINES);
        let (text, path) = if archive.trim().is_empty() {
            let p = current_log(&dir, kind);
            if !p.exists() {
                return Ok(Response::ok(
                    "日志尚未生成",
                    Some(json!({ "path": p.display().to_string(), "lines": [], "count": 0 })),
                ));
            }
            (tail_text(&p)?, p)
        } else {
            let p = archive_path(&dir, &archive)?;
            (archived_text(&p)?, p)
        };
        let picked = pick_lines(&text, want, &keyword, &status);
        // waf 视图：只保留 error_log 里 ModSecurity 的命中行（用户关键词仍作为二次过滤）
        let picked = if kind == "waf" {
            picked
                .into_iter()
                .filter(|l| l.contains("ModSecurity"))
                .collect()
        } else {
            picked
        };
        Ok(Response::ok(
            "ok",
            Some(json!({
                "path": path.display().to_string(),
                "lines": picked,
                "count": picked.len(),
                "size": std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
            })),
        ))
    })
    .await
    .unwrap_or_else(|e| Ok(Response::err(-1, format!("任务执行失败: {e}"))))
    .unwrap_or_else(|e| Response::err(-1, e))
}

/// site.log_clear：清空当前日志（truncate）并 reopen
pub async fn clear(log_root: String, kind: String) -> Response {
    tokio::task::spawn_blocking(move || -> Result<Response, String> {
        let dir = safe_log_root(&log_root)?;
        // waf 复用 error.log，清空「全部」时跳过 waf（避免与 error 重复 truncate 同一文件）；
        // 单独指定 kind=waf 时仍清空 error.log（即 WAF 日志所在文件）。
        let kinds: Vec<&str> = if kind.trim().is_empty() {
            vec!["access", "error"]
        } else {
            vec![kind_of(&kind)]
        };
        let mut cleared: Vec<String> = Vec::new();
        for k in kinds {
            let p = current_log(&dir, k);
            if !p.is_file() {
                continue;
            }
            std::fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&p)
                .map_err(|e| format!("清空 {k}.log 失败: {e}"))?;
            cleared.push(format!("{k}.log"));
        }
        let reopened = if cleared.is_empty() {
            false
        } else {
            reopen_nginx()
        };
        Ok(Response::ok(
            "ok",
            Some(json!({ "cleared": cleared, "reopened": reopened })),
        ))
    })
    .await
    .unwrap_or_else(|e| Ok(Response::err(-1, format!("任务执行失败: {e}"))))
    .unwrap_or_else(|e| Response::err(-1, e))
}

// ── 站点流量统计（解析 access.log 增量）─────────────────────────────
//
// 面板进程 zapadm 对用户家目录下的日志目录（www:www 770）没有读权限，
// 流量统计因此统一由 root 侧的 zapexec 读取并聚合后返回（与磁盘占用同思路）。

/// access.log 单行解析结果。
struct LineStat {
    /// 响应字节数（$body_bytes_sent）
    bytes: u64,
    /// 请求日期 YYYYMMDD（解析失败为空串）
    day: String,
    /// 请求路径（去掉 query string）
    path: String,
}

/// 一次日志解析的聚合结果
#[derive(Default)]
struct TrafficAgg {
    /// 总响应字节数
    bytes: u64,
    /// day -> (bytes, requests)
    days: HashMap<String, (u64, u64)>,
    /// (day, path) -> (hits, bytes)
    paths: HashMap<(String, String), (u64, u64)>,
}

/// nginx 时间字段 `15/Sep/2026:10:00:00` → `20260915`；解析失败返回空串。
fn day_of_nginx_time(t: &str) -> String {
    let date = t.split(':').next().unwrap_or(t);
    let mut it = date.split('/');
    let dd = it.next().unwrap_or("");
    let mon = it.next().unwrap_or("");
    let yyyy = it.next().unwrap_or("");
    let mm = match mon {
        "Jan" => "01",
        "Feb" => "02",
        "Mar" => "03",
        "Apr" => "04",
        "May" => "05",
        "Jun" => "06",
        "Jul" => "07",
        "Aug" => "08",
        "Sep" => "09",
        "Oct" => "10",
        "Nov" => "11",
        "Dec" => "12",
        _ => "",
    };
    if mm.is_empty() || dd.len() != 2 || yyyy.len() != 4 {
        return String::new();
    }
    format!("{yyyy}{mm}{dd}")
}

/// ISO8601 / RFC3339 时间 → `YYYYMMDD`；解析失败返回空串。
fn day_of_iso8601(t: &str) -> String {
    DateTime::parse_from_rfc3339(t)
        .or_else(|_| DateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%.f%:z"))
        .map(|dt| dt.format("%Y%m%d").to_string())
        .unwrap_or_default()
}

/// 解析一行 access.log，支持两种格式：
/// - 传统 combined / main：`ip - - [time] "GET /path?x=1 HTTP/1.1" 200 1234 "ref" "ua"`
/// - JSON：`{"time":"2026-10-15T10:00:00+08:00","uri":"/path?x=1","status":200,"body_bytes_sent":1234,...}`
///
/// 解析失败按 0 / 空值处理。
fn parse_line(line: &str) -> LineStat {
    let trimmed = line.trim();
    if trimmed.starts_with('{') {
        parse_json_line(trimmed)
    } else {
        parse_main_line(trimmed)
    }
}

fn parse_json_line(line: &str) -> LineStat {
    let mut stat = LineStat {
        bytes: 0,
        day: String::new(),
        path: String::new(),
    };
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return stat;
    };
    let map = match v {
        Value::Object(m) => m,
        _ => return stat,
    };
    // 时间字段可能是 ISO8601（time / time_iso8601）或 nginx local 格式（time_local）
    if let Some(t) = map
        .get("time")
        .or_else(|| map.get("time_iso8601"))
        .and_then(|v| v.as_str())
    {
        stat.day = day_of_iso8601(t);
    } else if let Some(t) = map.get("time_local").and_then(|v| v.as_str()) {
        let t = t
            .strip_prefix('[')
            .unwrap_or(t)
            .strip_suffix(']')
            .unwrap_or(t);
        stat.day = day_of_nginx_time(t);
    }
    // 路径字段可能是 uri（单独拆出）或 request（"METHOD /path HTTP/1.1"）
    if let Some(uri) = map.get("uri").and_then(|v| v.as_str()) {
        stat.path = match uri.find('?') {
            Some(i) => uri[..i].to_string(),
            None => uri.to_string(),
        };
    } else if let Some(req) = map.get("request").and_then(|v| v.as_str())
        && let Some(p) = req.split_whitespace().nth(1)
    {
        stat.path = match p.find('?') {
            Some(i) => p[..i].to_string(),
            None => p.to_string(),
        };
    }
    if let Some(b) = map.get("body_bytes_sent").and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
    }) {
        stat.bytes = b;
    }
    stat
}

fn parse_main_line(line: &str) -> LineStat {
    let mut stat = LineStat {
        bytes: 0,
        day: String::new(),
        path: String::new(),
    };
    // 时间：[15/Sep/2026:10:00:00 +0800]
    if let (Some(s), Some(e)) = (line.find('['), line.find(']'))
        && s < e
    {
        stat.day = day_of_nginx_time(&line[s + 1..e]);
    }
    let Some(start) = line.find('"') else {
        return stat;
    };
    let rest = &line[start + 1..];
    let Some(end) = rest.find('"') else {
        return stat;
    };
    // 请求行：METHOD path PROTO
    let req = &rest[..end];
    let mut ri = req.split_whitespace();
    let _method = ri.next();
    if let Some(p) = ri.next() {
        stat.path = match p.find('?') {
            Some(i) => p[..i].to_string(),
            None => p.to_string(),
        };
    }
    // 请求行之后：status bytes "referer" ...
    let mut it = rest[end + 1..].split_whitespace();
    let _status = it.next();
    if let Some(v) = it.next() {
        stat.bytes = v.parse::<u64>().unwrap_or(0);
    }
    stat
}

/// 从 `offset` 增量读取完整行并聚合，返回（聚合结果，实际消费到的字节偏移）。
///
/// 只消费以换行结尾的完整行：nginx 正在写的最后一行可能尚未写完，
/// 留给下一轮再统计，避免把半行算进去后又重读造成重复计数。
fn aggregate_file(path: &Path, offset: u64) -> std::io::Result<(TrafficAgg, u64)> {
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut agg = TrafficAgg::default();
    let mut reader = BufReader::new(f);
    let mut consumed: u64 = 0;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        if !line.ends_with('\n') {
            // 最后一行尚未写完（无换行），不计入、不推进偏移
            break;
        }
        consumed += n as u64;
        let stat = parse_line(line.trim_end());
        agg.bytes = agg.bytes.saturating_add(stat.bytes);
        if stat.day.is_empty() {
            // 时间解析失败的行只累计总字节，不进入按天/Top URL 统计
            continue;
        }
        let e = agg.days.entry(stat.day.clone()).or_insert((0, 0));
        e.0 = e.0.saturating_add(stat.bytes);
        e.1 += 1;
        if !stat.path.is_empty() {
            let e = agg
                .paths
                .entry((stat.day.clone(), stat.path.clone()))
                .or_insert((0, 0));
            e.0 += 1;
            e.1 = e.1.saturating_add(stat.bytes);
        }
    }
    Ok((agg, offset + consumed))
}

/// site.log_traffic_scan：增量解析站点 access.log 并返回聚合结果（root 执行）。
///
/// 返回数据：`{exists, inode, size, next_offset, bytes, days: [[day, bytes, reqs]],
/// paths: [[day, path, hits, bytes]]}`；日志不存在时 `exists=false`。
pub async fn traffic_scan(log_root: String, offset: u64, inode: String) -> Response {
    tokio::task::spawn_blocking(move || -> Result<Response, String> {
        let dir = safe_log_root(&log_root)?;
        let path = current_log(&dir, "access");
        let Ok(meta) = std::fs::metadata(&path) else {
            return Ok(Response::ok(
                "access.log not found",
                Some(json!({ "exists": false })),
            ));
        };
        let cur_inode = meta.ino().to_string();
        let size = meta.len();
        // 日志轮转 / 重建：inode 变化或文件变小 → 从头重新统计
        let start = if cur_inode != inode || size < offset {
            0
        } else {
            offset
        };
        let (agg, next_offset) = if size <= start {
            (TrafficAgg::default(), start)
        } else {
            aggregate_file(&path, start).map_err(|e| format!("解析 access.log 失败: {e}"))?
        };
        let mut days: Vec<(String, u64, u64)> = agg
            .days
            .into_iter()
            .map(|(d, (bytes, reqs))| (d, bytes, reqs))
            .collect();
        days.sort();
        let mut paths: Vec<(String, String, u64, u64)> = agg
            .paths
            .into_iter()
            .map(|((d, p), (hits, bytes))| (d, p, hits, bytes))
            .collect();
        paths.sort();
        Ok(Response::ok(
            "ok",
            Some(json!({
                "exists": true,
                "inode": cur_inode,
                "size": size,
                "next_offset": next_offset,
                "bytes": agg.bytes,
                "days": days,
                "paths": paths,
            })),
        ))
    })
    .await
    .unwrap_or_else(|e| Ok(Response::err(-1, format!("任务执行失败: {e}"))))
    .unwrap_or_else(|e| Response::err(-1, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_date_is_parsed() {
        assert_eq!(archive_date("access.log-20260915.gz").unwrap(), "20260915");
        assert_eq!(archive_date("error.log-20260915").unwrap(), "20260915");
        assert_eq!(
            archive_date("access.log-20260915-1.gz").unwrap(),
            "20260915"
        );
        assert!(archive_date("access.log").is_none());
    }

    #[test]
    fn status_token_is_extracted() {
        let line = r#"1.2.3.4 - - [15/Sep/2026:10:00:00 +0800] "GET /a HTTP/1.1" 404 12 "-" "UA""#;
        assert_eq!(status_of(line), "404");
        // json_combined 默认值：status 是字符串，且使用 request 而不是 uri
        let json = r#"{"time_local":"[15/Sep/2026:10:00:00 +0800]","request":"GET /a HTTP/1.1","status":"404","body_bytes_sent":"12","http_user_agent":"UA"}"#;
        assert_eq!(status_of(json), "404");
    }

    #[test]
    fn tail_pick_keeps_order_and_filters() {
        let text = "l1\nl2 404\nl3\nl4 404\n";
        let all = pick_lines(text, 10, "", "");
        assert_eq!(all, vec!["l1", "l2 404", "l3", "l4 404"]);
        let last2 = pick_lines(text, 2, "", "");
        assert_eq!(last2, vec!["l3", "l4 404"]);
        let kw = pick_lines(text, 10, "404", "");
        assert_eq!(kw, vec!["l2 404", "l4 404"]);
    }

    /// 审计日志 copytruncate：原文件被截断为 0，归档生成且含原始内容；过期归档被清、无关文件不动。
    #[test]
    fn audit_log_is_copytruncated_and_pruned() {
        let dir = std::env::temp_dir().join("zap-audit-rotate-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("modsec_audit.log");
        std::fs::write(&log, b"line1\nline2\n").unwrap();
        // 一个超期归档 + 一个在保内归档 + 一个同名但非审计日志的文件（不应被删）
        let old = dir.join("modsec_audit.log-20200101.gz");
        std::fs::write(&old, b"old").unwrap();
        let fresh = dir.join("modsec_audit.log-20990101.gz");
        std::fs::write(&fresh, b"fresh").unwrap();
        let unrelated = dir.join("other.log-20200101.gz");
        std::fs::write(&unrelated, b"x").unwrap();

        let a = rotate_one_audit_log(&log, 30).expect("应返回归档信息");
        assert_eq!(a["kind"], "waf-audit");
        assert_eq!(a["bytes"].as_u64().unwrap(), 12);

        // 原文件被截断
        let after = std::fs::read(&log).unwrap();
        assert!(after.is_empty(), "原审计日志应被截断为 0 字节");

        // 归档存在且可解压还原内容
        let archived = dir.join(a["name"].as_str().unwrap());
        assert!(archived.exists(), "应生成 gzip 归档");
        let out = std::process::Command::new("gzip")
            .args(["-dc"])
            .arg(&archived)
            .output()
            .unwrap();
        assert_eq!(out.stdout, b"line1\nline2\n");

        // 超期归档被删、在保内保留、无关文件不动
        assert!(!old.exists(), "超期归档应被清理");
        assert!(fresh.exists(), "在保内归档应保留");
        assert!(unrelated.exists(), "无关日志不应被误删");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audit_log_empty_is_skipped_but_pruned() {
        let dir = std::env::temp_dir().join("zap-audit-rotate-empty-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("modsec_audit.log");
        std::fs::write(&log, b"").unwrap();
        let old = dir.join("modsec_audit.log-20200101.gz");
        std::fs::write(&old, b"old").unwrap();

        assert!(
            rotate_one_audit_log(&log, 30).is_none(),
            "空日志应返回 None"
        );
        assert!(!old.exists(), "空日志仍应清理过期归档");
        // 原文件保持为空（不应被创建归档）
        assert!(std::fs::read_dir(&dir).unwrap().count() == 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_line_fields() {
        let line = r#"1.2.3.4 - - [15/Sep/2026:10:00:00 +0800] "GET /a/b?x=1 HTTP/1.1" 200 1234 "http://ref" "Mozilla/5.0 (X11)""#;
        let s = parse_line(line);
        assert_eq!(s.bytes, 1234);
        assert_eq!(s.day, "20260915");
        assert_eq!(s.path, "/a/b");

        let s3 = parse_line("garbage");
        assert_eq!(s3.bytes, 0);
        assert!(s3.day.is_empty());
    }

    #[test]
    fn parses_json_line_fields() {
        let line = r#"{"time_local":"[15/Sep/2026:10:00:00 +0800]","remote_addr":"1.2.3.4","request":"GET /a/b?x=1 HTTP/1.1","status":"200","body_bytes_sent":"1234"}"#;
        let s = parse_line(line);
        assert_eq!(s.bytes, 1234);
        assert_eq!(s.day, "20260915");
        assert_eq!(s.path, "/a/b");

        let line2 = r#"{"time_iso8601":"2026-01-01T00:00:00Z","uri":"/p","status":404,"body_bytes_sent":"56"}"#;
        let s2 = parse_line(line2);
        assert_eq!(s2.bytes, 56);
        assert_eq!(s2.day, "20260101");
        assert_eq!(s2.path, "/p");
    }

    #[test]
    fn nginx_time_to_day() {
        assert_eq!(day_of_nginx_time("15/Sep/2026:10:00:00"), "20260915");
        assert_eq!(day_of_nginx_time("9/Feb/2025:1:2:3"), "");
        assert_eq!(day_of_nginx_time("bad"), "");
    }

    #[test]
    fn aggregate_file_is_incremental_and_skips_partial_line() {
        let dir = std::env::temp_dir().join("zap-traffic-scan-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("access.log");
        let l1 = r#"{"time_local":"[15/Sep/2026:10:00:00 +0800]","request":"GET /a?x=1 HTTP/1.1","status":"200","body_bytes_sent":"100"}"#;
        let l2 = r#"{"time_local":"[15/Sep/2026:10:00:01 +0800]","request":"GET /b HTTP/1.1","status":"200","body_bytes_sent":"50"}"#;
        let l3 = r#"{"time_local":"[15/Sep/2026:10:00:02 +0800]","request":"GET /c HTTP/1.1","status":"200","body_bytes_sent":"7"}"#;
        let content = format!("{l1}\n{l2}\n{l3}"); // l3 未写完（无换行）
        std::fs::write(&path, &content).unwrap();

        let (agg, off) = aggregate_file(&path, 0).unwrap();
        assert_eq!(agg.bytes, 150);
        assert_eq!(agg.days.get("20260915"), Some(&(150, 2)));
        assert_eq!(agg.paths.get(&("20260915".into(), "/a".into())), Some(&(1, 100)));
        let expect_off = (l1.len() + 1 + l2.len() + 1) as u64;
        assert_eq!(off, expect_off, "未换行的半行不应推进偏移");

        // 补全换行后从上次偏移继续，只统计新行
        std::fs::write(&path, format!("{content}\n")).unwrap();
        let (agg2, off2) = aggregate_file(&path, off).unwrap();
        assert_eq!(agg2.bytes, 7);
        assert_eq!(agg2.days.get("20260915"), Some(&(7, 1)));
        assert_eq!(off2, format!("{content}\n").len() as u64);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
