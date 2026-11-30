// SPDX-License-Identifier: AGPL-3.0-only
//! 仪表盘统计与走势数据源。
//!
//! GET /api/dashboard/counts —— 一次返回首页全部计数，按当前角色可见范围统计：
//! - 用户数量：admin → 全部客户账号；reseller → 名下客户；普通用户 → 0（不展示该卡片）
//! - 站点 / 域名 / 应用 / 证书：admin → 全部；reseller → 自己 + 名下客户；
//!   普通用户 → 归属组共享可见。口径与 /site/list、/ssl/cert/list 完全一致
//!   （同一套 `group_scope_cond`），首页数字与列表页对得上。
//! - 数据库数量：MySQL / MariaDB 中「用户名_」前缀的库（admin 统计全部非系统库）
//! - 备份 / 未读站内信：只按本人归属，与团队无关
//!
//! GET /api/dashboard/traffic?days=30 —— 归属范围内各站点按天流量合并，供首页走势图。
//!
//! 所有计数「取不到就按 0」：首页是聚合视图，任一子统计失败都不该让整页报错。

use axum::Json;
use axum::extract::Query;
use serde::Deserialize;
use serde_json::json;

use crate::db::get_db_pool;
use crate::zap::ZapJsonResult;
use crate::zap::jwt::{ValidatedClaims, is_admin, is_reseller};

/// 证书「即将到期」阈值（天）：与 Let's Encrypt 的 30 天续期窗口一致
const EXPIRING_DAYS: i64 = 30;
const DAY_SECONDS: i64 = 86400;

/// 站点归属列的可见范围模板：`{c}` 换成实际列名，`binds` 是固定顺序的参数
struct Scope {
    tpl: String,
    binds: Vec<i64>,
}

impl Scope {
    fn cond(&self, col: &str) -> String {
        self.tpl.replace("{c}", col)
    }
}

/// 站点 / 域名 / 应用 / 证书共用一套归属范围（都挂在 user_id 上）
async fn site_scope(claims: &ValidatedClaims) -> Scope {
    let me = claims.id as i64;
    if is_admin(claims) {
        Scope {
            tpl: "1=1".to_string(),
            binds: vec![],
        }
    } else if is_reseller(claims) {
        Scope {
            tpl: "({c} = ? OR {c} IN (SELECT id FROM user WHERE owner_id = ?))".to_string(),
            binds: vec![me, me],
        }
    } else {
        let gid = crate::routers::site::group_id_of(me).await;
        Scope {
            tpl: crate::routers::site::group_scope_cond("{c}"),
            binds: vec![gid, crate::routers::user::USER_KIND_MEMBER as i64, gid],
        }
    }
}

/// 条件计数。SQL 由服务端拼接、参数全部走绑定，老库缺列等异常按 0 返回
async fn count_scalar(sql: String, binds: &[i64]) -> i64 {
    let pool = get_db_pool().await;
    let mut query = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql));
    for b in binds {
        query = query.bind(*b);
    }
    query.fetch_one(pool).await.unwrap_or(0)
}

pub async fn counts(claims: ValidatedClaims) -> ZapJsonResult {
    let pool = get_db_pool().await;
    let me = claims.id as i64;
    let admin = is_admin(&claims);
    let reseller = is_reseller(&claims);
    let scope = site_scope(&claims).await;
    let site_cond = scope.cond("s.user_id");
    let cert_cond = scope.cond("c.user_id");

    // ── 用户数量 ────────────────────────────────────────────
    let users: i64 = if admin {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM user WHERE (',' || COALESCE(roles,'') || ',') LIKE '%,user,%'",
        )
        .fetch_one(pool)
        .await
        .unwrap_or(0)
    } else if reseller {
        sqlx::query_scalar("SELECT COUNT(*) FROM user WHERE owner_id = ?")
            .bind(me)
            .fetch_one(pool)
            .await
            .unwrap_or(0)
    } else {
        0
    };

    // ── 站点 / 域名 / 应用（软删站点不计，与 /site/list 同口径）──
    let sites = count_scalar(
        format!("SELECT COUNT(*) FROM site s WHERE s.deleted = 0 AND {site_cond}"),
        &scope.binds,
    )
    .await;
    let sites_running = count_scalar(
        format!("SELECT COUNT(*) FROM site s WHERE s.deleted = 0 AND s.status = 1 AND {site_cond}"),
        &scope.binds,
    )
    .await;
    let domains = count_scalar(
        format!(
            "SELECT COUNT(*) FROM site_domain d \
             JOIN site s ON s.id = d.site_id \
             WHERE s.deleted = 0 AND {site_cond}"
        ),
        &scope.binds,
    )
    .await;
    let apps = count_scalar(
        format!(
            "SELECT COUNT(*) FROM site_apps a \
             JOIN site s ON s.id = a.site_id \
             WHERE s.deleted = 0 AND {site_cond}"
        ),
        &scope.binds,
    )
    .await;

    // ── 证书到期风险 ────────────────────────────────────────
    // not_after 是 unix 秒；0 = 尚未解析出有效期（列表页会自愈回填），统计时一律排除，
    // 否则老库里一堆 0 值会被算成「1970 年就已过期」。
    let now = chrono::Utc::now().timestamp();
    let warn_before = now + EXPIRING_DAYS * DAY_SECONDS;
    let certs = count_scalar(
        format!("SELECT COUNT(*) FROM ssl_cert c WHERE {cert_cond}"),
        &scope.binds,
    )
    .await;
    let certs_expired = count_scalar(
        format!(
            "SELECT COUNT(*) FROM ssl_cert c WHERE c.not_after > 0 AND c.not_after < {now} AND {cert_cond}"
        ),
        &scope.binds,
    )
    .await;
    let certs_expiring = count_scalar(
        format!(
            "SELECT COUNT(*) FROM ssl_cert c \
             WHERE c.not_after > {now} AND c.not_after < {warn_before} AND {cert_cond}"
        ),
        &scope.binds,
    )
    .await;

    // ── 数据库数量（按「用户名_」前缀归属）────────────────────
    let databases: i64 = if admin {
        crate::routers::database::count_schemas(&[]).await
    } else {
        // reseller：自己 + 名下客户；普通用户：自己
        let names: Vec<String> = if reseller {
            let mut v: Vec<String> =
                sqlx::query_scalar("SELECT username FROM user WHERE id = ? OR owner_id = ?")
                    .bind(me)
                    .bind(me)
                    .fetch_all(pool)
                    .await
                    .unwrap_or_default();
            v.sort_unstable();
            v.dedup();
            v
        } else {
            sqlx::query_scalar("SELECT username FROM user WHERE id = ?")
                .bind(me)
                .fetch_all(pool)
                .await
                .unwrap_or_default()
        };
        let prefixes: Vec<String> = names
            .iter()
            .map(|n| crate::routers::database::schema_prefix_of(n))
            .collect();
        crate::routers::database::count_schemas(&prefixes).await
    };

    // ── 未读站内信：与顶栏铃铛同一口径（只按本人 uid，不套团队）──
    let notices_unread = count_scalar(
        "SELECT COUNT(*) FROM notice_message WHERE user_id = ? AND is_read = 0".to_string(),
        &[me],
    )
    .await;

    // ── 备份：backup_records.owner 存的是用户名字符串，不是 id ──
    let owner = claims.sub.as_str();
    let backups: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM backup_records WHERE owner = ? AND status = 1")
            .bind(owner)
            .fetch_one(pool)
            .await
            .unwrap_or(0);
    // 最近一条（含失败 / 进行中）：status 1 = 成功，-1 = 失败，0 = 进行中
    let last: Option<(i64, i64)> = sqlx::query_as(
        "SELECT status, COALESCE(created_at, 0) FROM backup_records \
         WHERE owner = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(owner)
    .fetch_optional(pool)
    .await
    .unwrap_or(None);
    let (backup_last_status, backup_last_at) = last.unwrap_or((0, 0));

    Ok(Json(json!({
        "code": 0,
        "message": "OK",
        "data": {
            "users": users,
            "sites": sites,
            "sites_running": sites_running,
            "domains": domains,
            "apps": apps,
            "certs": certs,
            "certs_expired": certs_expired,
            "certs_expiring": certs_expiring,
            "databases": databases,
            "notices_unread": notices_unread,
            "backups": backups,
            "backup_last_at": backup_last_at,
            "backup_last_status": backup_last_status,
        }
    })))
}

#[derive(Debug, Deserialize)]
pub struct TrafficQuery {
    /// 回看天数，默认 30，上限 365
    #[serde(default = "default_traffic_days")]
    pub days: i64,
}

fn default_traffic_days() -> i64 {
    30
}

/// 归属范围内各站点按天流量合并（site_traffic_daily 由 access.log 增量解析写入）
pub async fn traffic(claims: ValidatedClaims, Query(q): Query<TrafficQuery>) -> ZapJsonResult {
    let days = q.days.clamp(1, 365);
    let since = (chrono::Local::now() - chrono::Duration::days(days - 1))
        .format("%Y%m%d")
        .to_string();
    let scope = site_scope(&claims).await;
    let cond = scope.cond("s.user_id");
    let sql = format!(
        "SELECT t.day, COALESCE(SUM(t.bytes), 0), COALESCE(SUM(t.requests), 0) \
         FROM site_traffic_daily t \
         JOIN site s ON s.id = t.site_id \
         WHERE s.deleted = 0 AND {cond} AND t.day >= ? \
         GROUP BY t.day ORDER BY t.day"
    );
    let pool = get_db_pool().await;
    let mut query = sqlx::query_as::<_, (String, i64, i64)>(sqlx::AssertSqlSafe(sql));
    for b in &scope.binds {
        query = query.bind(*b);
    }
    // 范围参数在条件里，day 下界排在最后
    let rows = query.bind(since).fetch_all(pool).await.unwrap_or_default();

    let points: Vec<_> = rows
        .iter()
        .map(|(day, bytes, requests)| json!({ "day": day, "bytes": bytes, "requests": requests }))
        .collect();
    Ok(Json(json!({
        "code": 0,
        "message": "OK",
        "data": { "days": days, "points": points }
    })))
}
