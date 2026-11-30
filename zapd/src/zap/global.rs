// SPDX-License-Identifier: AGPL-3.0-only
//! `global_settings` 表的统一 KV 读写。
//!
//! 备份调度、证书续期、备份策略原先各写一份 `gs_get` / `gs_set`，SQL 与吞错方式
//! 一字不差地重复三遍。策略键缺省视为空串（调用方各自兜默认值）；写失败记 warn，
//! 因为这些都是后台策略值，不值得为此中断用户的备份或续期流程。

use tracing::warn;

/// 读一个策略键；查询失败 / 不存在都返回空串。
pub async fn gs_get(key: &str) -> String {
    let pool = crate::db::get_db_pool().await;
    sqlx::query_as::<_, (String,)>("SELECT value FROM global_settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|r| r.0)
        .unwrap_or_default()
}

/// 读整数策略键；缺省 / 非法回退 `default`，并夹到非负。
pub async fn gs_i64(key: &str, default: i64) -> i64 {
    gs_get(key)
        .await
        .trim()
        .parse::<i64>()
        .unwrap_or(default)
        .max(0)
}

/// 写一个策略键（upsert）。失败只记 warn，不中断调用方流程。
pub async fn gs_set(key: &str, value: &str) {
    let pool = crate::db::get_db_pool().await;
    if let Err(e) = sqlx::query(
        "INSERT INTO global_settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await
    {
        warn!("写 global_settings[{key}] 失败: {e}");
    }
}
