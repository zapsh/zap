// SPDX-License-Identifier: AGPL-3.0-only
//! 会话版本号（tokenVersion）与「下线所有设备」。
//!
//! JWT 是无状态的：签发后服务端不保存任何会话，因此无法按 token 逐个作废
//! （登出只是让浏览器丢弃 Cookie，token 本身在 `exp` 之前依然有效）。
//!
//! 版本号分两个维度，避免「登出」误伤集群受控端采集用的静态 API Token：
//!
//! - `jwt_version`（`user.jwt_version`）：面板 JWT 会话版本号。**登出**、下线所有设备、
//!   改密、禁用账号时 +1；签发 JWT 时写入 Claims 的 `tv`，校验时落后即拒绝。
//! - `token_version`（`user.token_version`）：静态 `zap_` API Token 吊销版本号。
//!   **仅**在下线所有设备、改密、禁用账号时 +1（登出不推高）；Token 创建时把当时的
//!   版本号记在 `api_token.token_version`，校验时落后即判为已下线。
//!
//! 两个版本号在内存各缓存一份（启动时全量载入），校验路径不必查库——
//! 每个请求只是一次 `RwLock` 读。

use std::collections::HashMap;
use std::sync::RwLock;

use once_cell::sync::Lazy;
use sqlx::SqlitePool;
use tracing::error;

use crate::db;

/// user_id -> 静态 API Token 吊销版本号（`user.token_version`）。
static TOKEN_VERSIONS: Lazy<RwLock<HashMap<i64, i64>>> = Lazy::new(|| RwLock::new(HashMap::new()));

/// user_id -> 面板 JWT 会话版本号（`user.jwt_version`）。
static JWT_VERSIONS: Lazy<RwLock<HashMap<i64, i64>>> = Lazy::new(|| RwLock::new(HashMap::new()));

/// 启动时把全量用户的版本号载入内存。
///
/// 必须在建库之后调用：否则老库里已经「下线过所有设备」的用户（版本号 > 0）
/// 在缓存未命中时会被当成 0，签发出立刻失效的 token。
pub async fn load_all() {
    let pool = db::get_db_pool().await;
    let rows: Vec<(i64, i64, i64)> =
        sqlx::query_as("SELECT id, token_version, jwt_version FROM user")
            .fetch_all(pool)
            .await
            .unwrap_or_default();
    match (TOKEN_VERSIONS.write(), JWT_VERSIONS.write()) {
        (Ok(mut tv), Ok(mut jv)) => {
            tv.clear();
            jv.clear();
            for (id, token_version, jwt_version) in rows {
                tv.insert(id, token_version);
                jv.insert(id, jwt_version);
            }
        }
        _ => error!("载入会话版本号失败: 锁被污染"),
    }
}

/// 用户的静态 API Token 吊销版本号；缓存未命中按 0（新建用户默认值）处理。
pub fn version_of(user_id: u64) -> i64 {
    TOKEN_VERSIONS
        .read()
        .map(|m| m.get(&(user_id as i64)).copied().unwrap_or(0))
        .unwrap_or(0)
}

/// 用户的面板 JWT 会话版本号；缓存未命中按 0 处理。
pub fn jwt_version_of(user_id: u64) -> i64 {
    JWT_VERSIONS
        .read()
        .map(|m| m.get(&(user_id as i64)).copied().unwrap_or(0))
        .unwrap_or(0)
}

/// 登出：只推高 JWT 会话版本号，不吊销静态 API Token。
///
/// 集群主控用静态 Token 轮询受控端，管理员在受控端点「退出登录」不应让
/// 这台节点在集群里变成「凭据失效」。
pub async fn bump_jwt(user_id: i64) -> Result<i64, sqlx::Error> {
    let version = bump_jwt_on(db::get_db_pool().await, user_id).await?;
    set_jwt(user_id, version);
    Ok(version)
}

/// 下线所有设备 / 改密 / 禁用账号：两个版本号一起 +1，吊销该用户名下所有凭据
/// （面板 JWT 与静态 API Token），返回新的 token_version。
pub async fn bump(user_id: i64) -> Result<i64, sqlx::Error> {
    let (token_version, jwt_version) = bump_on(db::get_db_pool().await, user_id).await?;
    set(user_id, token_version);
    set_jwt(user_id, jwt_version);
    Ok(token_version)
}

async fn bump_jwt_on(pool: &SqlitePool, user_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query("UPDATE user SET jwt_version = jwt_version + 1 WHERE id = ?")
        .bind(user_id)
        .execute(pool)
        .await?;
    sqlx::query_as("SELECT jwt_version FROM user WHERE id = ?")
        .bind(user_id)
        .fetch_one(pool)
        .await
        .map(|(v,)| v)
}

async fn bump_on(pool: &SqlitePool, user_id: i64) -> Result<(i64, i64), sqlx::Error> {
    sqlx::query(
        "UPDATE user SET token_version = token_version + 1, jwt_version = jwt_version + 1 WHERE id = ?",
    )
    .bind(user_id)
    .execute(pool)
    .await?;
    sqlx::query_as("SELECT token_version, jwt_version FROM user WHERE id = ?")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// 直接写入静态 Token 版本号缓存（新建用户 / 重建库后同步用）。
pub fn set(user_id: i64, version: i64) {
    if let Ok(mut m) = TOKEN_VERSIONS.write() {
        m.insert(user_id, version);
    }
}

/// 直接写入 JWT 会话版本号缓存。
pub fn set_jwt(user_id: i64, version: i64) {
    if let Ok(mut m) = JWT_VERSIONS.write() {
        m.insert(user_id, version);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn test_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query(
            "CREATE TABLE user (id INTEGER PRIMARY KEY, token_version INTEGER NOT NULL DEFAULT 0, jwt_version INTEGER NOT NULL DEFAULT 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO user (id) VALUES (1)")
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    #[tokio::test]
    async fn logout_only_bumps_jwt_version() {
        let pool = test_pool().await;
        assert_eq!(bump_jwt_on(&pool, 1).await.unwrap(), 1);
        let (tv, jv): (i64, i64) =
            sqlx::query_as("SELECT token_version, jwt_version FROM user WHERE id = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        // 静态 API Token 仍有效，面板 JWT 已失效
        assert_eq!(tv, 0);
        assert_eq!(jv, 1);

        let (tv, jv) = bump_on(&pool, 1).await.unwrap();
        assert_eq!((tv, jv), (1, 2));
    }

    #[test]
    fn version_caches_are_independent() {
        const UID: i64 = 987654321;
        set(UID, 3);
        set_jwt(UID, 5);
        assert_eq!(version_of(UID as u64), 3);
        assert_eq!(jwt_version_of(UID as u64), 5);
    }
}
