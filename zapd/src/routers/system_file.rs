// SPDX-License-Identifier: AGPL-3.0-only
use axum::{
    Json,
    body::Body,
    extract::{Extension, Multipart, Query},
    http::header,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

use crate::db;
use crate::zap::{
    ZapError, ZapJsonResult, audit,
    jwt::{Claims, is_admin, is_reseller},
    task,
};
use zap_proto::Request;

// request types

#[derive(Deserialize)]
pub struct PathQuery {
    path: Option<String>,
    /// 站点归属用户：管理员 / 经销商「替客户挑目录」时用（见 `scoped_owner`）。
    /// 只有 `/system/files/list` 认这个参数，`file_info` / `file_dir_size` 忽略它。
    #[serde(default)]
    user_id: Option<i64>,
}

#[derive(Deserialize)]
pub struct FileOpPayload {
    path: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    new_path: String,
    /// 仅 `/system/files/rename` 认这个参数（见 `scoped_owner`）；`file_write` 忽略它。
    #[serde(default)]
    user_id: Option<i64>,
}

#[derive(Deserialize)]
pub struct MkdirPayload {
    path: String,
    #[serde(default)]
    user_id: Option<i64>,
}

#[derive(Deserialize)]
pub struct DeletePayload {
    path: String,
}

#[derive(Deserialize)]
pub struct ChmodPayload {
    path: String,
    /// 目标权限：八进制数值（如 0755 传 493），仅低 12 位有效
    mode: u32,
    /// 递归应用到目录下所有子项
    #[serde(default)]
    recursive: bool,
}

#[derive(Deserialize)]
pub struct ChownPayload {
    path: String,
    /// 新属主（Linux 用户名）；不传表示保持不变
    #[serde(default)]
    owner: Option<String>,
    /// 新属组（Linux 组名）；不传表示保持不变
    #[serde(default)]
    group: Option<String>,
    /// 递归应用到目录下所有子项
    #[serde(default)]
    recursive: bool,
}

#[derive(Deserialize)]
pub struct CopyPayload {
    path: String,
    new_path: String,
}

#[derive(Deserialize)]
pub struct ArchivePayload {
    paths: Vec<String>,
    name: String,
    base_dir: String,
    /// 目标目录：传了就把压缩包写到该目录，不传则返回内容供下载
    #[serde(default)]
    dest_dir: Option<String>,
}

#[derive(Deserialize)]
pub struct ExtractPayload {
    /// 压缩包路径（zip / tar / tar.gz / tgz）
    path: String,
    /// 解压目标目录
    dest_dir: String,
    /// 是否覆盖已存在文件
    #[serde(default)]
    overwrite: bool,
}

/// 新建离线下载任务：URL 由服务端后台抓取，退出登录后继续执行。
#[derive(Deserialize)]
pub struct DownloadStartPayload {
    url: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    dest_dir: Option<String>,
}

#[derive(Deserialize)]
pub struct DownloadResultQuery {
    task_id: String,
}

// path helpers
// 授权（基于 JWT 角色）仍在 zapd 完成；实际文件操作转发给 zapexec（root）。

/// Resolve and sanitize a path, preventing directory traversal.
pub(crate) fn resolve_path(requested: &str) -> Result<PathBuf, ZapError> {
    let clean = requested
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != "..")
        .collect::<Vec<_>>()
        .join("/");

    let resolved = PathBuf::from("/").join(&clean);

    // Canonicalize if the path exists, otherwise just normalize
    match resolved.canonicalize() {
        Ok(canonical) => Ok(canonical),
        Err(_) => {
            let mut normalized = PathBuf::from("/");
            for seg in clean.split('/').filter(|s| !s.is_empty()) {
                normalized.push(seg);
            }
            if normalized.starts_with("/") {
                Ok(normalized)
            } else {
                Err(ZapError::New(-1, "非法路径".to_string()))
            }
        }
    }
}

/// 规范化上传文件名：允许 `dir/sub/a.txt` 这类相对路径（目录上传），
/// 过滤空段、`.` 与 `..`，避免越出目标目录；结果为空时回退 `unnamed`。
fn sanitize_relative(name: &str) -> String {
    let clean = name
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != "." && *seg != "..")
        .collect::<Vec<_>>()
        .join("/");
    if clean.is_empty() {
        "unnamed".to_string()
    } else {
        clean
    }
}

/// 上传临时文件目录（面板数据盘）：大文件边收边落盘，收完由 zapexec 搬走。
async fn upload_tmp_dir() -> Result<PathBuf, ZapError> {
    let dir = crate::zap::appstore::data_dir().join("tmp").join("upload");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| ZapError::New(-1, format!("创建上传临时目录失败: {}", e)))?;
    Ok(dir)
}

/// 非管理员可访问的私有目录前缀（自己的 home 与私有临时目录）。
/// home 跟随 `user.home_dir`（迁移挂载点后文件管理自动切到新路径），
/// 无记录时回退 `/home/{username}`。
pub(crate) async fn user_private_prefixes(claims: &Claims) -> (String, String) {
    let pool = db::get_db_pool().await;
    let home: Option<String> =
        sqlx::query_scalar("SELECT home_dir FROM user WHERE username = ? AND home_dir != ''")
            .bind(&claims.sub)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
    let home = home.unwrap_or_else(|| format!("/home/{}", claims.sub));
    (home, format!("/tmp/zap-{}", claims.sub))
}

/// 文件操作的执行身份 `(linux 账号, 是否跳过属主校验)`：
/// - 管理员：以自己的 Linux 账号执行，跳过属主校验（可管理 root 拥有的文件）；
/// - 普通用户：以自己的 Linux 账号执行，且只能删改本人文件。
///
/// 这里只决定「以谁的名义执行」与「允许操作哪些文件」，**不决定文件属主**。
/// 属主规则统一放在 zapexec 侧：新建的内容归操作者，修改已有文件时保持原属主。
/// 后者尤其关键 —— 编辑 /etc 下的系统配置若把属主改成操作者本人，
/// 依赖 root 属主读取配置的服务就会起不来。
pub(crate) async fn actor_identity(claims: &Claims) -> Result<(Option<String>, bool), ZapError> {
    let pool = db::get_db_pool().await;
    let lu: Option<String> = sqlx::query_scalar("SELECT linux_user FROM user WHERE id = ?")
        .bind(claims.id as i64)
        .fetch_optional(pool)
        .await?;
    let lu = lu.filter(|u| !u.trim().is_empty());
    if is_admin(claims) {
        return Ok((lu, true));
    }
    match lu {
        Some(u) => Ok((Some(u), false)),
        None => Err(ZapError::New(
            -1,
            "当前账号未绑定系统用户，无法执行文件操作".to_string(),
        )),
    }
}

/// 「替站点归属用户浏览 / 建目录」时的目标身份：`(家目录, 执行用 Linux 账号)`。
///
/// 管理员 / 经销商给客户部署时，项目目录要挑在**客户**的家目录里，而文件管理那套接口
/// 默认只按当前登录账号的家目录划边界，于是 picker 一进客户目录就被拒。这里把两件事一起解决：
///
/// - **边界**：路径必须落在该用户自己的家目录内，越界即拒（不影响管理员自己的文件管理）；
/// - **身份**：以该用户的 Linux 账号执行，新建目录的属主也就是他本人——若仍以管理员名义建，
///   客户进程反而写不进去，站点起不来。
///
/// `user_id` 为空或就是自己时返回 `None`，走原本各自的身份与沙箱。
pub(crate) async fn scoped_owner(
    claims: &Claims,
    user_id: Option<i64>,
) -> Result<Option<(String, String)>, ZapError> {
    let Some(uid) = user_id else {
        return Ok(None);
    };
    if uid == claims.id as i64 {
        return Ok(None);
    }
    if !is_admin(claims) && !is_reseller(claims) {
        return Err(ZapError::New(
            -1,
            "只有管理员或经销商能浏览其他用户的目录".to_string(),
        ));
    }
    // 归属校验复用站点那套：经销商只能挑自己或自己名下的客户，只读演示账号不能作为归属
    crate::routers::site::resolve_target_user(claims, uid).await?;
    let pool = db::get_db_pool().await;
    let row: Option<(String, String, String)> =
        sqlx::query_as("SELECT username, home_dir, linux_user FROM user WHERE id = ?")
            .bind(uid)
            .fetch_optional(pool)
            .await?;
    let (username, home_dir, linux_user) =
        row.ok_or_else(|| ZapError::New(-1, "归属用户不存在".to_string()))?;
    let home = if home_dir.trim().is_empty() {
        format!("/home/{username}")
    } else {
        home_dir.trim().to_string()
    };
    let linux_user = linux_user.trim().to_string();
    if linux_user.is_empty() {
        return Err(ZapError::New(
            -1,
            "归属用户尚未绑定系统账号：请先创建并同步一次站点".to_string(),
        ));
    }
    Ok(Some((home, linux_user)))
}

/// 替归属用户操作时的硬边界：路径必须落在他自己的家目录内。
///
/// 这一步不能省、也不能指望 `check_access` / `check_write_access`：管理员在那两个函数里
/// 是恒放行的，而 scoped 模式恰恰主要是管理员在用——不单独卡一道，`user_id` 就等于把
/// 「以客户身份在任意路径读写」的口子开了出来。
fn require_within_scoped(path: &Path, home: &str) -> Result<(), ZapError> {
    if path_within(path, home) {
        Ok(())
    } else {
        Err(ZapError::New(
            -1,
            format!("只能浏览或修改归属用户家目录（{home}）内的路径"),
        ))
    }
}

/// 审计详情：替归属用户操作时，把「以谁的身份、在谁的家目录里」写清楚，便于事后追溯。
fn scoped_detail(scoped: &Option<(String, String)>) -> String {
    match scoped {
        Some((home, linux_user)) => format!("as={linux_user} home={home}"),
        None => String::new(),
    }
}

/// `path` 是否位于 `prefix` 之内（`prefix` 自身也算在内）。
///
/// 用于 home / 私有 tmp 这类「目录前缀」判断。必须比对到 `/` 边界，
/// 否则 `/home/admin` 会把 `/home/admin-tools` 也一并算进去。
fn path_within(path: &Path, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches('/');
    if prefix.is_empty() {
        return false;
    }
    let p = path.to_string_lossy();
    p == prefix || p.starts_with(&format!("{prefix}/"))
}

/// Check if user has read access to a path.
///
/// 权限模型：
/// - 管理员：任意路径；
/// - 普通用户：仅自己 home（`user.home_dir`，回退 `/home/{username}`）与
///   私有临时目录（`/tmp/zap-{username}`）。
///   彻底移除此前"所有人可读 /var/www、/var/log"的越权隐患。
///
/// home/tmp 前缀由调用方异步查询后传入。
pub(crate) fn check_access(
    claims: &Claims,
    path: &Path,
    home: &str,
    tmp: &str,
) -> Result<(), ZapError> {
    if is_admin(claims) {
        return Ok(());
    }
    if path_within(path, home) || path_within(path, tmp) {
        return Ok(());
    }
    Err(ZapError::New(-1, "没有访问该路径的权限".to_string()))
}

/// Check if user can write to a path（与读权限同一套隔离规则）。
fn check_write_access(claims: &Claims, path: &Path, home: &str, tmp: &str) -> Result<(), ZapError> {
    check_access(claims, path, home, tmp)
}

/// 特殊位（Set UID / Set GID / Sticky）仅 admin 可改动：
/// admin 恒放行；其余角色要求请求值与文件当前特殊位一致（即原样保留，不能新增也不能清除）。
fn special_bits_allowed(claims: &Claims, requested: u32, current: u32) -> bool {
    is_admin(claims) || (requested & 0o7000) == (current & 0o7000)
}

/// 属主/属组名称清洗：空白视为未指定（保持原值）。
fn normalize_name(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

// handlers

/// 列目录时把请求路径解析成实际要列的目标：
/// - 不传 `path`（打开文件管理）：一律进入个人家目录，管理员也一样，
///   免得一进文件管理就是整个根文件系统；
/// - 普通用户传 `/`：仍落到自己的 home（home/tmp 白名单保护，行为不变）；
/// - 其余显式路径原样透传（管理员想回根目录传 `path=/` 即可）。
fn resolve_list_target(is_admin: bool, requested: &str, home: &str) -> String {
    if requested.is_empty() || (!is_admin && requested == "/") {
        home.to_string()
    } else {
        requested.to_string()
    }
}

/// 列本地目录的公共实现：路径收敛 + 越权校验 + home 兜底与自动创建。
///
/// 文件管理与云存储的「从服务器选择」共用这一套隔离规则（两处必须一致，
/// 否则会出现「文件管理进得去、云存储却选不到」的割裂），因此把逻辑收在这里。
/// 返回的 data 额外带 `home`，供前端做侧栏根节点 / 服务器浏览的起点。
pub(crate) async fn list_local_dir(
    claims: &Claims,
    requested: &str,
) -> Result<serde_json::Value, ZapError> {
    list_local_dir_as(claims, requested, None).await
}

/// `user_id` 非空即「替该归属用户浏览」（见 `scoped_owner`）：边界换成他的家目录，
/// 执行身份也换成他的 Linux 账号，于是「管理员给客户挑目录」和「客户自己挑」看到的是同一棵树。
pub(crate) async fn list_local_dir_as(
    claims: &Claims,
    requested: &str,
    user_id: Option<i64>,
) -> Result<serde_json::Value, ZapError> {
    let scoped = scoped_owner(claims, user_id).await?;
    let (home, tmp) = match &scoped {
        // 替别人浏览只放开他的家目录，不带私有 tmp：挑项目目录用不到
        Some((h, _)) => (h.clone(), String::new()),
        None => user_private_prefixes(claims).await,
    };
    // 执行身份：普通用户以自己的 Linux 账号运行（zapexec 侧再卡一道路径沙箱），
    // 管理员跳过属主校验。无绑定系统账号的普通用户在此直接拒绝，避免以 root 裸跑。
    let (as_user, skip_owner_check) = match &scoped {
        Some((_, lu)) => (Some(lu.clone()), true),
        None => actor_identity(claims).await?,
    };
    // 替别人浏览时不做「传 / 就回落到 home」的改写，让越界明确报错而不是被悄悄吞掉
    let raw_path = resolve_list_target(is_admin(claims) || scoped.is_some(), requested, &home);
    let resolved = resolve_path(&raw_path)?;
    if let Some((h, _)) = &scoped {
        require_within_scoped(&resolved, h)?;
    }
    check_access(claims, &resolved, &home, &tmp)?;

    // 首次访问自己的 home 时自动创建（以该用户名义创建，属主即本人）；
    // 替别人浏览不建目录——家目录由站点同步负责，且 zapd 非 root 也 stat 不准
    if scoped.is_none()
        && !is_admin(claims)
        && resolved.as_path() == Path::new(&home)
        && !resolved.exists()
    {
        let _ = crate::zapexec::call(Request::FileMkdir {
            path: home.clone(),
            as_user: as_user.clone(),
            skip_owner_check,
        })
        .await;
    }

    // 管理员的家目录可能压根没建过：默认进 home 失败时退回根目录，
    // 否则文件管理一打开就报「目录不存在」。替别人浏览不能这么兜底——
    // zapd 非 root，stat 不准客户家目录，退到 `/` 等于把边界整个让开。
    let resolved =
        if scoped.is_none() && is_admin(claims) && requested.is_empty() && !resolved.exists() {
            PathBuf::from("/")
        } else {
            resolved
        };

    let resp = crate::zapexec::call(Request::FileList {
        path: resolved.to_string_lossy().to_string(),
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }

    let mut data = resp.data.unwrap_or_else(|| json!({}));
    if let Some(obj) = data.as_object_mut() {
        obj.insert("home".to_string(), json!(home));
    }
    Ok(data)
}

/// GET /system/files/list?path=/
///
/// 不传 `path` 时进入个人家目录；响应额外带上 `home`，前端用它做侧栏根节点
/// 与地址栏起点（cPanel 风格：文件管理始终从家目录开始）。
pub async fn file_list(claims: Claims, Query(query): Query<PathQuery>) -> ZapJsonResult {
    let data =
        list_local_dir_as(&claims, query.path.as_deref().unwrap_or(""), query.user_id).await?;
    Ok(Json(json!({ "code": 0, "message": "ok", "data": data })))
}

#[derive(Deserialize)]
pub struct SearchQuery {
    path: Option<String>,
    keyword: String,
    #[serde(default)]
    max: Option<u32>,
    #[serde(default)]
    depth: Option<u32>,
}

/// GET /system/files/search?path=/some/dir&keyword=foo[&max=500&depth=12]
///
/// 在 `path`（默认同文件管理的家目录兜底）下递归搜索文件名包含 `keyword` 的文件，
/// 结果由 zapexec 在路径沙箱内遍历，带数量/深度上限防 DoS。`keyword` 支持 `*` 通配
/// （如 `*.php`）。权限与 `list` 同一套隔离规则（管理员任意，普通用户仅 home/tmp）。
pub async fn file_search(claims: Claims, Query(q): Query<SearchQuery>) -> ZapJsonResult {
    let keyword = q.keyword.trim();
    if keyword.is_empty() {
        return Err(ZapError::New(-1, "搜索关键词不能为空".to_string()));
    }
    let (home, tmp) = user_private_prefixes(&claims).await;
    let (as_user, skip_owner_check) = actor_identity(&claims).await?;
    let raw_path = resolve_list_target(is_admin(&claims), q.path.as_deref().unwrap_or(""), &home);
    let resolved = resolve_path(&raw_path)?;
    check_access(&claims, &resolved, &home, &tmp)?;
    let max = q.max.unwrap_or(500).clamp(1, 2000);
    let depth = q.depth.unwrap_or(12).clamp(1, 30);
    let resp = crate::zapexec::call(Request::FileSearch {
        path: resolved.to_string_lossy().to_string(),
        keyword: keyword.to_string(),
        max,
        depth,
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    Ok(Json(
        json!({ "code": 0, "message": "ok", "data": resp.data }),
    ))
}

/// GET /system/files/read?path=...
pub async fn file_read(
    claims: Claims,
    Query(query): Query<PathQuery>,
) -> Result<Response, ZapError> {
    let raw_path = query.path.as_deref().unwrap_or("");
    if raw_path.is_empty() {
        return Err(ZapError::New(-1, "缺少路径参数".to_string()));
    }
    let (home, tmp) = user_private_prefixes(&claims).await;
    let resolved = resolve_path(raw_path)?;
    check_access(&claims, &resolved, &home, &tmp)?;
    let (as_user, skip_owner_check) = actor_identity(&claims).await?;

    let resp = crate::zapexec::call(Request::FileRead {
        path: resolved.to_string_lossy().to_string(),
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    Ok(Json(json!({ "code": 0, "message": "ok", "data": resp.data })).into_response())
}

/// POST /system/files/write
pub async fn file_write(
    claims: Claims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<FileOpPayload>,
) -> ZapJsonResult {
    let (home, tmp) = user_private_prefixes(&claims).await;
    let resolved = resolve_path(&payload.path)?;
    check_write_access(&claims, &resolved, &home, &tmp)?;

    let (as_user, skip_owner_check) = actor_identity(&claims).await?;
    let resp = crate::zapexec::call(Request::FileWrite {
        path: resolved.to_string_lossy().to_string(),
        content: payload.content,
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "file_write",
        &resolved.to_string_lossy(),
        "",
    )
    .await;
    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// POST /system/files/delete
pub async fn file_delete(
    claims: Claims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<DeletePayload>,
) -> ZapJsonResult {
    let (home, tmp) = user_private_prefixes(&claims).await;
    let resolved = resolve_path(&payload.path)?;
    check_write_access(&claims, &resolved, &home, &tmp)?;

    let (as_user, skip_owner_check) = actor_identity(&claims).await?;
    let resp = crate::zapexec::call(Request::FileDelete {
        path: resolved.to_string_lossy().to_string(),
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "file_delete",
        &resolved.to_string_lossy(),
        "",
    )
    .await;
    Ok(Json(json!({ "code": 0, "message": resp.message })))
}

#[derive(Deserialize)]
pub struct TrashIdPayload {
    id: String,
}

/// POST /system/files/trash：移入回收站（替代直接删除，可恢复 / 清空）。
pub async fn file_trash(
    claims: Claims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<DeletePayload>,
) -> ZapJsonResult {
    let (home, tmp) = user_private_prefixes(&claims).await;
    let resolved = resolve_path(&payload.path)?;
    check_write_access(&claims, &resolved, &home, &tmp)?;
    let (as_user, skip_owner_check) = actor_identity(&claims).await?;
    let resp = crate::zapexec::call(Request::FileTrash {
        path: resolved.to_string_lossy().to_string(),
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "file_trash",
        &resolved.to_string_lossy(),
        "",
    )
    .await;
    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// GET /system/files/trash：列出当前账号的回收站。
pub async fn list_trash(claims: Claims) -> ZapJsonResult {
    let (as_user, skip_owner_check) = actor_identity(&claims).await?;
    let resp = crate::zapexec::call(Request::FileTrashList {
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// POST /system/files/restore：从回收站恢复到原路径。
pub async fn restore_file(claims: Claims, Json(payload): Json<TrashIdPayload>) -> ZapJsonResult {
    let (as_user, skip_owner_check) = actor_identity(&claims).await?;
    let resp = crate::zapexec::call(Request::FileRestore {
        id: payload.id,
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// POST /system/files/purge：从回收站彻底删除。
pub async fn purge_file(claims: Claims, Json(payload): Json<TrashIdPayload>) -> ZapJsonResult {
    let (as_user, skip_owner_check) = actor_identity(&claims).await?;
    let resp = crate::zapexec::call(Request::FilePurge {
        id: payload.id,
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// POST /system/files/mkdir
pub async fn file_mkdir(
    claims: Claims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<MkdirPayload>,
) -> ZapJsonResult {
    let scoped = scoped_owner(&claims, payload.user_id).await?;
    let (home, tmp) = match &scoped {
        Some((h, _)) => (h.clone(), String::new()),
        None => user_private_prefixes(&claims).await,
    };
    let resolved = resolve_path(&payload.path)?;
    if let Some((h, _)) = &scoped {
        require_within_scoped(&resolved, h)?;
    }
    check_write_access(&claims, &resolved, &home, &tmp)?;

    // 替归属用户建目录：以他的 Linux 账号执行，建出来的属主就是他本人
    let (as_user, skip_owner_check) = match &scoped {
        Some((_, lu)) => (Some(lu.clone()), true),
        None => actor_identity(&claims).await?,
    };
    let resp = crate::zapexec::call(Request::FileMkdir {
        path: resolved.to_string_lossy().to_string(),
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "file_mkdir",
        &resolved.to_string_lossy(),
        &scoped_detail(&scoped),
    )
    .await;
    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// POST /system/files/rename
pub async fn file_rename(
    claims: Claims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<FileOpPayload>,
) -> ZapJsonResult {
    let scoped = scoped_owner(&claims, payload.user_id).await?;
    let (home, tmp) = match &scoped {
        Some((h, _)) => (h.clone(), String::new()),
        None => user_private_prefixes(&claims).await,
    };
    let old_path = resolve_path(&payload.path)?;
    // 新旧两端都要在归属用户家目录内，否则一次改名就能把目录「搬出」去
    if let Some((h, _)) = &scoped {
        require_within_scoped(&old_path, h)?;
    }
    check_write_access(&claims, &old_path, &home, &tmp)?;

    // 存在性只在「操作自己的文件」时由 zapd 预检：zapd 非 root，stat 不到别人的目录，
    // 替归属用户改名时这步交给 zapexec（root）判定
    if scoped.is_none() && !old_path.exists() {
        return Err(ZapError::New(-1, "源文件不存在".to_string()));
    }

    let new_path = resolve_path(&payload.new_path)?;
    if let Some((h, _)) = &scoped {
        require_within_scoped(&new_path, h)?;
    }
    check_write_access(&claims, &new_path, &home, &tmp)?;

    let (as_user, skip_owner_check) = match &scoped {
        Some((_, lu)) => (Some(lu.clone()), true),
        None => actor_identity(&claims).await?,
    };
    let resp = crate::zapexec::call(Request::FileRename {
        path: old_path.to_string_lossy().to_string(),
        new_path: new_path.to_string_lossy().to_string(),
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "file_rename",
        &format!(
            "{} → {}",
            old_path.to_string_lossy(),
            new_path.to_string_lossy()
        ),
        &scoped_detail(&scoped),
    )
    .await;
    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// POST /system/files/chmod
///
/// 修改文件/目录权限（cPanel 风格）：mode 为八进制数值（如 0755 → 493），
/// 仅低 12 位有效（含 setuid/setgid/sticky）。
/// 特殊位（setuid/setgid/sticky）为高危权限，仅 admin 可改动：
/// 非 admin 请求中的特殊位必须与文件当前值一致（即原样保留），否则拒绝。
pub async fn file_chmod(
    claims: Claims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<ChmodPayload>,
) -> ZapJsonResult {
    if payload.mode & !0o7777 != 0 {
        return Err(ZapError::New(
            -1,
            "权限值非法：仅支持 0-7777（八进制）".to_string(),
        ));
    }
    let (home, tmp) = user_private_prefixes(&claims).await;
    let resolved = resolve_path(&payload.path)?;
    check_write_access(&claims, &resolved, &home, &tmp)?;

    if !resolved.exists() {
        return Err(ZapError::New(-1, "路径不存在".to_string()));
    }

    // 特殊位（Set UID / Set GID / Sticky）仅 admin 可设置：
    // 非 admin 只能改 rwx 位，且特殊位必须保持文件当前取值（前端同样不暴露这几个开关，
    // 这里兜底拦住手工构造的请求）。
    let mut mode = payload.mode;
    if !is_admin(&claims) {
        use std::os::unix::fs::PermissionsExt;
        let current_mode = tokio::fs::metadata(&resolved)
            .await
            .map_err(|e| ZapError::New(-1, format!("读取当前权限失败：{e}")))?
            .permissions()
            .mode();
        if !special_bits_allowed(&claims, payload.mode, current_mode) {
            return Err(ZapError::New(
                -1,
                "特殊权限位（Set UID / Set GID / Sticky）仅管理员可设置".to_string(),
            ));
        }
        // 递归时子项的特殊位各不相同、无法逐项校验：非 admin 一律只改 rwx，剥离特殊位
        if payload.recursive {
            mode &= 0o777;
        }
    }

    let (as_user, skip_owner_check) = actor_identity(&claims).await?;
    let resp = crate::zapexec::call(Request::FileChmod {
        path: resolved.to_string_lossy().to_string(),
        mode,
        recursive: payload.recursive,
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }

    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "file_chmod",
        &format!("{} ({:04o})", resolved.to_string_lossy(), payload.mode),
        "",
    )
    .await;

    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// POST /system/files/chown
///
/// 修改文件/目录的属主与属组：仅 admin 可用（普通用户改属主等于越权）。
/// `owner` / `group` 传 Linux 名称，不传表示保持不变；`recursive` 为 true 时递归应用。
pub async fn file_chown(
    claims: Claims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<ChownPayload>,
) -> ZapJsonResult {
    if !is_admin(&claims) {
        return Err(ZapError::New(-1, "仅管理员可以修改文件属主".to_string()));
    }
    let owner = normalize_name(payload.owner);
    let group = normalize_name(payload.group);
    if owner.is_none() && group.is_none() {
        return Err(ZapError::New(-1, "请至少指定新的属主或属组".to_string()));
    }
    let resolved = resolve_path(&payload.path)?;
    if !resolved.exists() {
        return Err(ZapError::New(-1, "路径不存在".to_string()));
    }

    let (as_user, skip_owner_check) = actor_identity(&claims).await?;
    let resp = crate::zapexec::call(Request::FileChown {
        path: resolved.to_string_lossy().to_string(),
        owner: owner.clone(),
        group: group.clone(),
        recursive: payload.recursive,
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }

    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "file_chown",
        &format!(
            "{} owner={:?} group={:?} recursive={}",
            resolved.to_string_lossy(),
            owner,
            group,
            payload.recursive
        ),
        "",
    )
    .await;

    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// POST /system/files/copy
pub async fn file_copy(
    claims: Claims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<CopyPayload>,
) -> ZapJsonResult {
    let (home, tmp) = user_private_prefixes(&claims).await;
    let src = resolve_path(&payload.path)?;
    check_access(&claims, &src, &home, &tmp)?;
    if !src.exists() {
        return Err(ZapError::New(-1, "源文件不存在".to_string()));
    }

    let dst = resolve_path(&payload.new_path)?;
    check_write_access(&claims, &dst, &home, &tmp)?;

    let (as_user, skip_owner_check) = actor_identity(&claims).await?;
    let resp = crate::zapexec::call(Request::FileCopy {
        path: src.to_string_lossy().to_string(),
        new_path: dst.to_string_lossy().to_string(),
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }

    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "file_copy",
        &format!("{} → {}", src.to_string_lossy(), dst.to_string_lossy()),
        "",
    )
    .await;

    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// POST /system/files/archive
///
/// 把选中的文件/目录打包成 zip。
/// 传 `dest_dir` 时压缩包写进该目录（打包到目录），否则返回 base64 字节供下载。
pub async fn file_archive(
    claims: Claims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<ArchivePayload>,
) -> ZapJsonResult {
    let (home, tmp) = user_private_prefixes(&claims).await;
    let base = resolve_path(&payload.base_dir)?;
    check_access(&claims, &base, &home, &tmp)?;
    if payload.paths.is_empty() {
        return Err(ZapError::New(-1, "请选择要打包的文件".to_string()));
    }

    // 校验所有源路径的访问权限
    for p in &payload.paths {
        let resolved = resolve_path(p)?;
        check_access(&claims, &resolved, &home, &tmp)?;
    }

    // 打包到目录：目标目录要有写权限，压缩包归当前操作者所有
    let dest_dir = match &payload.dest_dir {
        Some(d) => {
            let resolved = resolve_path(d)?;
            check_write_access(&claims, &resolved, &home, &tmp)?;
            Some(resolved.to_string_lossy().to_string())
        }
        None => None,
    };
    let (as_user, skip_owner_check) = if dest_dir.is_some() {
        actor_identity(&claims).await?
    } else {
        (None, false)
    };

    let resp = crate::zapexec::call(Request::FileArchive {
        paths: payload.paths.clone(),
        name: payload.name.clone(),
        base_dir: base.to_string_lossy().to_string(),
        dest_dir: dest_dir.clone(),
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }

    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "file_archive",
        &format!(
            "{}{} ({} 项)",
            base.to_string_lossy(),
            dest_dir.map(|d| format!(" → {d}")).unwrap_or_default(),
            payload.paths.len()
        ),
        "",
    )
    .await;

    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// POST /system/files/extract
///
/// 解压压缩包到指定目录。支持 zip / tar / tar.gz / tgz；
/// `overwrite` 为 true 时覆盖同名文件。落地的文件归当前操作者所有。
pub async fn file_extract(
    claims: Claims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<ExtractPayload>,
) -> ZapJsonResult {
    let (home, tmp) = user_private_prefixes(&claims).await;
    let archive = resolve_path(&payload.path)?;
    check_access(&claims, &archive, &home, &tmp)?;

    let dest = resolve_path(&payload.dest_dir)?;
    check_write_access(&claims, &dest, &home, &tmp)?;

    let (as_user, skip_owner_check) = actor_identity(&claims).await?;

    let resp = crate::zapexec::call(Request::FileExtract {
        path: archive.to_string_lossy().to_string(),
        dest_dir: dest.to_string_lossy().to_string(),
        overwrite: payload.overwrite,
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }

    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "file_extract",
        &format!("{} → {}", archive.to_string_lossy(), dest.to_string_lossy()),
        "",
    )
    .await;

    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// GET /system/files/download?path=...
pub async fn file_download(
    claims: Claims,
    Query(query): Query<PathQuery>,
) -> Result<Response, ZapError> {
    let raw_path = query.path.as_deref().unwrap_or("");
    if raw_path.is_empty() {
        return Err(ZapError::New(-1, "缺少路径参数".to_string()));
    }
    let (home, tmp) = user_private_prefixes(&claims).await;
    let resolved = resolve_path(raw_path)?;
    check_access(&claims, &resolved, &home, &tmp)?;
    let (as_user, skip_owner_check) = actor_identity(&claims).await?;

    let resp = crate::zapexec::call(Request::FileDownload {
        path: resolved.to_string_lossy().to_string(),
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }

    let data = resp.data.unwrap_or_else(|| json!({}));
    let file_name = data
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("download")
        .to_string();
    let content = data.get("content").and_then(|v| v.as_str()).unwrap_or("");
    let bytes = zap_proto::b64_decode(content)
        .map_err(|e| ZapError::Error(format!("内容解码失败: {e}")))?;

    let mime = mime_guess::from_path(&resolved).first_or_octet_stream();

    Ok(Response::builder()
        .header(header::CONTENT_TYPE, mime.as_ref())
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", file_name),
        )
        .body(Body::from(bytes))
        .unwrap())
}

/// POST /system/files/download/start：登记一个服务端后台下载任务。
///
/// 任务落在 `task_queue`（kind=download），浏览器断开 / 用户退出都不影响执行；
/// 前端从 `/task/list?kind=download` 读进度，从这里拿最终结果路径。
pub async fn download_start(
    claims: Claims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<DownloadStartPayload>,
) -> ZapJsonResult {
    let t = crate::zap::download::start(
        &claims,
        crate::zap::download::StartPayload {
            url: payload.url,
            name: payload.name,
            dest_dir: payload.dest_dir,
        },
    )
    .await?;
    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "file_download_start",
        &t.task_id,
        &format!("url={} path={}", t.title, t.pkg),
    )
    .await;
    Ok(Json(
        json!({ "code": 0, "message": "OK", "data": t.to_json() }),
    ))
}

/// GET /system/files/download/result?task_id=...：取已完成下载的目标路径。
pub async fn download_result(
    claims: Claims,
    Query(query): Query<DownloadResultQuery>,
) -> ZapJsonResult {
    let t = task::ensure_access(&claims, &query.task_id).await?;
    if t.kind != task::KIND_DOWNLOAD {
        return Err(ZapError::New(-1, "该任务不是下载任务".to_string()));
    }
    if t.status != task::STATUS_SUCCESS {
        return Err(ZapError::New(-1, "下载尚未完成或已失败".to_string()));
    }
    let name = Path::new(&t.pkg)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".to_string());
    Ok(Json(
        json!({ "code": 0, "message": "OK", "data": { "path": t.pkg, "name": name } }),
    ))
}

/// POST /system/files/upload
pub async fn file_upload(
    claims: Claims,
    Extension(client_addr): Extension<SocketAddr>,
    Query(query): Query<PathQuery>,
    mut multipart: Multipart,
) -> Result<Response, ZapError> {
    let target_dir = query.path.as_deref().unwrap_or("/tmp");
    let (home, tmp) = user_private_prefixes(&claims).await;
    let resolved_dir = resolve_path(target_dir)?;
    check_write_access(&claims, &resolved_dir, &home, &tmp)?;

    let (as_user, skip_owner_check) = actor_identity(&claims).await?;
    let mut uploaded: Vec<String> = Vec::new();

    // 边收边写盘：早先是 `field.bytes()` 把整个文件读进内存再 base64 放大 1.33 倍，
    // 大文件会把 zapd 撑爆。落盘目录放在面板数据盘（不是 /tmp，避免大文件撑满内存盘）。
    let run_dir = upload_tmp_dir().await?.join(format!(
        "{}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0),
        rand::random::<u32>()
    ));
    tokio::fs::create_dir_all(&run_dir)
        .await
        .map_err(|e| ZapError::New(-1, format!("创建上传临时目录失败: {}", e)))?;

    let mut seq = 0u32;
    loop {
        let mut field = match multipart.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            // 请求体超限（未放开 DefaultBodyLimit 时 axum 默认只收 2MB）、连接中断
            // 都会走到这里。以前是 `while let Ok(Some(..))` 直接吞掉，表现为
            // 「点了上传没反应 / 报没有上传文件」，真实原因被藏起来了。
            Err(e) => {
                let _ = tokio::fs::remove_dir_all(&run_dir).await;
                return Err(ZapError::New(-1, format!("上传中断：{}", e)));
            }
        };
        let file_name = field.file_name().unwrap_or("unnamed").to_string();
        // 目录上传时浏览器把相对路径放进 filename（`dir/sub/a.txt`），
        // 清洗后交给 zapexec 逐级建目录；越界段由 sanitize_relative 过滤。
        let rel_name = sanitize_relative(&file_name);

        seq += 1;
        let tmp_path = run_dir.join(format!("{seq}.part"));
        let mut out = tokio::fs::File::create(&tmp_path)
            .await
            .map_err(|e| ZapError::New(-1, format!("创建临时文件失败: {}", e)))?;
        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => {
                    if let Err(e) = out.write_all(&chunk).await {
                        let _ = tokio::fs::remove_dir_all(&run_dir).await;
                        return Err(ZapError::New(-1, format!("写入临时文件失败: {}", e)));
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    let _ = tokio::fs::remove_dir_all(&run_dir).await;
                    return Err(ZapError::New(
                        -1,
                        format!("接收文件「{}」失败：{}", rel_name, e),
                    ));
                }
            }
        }
        if let Err(e) = out.flush().await {
            let _ = tokio::fs::remove_dir_all(&run_dir).await;
            return Err(ZapError::New(-1, format!("写入临时文件失败: {}", e)));
        }
        drop(out);

        let resp = crate::zapexec::call(Request::FileUpload {
            path: resolved_dir.to_string_lossy().to_string(),
            name: rel_name.clone(),
            tmp: tmp_path.to_string_lossy().to_string(),
            as_user: as_user.clone(),
            skip_owner_check,
        })
        .await;
        // 成功时 exec 已把临时文件搬走/删除；失败时这里兜底清理，不留半截文件
        let _ = tokio::fs::remove_file(&tmp_path).await;
        let resp = resp?;
        if resp.code != 0 {
            let _ = tokio::fs::remove_dir_all(&run_dir).await;
            return Err(ZapError::New(resp.code, resp.message));
        }
        uploaded.push(rel_name);
    }
    let _ = tokio::fs::remove_dir(&run_dir).await;

    if uploaded.is_empty() {
        return Err(ZapError::New(-1, "没有上传文件".to_string()));
    }

    audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "file_upload",
        &resolved_dir.to_string_lossy(),
        &uploaded.join(", "),
    )
    .await;

    Ok(Json(json!({
        "code": 0,
        "message": "上传成功",
        "data": { "files": uploaded, "target_dir": resolved_dir.to_string_lossy() }
    }))
    .into_response())
}

/// GET /system/files/info?path=...
pub async fn file_info(claims: Claims, Query(query): Query<PathQuery>) -> ZapJsonResult {
    let raw_path = query.path.as_deref().unwrap_or("/");
    let (home, tmp) = user_private_prefixes(&claims).await;
    let resolved = resolve_path(raw_path)?;
    check_access(&claims, &resolved, &home, &tmp)?;
    let (as_user, skip_owner_check) = actor_identity(&claims).await?;

    let resp = crate::zapexec::call(Request::FileInfo {
        path: resolved.to_string_lossy().to_string(),
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    Ok(Json(
        json!({ "code": 0, "message": "ok", "data": resp.data }),
    ))
}

/// GET /system/files/dir_size?path=...
/// 计算目录（递归）占用大小，返回字节数；普通文件则直接返回其大小。
pub async fn file_dir_size(claims: Claims, Query(query): Query<PathQuery>) -> ZapJsonResult {
    let raw_path = query.path.as_deref().unwrap_or("/");
    let (home, tmp) = user_private_prefixes(&claims).await;
    let resolved = resolve_path(raw_path)?;
    check_access(&claims, &resolved, &home, &tmp)?;
    let (as_user, skip_owner_check) = actor_identity(&claims).await?;

    let resp = crate::zapexec::call(Request::DirSize {
        path: resolved.to_string_lossy().to_string(),
        as_user,
        skip_owner_check,
    })
    .await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    Ok(Json(
        json!({ "code": 0, "message": "ok", "data": resp.data }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zap::jwt::Claims;

    fn claims_for(username: &str) -> Claims {
        Claims {
            id: 1,
            iat: 0,
            sub: username.to_string(),
            iss: "Zap".to_string(),
            exp: 0,
            roles: String::new(),
            token_version: 0,
            scope: String::new(),
        }
    }

    fn admin_claims() -> Claims {
        let mut c = claims_for("admin");
        c.roles = "admin".to_string();
        c
    }

    /// 测试辅助：以 claims.sub 推导 home/tmp 前缀并校验读权限
    fn access(c: &Claims, p: &str) -> Result<(), ZapError> {
        let home = format!("/home/{}", c.sub);
        let tmp = format!("/tmp/zap-{}", c.sub);
        check_access(c, Path::new(p), &home, &tmp)
    }

    /// 测试辅助：以 claims.sub 推导 home/tmp 前缀并校验写权限
    fn waccess(c: &Claims, p: &str) -> Result<(), ZapError> {
        let home = format!("/home/{}", c.sub);
        let tmp = format!("/tmp/zap-{}", c.sub);
        check_write_access(c, Path::new(p), &home, &tmp)
    }

    #[test]
    fn home_prefix_matches_only_full_segments() {
        // 目录自身与其下任意层级的子项都算命中
        assert!(path_within(Path::new("/home/admin"), "/home/admin"));
        assert!(path_within(Path::new("/home/admin/a.txt"), "/home/admin"));
        assert!(path_within(
            Path::new("/home/admin/sub/deep"),
            "/home/admin"
        ));

        // 字符串前缀相同但不是同一个目录：不能算命中，
        // 否则 /home/admin-tools 会被当成 admin 的 home（越权）
        assert!(!path_within(Path::new("/home/admin-tools"), "/home/admin"));
        assert!(!path_within(Path::new("/home/adminx/f"), "/home/admin"));

        // 完全无关的路径
        assert!(!path_within(Path::new("/etc/nginx"), "/home/admin"));
        assert!(!path_within(Path::new("/home/alice"), "/home/admin"));

        // 结尾斜杠宽容处理；空前缀一律不命中（否则会命中所有路径）
        assert!(path_within(Path::new("/home/admin/x"), "/home/admin/"));
        assert!(!path_within(Path::new("/anything"), ""));
    }

    #[test]
    fn scoped_owner_boundary_holds_even_for_admin() {
        // 替归属用户浏览 / 建目录时，边界必须独立成立：check_access 对管理员是恒放行的，
        // 少了这道卡控，user_id 就等于「以客户身份在任意路径读写」
        let home = "/home/u123";
        assert!(require_within_scoped(Path::new("/home/u123"), home).is_ok());
        assert!(require_within_scoped(Path::new("/home/u123/site/dist"), home).is_ok());
        // 同前缀的兄弟账号不是同一个家目录
        assert!(require_within_scoped(Path::new("/home/u1234/secret"), home).is_err());
        assert!(require_within_scoped(Path::new("/etc/passwd"), home).is_err());
        assert!(require_within_scoped(Path::new("/"), home).is_err());
        // 归属用户为空家目录时不放开任何路径
        assert!(require_within_scoped(Path::new("/home/u123/a"), "").is_err());
    }

    #[test]
    fn admin_can_access_any_path() {
        let c = admin_claims();
        assert!(access(&c, "/etc/shadow").is_ok());
        assert!(access(&c, "/var/www").is_ok());
    }

    #[test]
    fn only_admin_can_change_special_bits() {
        let admin = admin_claims();
        let user = claims_for("alice");
        // admin：新增 / 清除特殊位均放行
        assert!(special_bits_allowed(&admin, 0o4755, 0o0755));
        assert!(special_bits_allowed(&admin, 0o0755, 0o4755));
        // 普通用户：特殊位与文件当前值一致（原样保留）放行，rwx 位可改
        assert!(special_bits_allowed(&user, 0o4755, 0o4755));
        assert!(special_bits_allowed(&user, 0o4777, 0o4755));
        assert!(special_bits_allowed(&user, 0o0755, 0o0755));
        // 普通用户：新增 / 清除 Set UID / Set GID / Sticky 均拒绝
        assert!(!special_bits_allowed(&user, 0o4755, 0o0755));
        assert!(!special_bits_allowed(&user, 0o0755, 0o4755));
        assert!(!special_bits_allowed(&user, 0o2775, 0o0775));
        assert!(!special_bits_allowed(&user, 0o1777, 0o0777));
    }

    #[test]
    fn list_defaults_to_home() {
        // 打开文件管理（不传 path）：管理员与普通用户都进自己的家目录
        assert_eq!(resolve_list_target(true, "", "/home/admin"), "/home/admin");
        assert_eq!(resolve_list_target(false, "", "/home/alice"), "/home/alice");
        // 普通用户点「根」仍落到家目录；管理员可以显式进根目录
        assert_eq!(
            resolve_list_target(false, "/", "/home/alice"),
            "/home/alice"
        );
        assert_eq!(resolve_list_target(true, "/", "/home/admin"), "/");
        // 显式路径原样透传
        assert_eq!(resolve_list_target(true, "/etc", "/home/admin"), "/etc");
        assert_eq!(
            resolve_list_target(false, "/home/alice/www", "/home/alice"),
            "/home/alice/www"
        );
    }

    #[test]
    fn user_can_access_own_home() {
        let c = claims_for("alice");
        assert!(access(&c, "/home/alice").is_ok());
        assert!(access(&c, "/home/alice/www/index.html").is_ok());
    }

    #[test]
    fn home_prefix_follows_given_root() {
        // 迁移到 /home2 后：目标前缀放行，旧前缀拒绝
        let c = claims_for("alice");
        assert!(
            check_access(
                &c,
                Path::new("/home2/alice/www"),
                "/home2/alice",
                "/tmp/zap-alice"
            )
            .is_ok()
        );
        assert!(
            check_access(
                &c,
                Path::new("/home/alice/www"),
                "/home2/alice",
                "/tmp/zap-alice"
            )
            .is_err()
        );
    }

    #[test]
    fn user_cannot_access_others_home() {
        let c = claims_for("alice");
        assert!(access(&c, "/home/bob").is_err());
        assert!(access(&c, "/home/bob/secret").is_err());
        // 前缀混淆攻击：/home/aliceevil 不属于 alice
        assert!(access(&c, "/home/aliceevil").is_err());
    }

    #[test]
    fn user_cannot_access_system_paths() {
        let c = claims_for("alice");
        // 此前普通用户可读 /var/www、/var/log，现已禁止
        for p in ["/var/www", "/var/log", "/etc/passwd", "/root", "/tmp"] {
            assert!(access(&c, p).is_err(), "{p} 应被拒绝");
        }
    }

    #[test]
    fn user_can_access_private_tmp() {
        let c = claims_for("alice");
        assert!(access(&c, "/tmp/zap-alice").is_ok());
        assert!(access(&c, "/tmp/zap-alice/t.txt").is_ok());
        assert!(access(&c, "/tmp/zap-bob/t.txt").is_err());
    }

    #[test]
    fn write_access_same_as_read() {
        let c = claims_for("alice");
        assert!(waccess(&c, "/home/alice/x").is_ok());
        assert!(waccess(&c, "/var/www").is_err());
    }
}
