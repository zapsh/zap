// SPDX-License-Identifier: AGPL-3.0-only
//! 内置 Git 路由（原 Git 插件下线后的原生实现）。
//!
//! 执行身份：zapd 按登录态解析面板用户对应的 Linux 账号传给 zapexec，
//! git 以该账号降权运行（前端无法指定身份）；管理员无 Linux 账号时以 root 运行。
//! 权限点：读操作 `git:view`，改动仓库状态的操作 `git:write`（见 access.rs RULES），
//! 写操作全部落审计日志。

use std::net::SocketAddr;

use axum::Router;
use axum::extract::{Extension, Json};
use axum::routing::post;
use serde::Deserialize;
use serde_json::json;
use zap_proto::Request;

use crate::zap::ZapError;
use crate::zap::ZapJsonResult;
use crate::zap::audit;
use crate::zap::jwt::ValidatedClaims;

// ── 请求体 ────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct GitCwdReq {
    pub cwd: String,
}

#[derive(Deserialize)]
pub struct GitLogReq {
    pub cwd: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub offset: Option<u32>,
}

#[derive(Deserialize)]
pub struct GitDiffReq {
    pub cwd: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub staged: bool,
}

#[derive(Deserialize)]
pub struct GitStageReq {
    pub cwd: String,
    pub op: String,
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Deserialize)]
pub struct GitCommitReq {
    pub cwd: String,
    pub message: String,
    /// 改写最近一次提交（git commit --amend）
    #[serde(default)]
    pub amend: bool,
}

#[derive(Deserialize)]
pub struct GitBranchReq {
    pub cwd: String,
    pub op: String,
    pub name: String,
    #[serde(default)]
    pub new_name: Option<String>,
    #[serde(default)]
    pub force: bool,
}

#[derive(Deserialize)]
pub struct GitSyncReq {
    pub cwd: String,
    pub op: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub force: bool,
    /// push 目标远程（缺省 origin）
    #[serde(default)]
    pub remote: Option<String>,
    /// 显式指定 SSH 密钥名（缺省按仓库 config zap.ssh.* 解析）
    #[serde(default)]
    pub ssh_key: Option<String>,
    /// pull 策略：ff-only（缺省）/ rebase / merge
    #[serde(default)]
    pub pull_mode: Option<String>,
}

#[derive(Deserialize)]
pub struct GitStashReq {
    pub cwd: String,
    pub op: String,
    #[serde(default)]
    pub index: Option<u32>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Deserialize)]
pub struct GitSetupReq {
    pub cwd: String,
    pub op: String,
    #[serde(default)]
    pub url: Option<String>,
    /// clone 使用的 SSH 密钥名（可空）
    #[serde(default)]
    pub ssh_key: Option<String>,
}

#[derive(Deserialize)]
pub struct GitRemoteReq {
    pub cwd: String,
    /// list / add / set_url / remove / set_key / set_sign / set_identity
    pub op: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub ssh_key: Option<String>,
    /// set_identity：提交者邮箱
    #[serde(default)]
    pub email: Option<String>,
    /// set_identity：true = 写仓库本地配置，false = 清除本地配置用全局
    #[serde(default)]
    pub local: bool,
}

// ── 公共逻辑 ──────────────────────────────────────────────

/// 登录用户对应的 Linux 账号（空 = 管理员，无账号 → zapexec 以 root 运行）。
async fn linux_user_of(claims: &ValidatedClaims) -> Result<Option<String>, ZapError> {
    let (_home, linux_user) = super::plugins::load_user_home(claims.id as i64).await?;
    Ok(if linux_user.is_empty() {
        None
    } else {
        Some(linux_user)
    })
}

/// 读操作：转发并解包（code != 0 转业务错误）。
async fn call_read(req: Request) -> ZapJsonResult {
    let resp = crate::zapexec::call(req).await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

/// 写操作：转发 + 审计（target 记仓库路径，便于事后追溯「谁动了哪个仓库」）。
async fn call_write(
    claims: &ValidatedClaims,
    addr: &SocketAddr,
    action: &str,
    cwd: &str,
    req: Request,
) -> ZapJsonResult {
    let resp = crate::zapexec::call(req).await?;
    if resp.code != 0 {
        return Err(ZapError::New(resp.code, resp.message));
    }
    audit::log(
        Some(claims),
        Some(addr.ip().to_string().as_str()),
        action,
        "git:repo",
        cwd,
    )
    .await;
    Ok(Json(
        json!({ "code": 0, "message": resp.message, "data": resp.data }),
    ))
}

// ── 读操作 handler ────────────────────────────────────────

pub async fn repo(claims: ValidatedClaims, Json(p): Json<GitCwdReq>) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_read(Request::GitRepo {
        cwd: p.cwd,
        linux_user,
    })
    .await
}

pub async fn status(claims: ValidatedClaims, Json(p): Json<GitCwdReq>) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_read(Request::GitStatus {
        cwd: p.cwd,
        linux_user,
    })
    .await
}

pub async fn log(claims: ValidatedClaims, Json(p): Json<GitLogReq>) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_read(Request::GitLog {
        cwd: p.cwd.clone(),
        linux_user,
        branch: p.branch,
        limit: p.limit,
        offset: p.offset,
    })
    .await
}

pub async fn diff(claims: ValidatedClaims, Json(p): Json<GitDiffReq>) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_read(Request::GitDiff {
        cwd: p.cwd.clone(),
        linux_user,
        path: p.path,
        commit: p.commit,
        staged: p.staged,
    })
    .await
}

pub async fn branches(claims: ValidatedClaims, Json(p): Json<GitCwdReq>) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_read(Request::GitBranches {
        cwd: p.cwd,
        linux_user,
    })
    .await
}

pub async fn stash_list(claims: ValidatedClaims, Json(p): Json<GitCwdReq>) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_read(Request::GitStash {
        cwd: p.cwd.clone(),
        linux_user,
        op: "list".into(),
        index: None,
        message: None,
    })
    .await
}

// ── 写操作 handler（全部落审计）───────────────────────────

pub async fn stage(
    claims: ValidatedClaims,
    Extension(addr): Extension<SocketAddr>,
    Json(p): Json<GitStageReq>,
) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_write(
        &claims,
        &addr,
        &format!("git_stage_{}", p.op),
        &p.cwd,
        Request::GitStage {
            cwd: p.cwd.clone(),
            linux_user,
            op: p.op,
            paths: p.paths,
        },
    )
    .await
}

pub async fn commit(
    claims: ValidatedClaims,
    Extension(addr): Extension<SocketAddr>,
    Json(p): Json<GitCommitReq>,
) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_write(
        &claims,
        &addr,
        "git_commit",
        &p.cwd,
        Request::GitCommit {
            cwd: p.cwd.clone(),
            linux_user,
            message: p.message,
            amend: p.amend,
        },
    )
    .await
}

pub async fn branch(
    claims: ValidatedClaims,
    Extension(addr): Extension<SocketAddr>,
    Json(p): Json<GitBranchReq>,
) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_write(
        &claims,
        &addr,
        &format!("git_branch_{}", p.op),
        &p.cwd,
        Request::GitBranch {
            cwd: p.cwd.clone(),
            linux_user,
            op: p.op,
            name: p.name,
            new_name: p.new_name,
            force: p.force,
        },
    )
    .await
}

pub async fn sync(
    claims: ValidatedClaims,
    Extension(addr): Extension<SocketAddr>,
    Json(p): Json<GitSyncReq>,
) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_write(
        &claims,
        &addr,
        &format!("git_{}", p.op),
        &p.cwd,
        Request::GitSync {
            cwd: p.cwd.clone(),
            linux_user,
            op: p.op,
            branch: p.branch,
            force: p.force,
            remote: p.remote,
            ssh_key: p.ssh_key,
            pull_mode: p.pull_mode,
        },
    )
    .await
}

pub async fn stash_op(
    claims: ValidatedClaims,
    Extension(addr): Extension<SocketAddr>,
    Json(p): Json<GitStashReq>,
) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_write(
        &claims,
        &addr,
        &format!("git_stash_{}", p.op),
        &p.cwd,
        Request::GitStash {
            cwd: p.cwd.clone(),
            linux_user,
            op: p.op,
            index: p.index,
            message: p.message,
        },
    )
    .await
}

pub async fn setup(
    claims: ValidatedClaims,
    Extension(addr): Extension<SocketAddr>,
    Json(p): Json<GitSetupReq>,
) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_write(
        &claims,
        &addr,
        &format!("git_{}", p.op),
        &p.cwd,
        Request::GitSetup {
            cwd: p.cwd.clone(),
            linux_user,
            op: p.op,
            url: p.url,
            ssh_key: p.ssh_key,
        },
    )
    .await
}

pub async fn remote(
    claims: ValidatedClaims,
    Extension(addr): Extension<SocketAddr>,
    Json(p): Json<GitRemoteReq>,
) -> ZapJsonResult {
    let linux_user = linux_user_of(&claims).await?;
    call_write(
        &claims,
        &addr,
        &format!("git_remote_{}", p.op),
        &p.cwd,
        Request::GitRemote {
            cwd: p.cwd.clone(),
            linux_user,
            op: p.op,
            name: p.name,
            url: p.url,
            ssh_key: p.ssh_key,
            email: p.email,
            local: p.local,
        },
    )
    .await
}

pub fn routers() -> Router {
    Router::new()
        // 读（git:view）
        .route("/repo", post(repo))
        .route("/status", post(status))
        .route("/log", post(log))
        .route("/diff", post(diff))
        .route("/branches", post(branches))
        .route("/stash", post(stash_list))
        // 写（git:write，全部落审计）
        .route("/stage", post(stage))
        .route("/commit", post(commit))
        .route("/branch", post(branch))
        .route("/sync", post(sync))
        .route("/stash_op", post(stash_op))
        .route("/setup", post(setup))
        .route("/remote", post(remote))
}
