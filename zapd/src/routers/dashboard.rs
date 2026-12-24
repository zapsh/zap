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
//! GET /api/dashboard/sites?limit=6 —— 首页「我的站点」轻量列表（名字 / 状态 / 主域名 / 用量）。
//! GET /api/dashboard/customers?limit=6 —— 经销商首页「客户概览」轻量列表。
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
async fn count_scalar(pool: &sqlx::SqlitePool, sql: String, binds: &[i64]) -> i64 {
    let mut query = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql));
    for b in binds {
        query = query.bind(*b);
    }
    query.fetch_one(pool).await.unwrap_or(0)
}

/// 归属范围内的站点 / 域名 / 应用 / 证书计数
#[derive(Debug, Default)]
struct ScopeCounts {
    sites: i64,
    sites_running: i64,
    domains: i64,
    apps: i64,
    certs: i64,
    certs_expired: i64,
    certs_expiring: i64,
}

/// 归属范围内的各项计数。
///
/// 口径与列表页对齐：站点一律排除软删（`deleted = 0`），域名 / 应用要 JOIN 回站点
/// 再套同一条件，否则首页数字会比 `/site/list` 多。
/// 证书 `not_after` 是 unix 秒，0 = 尚未解析出有效期（列表页会自愈回填），一律排除，
/// 否则老库里一堆 0 值会被算成「1970 年就已过期」。
async fn scope_counts(pool: &sqlx::SqlitePool, scope: &Scope, now: i64) -> ScopeCounts {
    let site = scope.cond("s.user_id");
    let cert = scope.cond("c.user_id");
    let soon = now + EXPIRING_DAYS * DAY_SECONDS;
    let b = &scope.binds[..];
    ScopeCounts {
        sites: count_scalar(
            pool,
            format!("SELECT COUNT(*) FROM site s WHERE s.deleted = 0 AND {site}"),
            b,
        )
        .await,
        sites_running: count_scalar(
            pool,
            format!("SELECT COUNT(*) FROM site s WHERE s.deleted = 0 AND s.status = 1 AND {site}"),
            b,
        )
        .await,
        domains: count_scalar(
            pool,
            format!(
                "SELECT COUNT(*) FROM site_domain d \
                 JOIN site s ON s.id = d.site_id \
                 WHERE s.deleted = 0 AND {site}"
            ),
            b,
        )
        .await,
        apps: count_scalar(
            pool,
            format!(
                "SELECT COUNT(*) FROM site_apps a \
                 JOIN site s ON s.id = a.site_id \
                 WHERE s.deleted = 0 AND {site}"
            ),
            b,
        )
        .await,
        certs: count_scalar(
            pool,
            format!("SELECT COUNT(*) FROM ssl_cert c WHERE {cert}"),
            b,
        )
        .await,
        certs_expired: count_scalar(
            pool,
            format!(
                "SELECT COUNT(*) FROM ssl_cert c \
                 WHERE c.not_after > 0 AND c.not_after < {now} AND {cert}"
            ),
            b,
        )
        .await,
        certs_expiring: count_scalar(
            pool,
            format!(
                "SELECT COUNT(*) FROM ssl_cert c \
                 WHERE c.not_after > {now} AND c.not_after < {soon} AND {cert}"
            ),
            b,
        )
        .await,
    }
}

pub async fn counts(claims: ValidatedClaims) -> ZapJsonResult {
    let pool = get_db_pool().await;
    let me = claims.id as i64;
    let admin = is_admin(&claims);
    let reseller = is_reseller(&claims);
    let scope = site_scope(&claims).await;

    // 用户数量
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

    let now = chrono::Utc::now().timestamp();
    let sc = scope_counts(pool, &scope, now).await;

    // 数据库数量（按「用户名_」前缀归属）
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

    // 未读站内信：与顶栏铃铛同一口径（只按本人 uid，不套团队）
    let notices_unread = count_scalar(
        pool,
        "SELECT COUNT(*) FROM notice_message WHERE user_id = ? AND is_read = 0".to_string(),
        &[me],
    )
    .await;

    // 备份：backup_records.owner 存的是用户名字符串，不是 id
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
            "sites": sc.sites,
            "sites_running": sc.sites_running,
            "domains": sc.domains,
            "apps": sc.apps,
            "certs": sc.certs,
            "certs_expired": sc.certs_expired,
            "certs_expiring": sc.certs_expiring,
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

#[derive(Debug, Deserialize)]
pub struct SitesQuery {
    /// 返回条数，默认 6，上限 50
    #[serde(default = "default_site_limit")]
    pub limit: i64,
}

fn default_site_limit() -> i64 {
    6
}

/// 首页「我的站点」轻量列表。
///
/// 不复用 `/site/list`：那个接口没有分页，会把每个站点的域名、IP、vhost 档案、
/// 磁盘与流量采集等十来张子表全部加载出来，首页只要前几行的名字和状态。
/// 站点摘要行：id / 名称 / status / run_state / 主域名 / 本月流量 / 磁盘 / 创建时间
type SiteRow = (i64, String, i64, String, String, i64, i64, i64);

async fn site_rows(pool: &sqlx::SqlitePool, scope: &Scope, limit: i64) -> Vec<SiteRow> {
    let cond = scope.cond("s.user_id");
    let period = crate::zap::usage::period_now();
    let sql = format!(
        "SELECT s.id, s.name, s.status, COALESCE(s.run_state, ''), \
         COALESCE((SELECT d.domain FROM site_domain d WHERE d.site_id = s.id ORDER BY d.id LIMIT 1), ''), \
         CASE WHEN s.traffic_month = ? THEN COALESCE(s.traffic_month_bytes, 0) ELSE 0 END, \
         COALESCE(s.disk_used_bytes, 0), s.created_at \
         FROM site s WHERE s.deleted = 0 AND {cond} ORDER BY s.id DESC LIMIT ?"
    );
    let mut query = sqlx::query_as::<_, SiteRow>(sqlx::AssertSqlSafe(sql)).bind(&period);
    for b in &scope.binds {
        query = query.bind(*b);
    }
    query.bind(limit).fetch_all(pool).await.unwrap_or_default()
}

pub async fn sites(claims: ValidatedClaims, Query(q): Query<SitesQuery>) -> ZapJsonResult {
    let limit = q.limit.clamp(1, 50);
    let scope = site_scope(&claims).await;
    let pool = get_db_pool().await;
    let rows = site_rows(pool, &scope, limit).await;

    let items: Vec<_> = rows
        .iter()
        .map(
            |(id, name, status, run_state, domain, traffic, disk, created)| {
                json!({
                    "id": id,
                    "name": name,
                    "status": status,
                    // 老数据可能没有 run_state，前端按 status 兜底推导
                    "run_state": run_state,
                    "domain": domain,
                    "traffic_month_bytes": traffic,
                    "disk_used_bytes": disk,
                    "created_at": created,
                })
            },
        )
        .collect();
    Ok(Json(json!({
        "code": 0,
        "message": "OK",
        "data": { "items": items }
    })))
}

/// 按天合并的流量点：day / 字节 / 请求数
async fn traffic_rows(
    pool: &sqlx::SqlitePool,
    scope: &Scope,
    since: &str,
) -> Vec<(String, i64, i64)> {
    let cond = scope.cond("s.user_id");
    let sql = format!(
        "SELECT t.day, COALESCE(SUM(t.bytes), 0), COALESCE(SUM(t.requests), 0) \
         FROM site_traffic_daily t \
         JOIN site s ON s.id = t.site_id \
         WHERE s.deleted = 0 AND {cond} AND t.day >= ? \
         GROUP BY t.day ORDER BY t.day"
    );
    let mut query = sqlx::query_as::<_, (String, i64, i64)>(sqlx::AssertSqlSafe(sql));
    for b in &scope.binds {
        query = query.bind(*b);
    }
    // 范围参数在条件里，day 下界排在最后
    query.bind(since).fetch_all(pool).await.unwrap_or_default()
}

/// 归属范围内各站点按天流量合并（site_traffic_daily 由 access.log 增量解析写入）
pub async fn traffic(claims: ValidatedClaims, Query(q): Query<TrafficQuery>) -> ZapJsonResult {
    let days = q.days.clamp(1, 365);
    let since = (chrono::Local::now() - chrono::Duration::days(days - 1))
        .format("%Y%m%d")
        .to_string();
    let scope = site_scope(&claims).await;
    let pool = get_db_pool().await;
    let rows = traffic_rows(pool, &scope, &since).await;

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

#[derive(Debug, Deserialize)]
pub struct CustomersQuery {
    /// 返回条数，默认 6，上限 50
    #[serde(default = "default_customer_limit")]
    pub limit: i64,
}

fn default_customer_limit() -> i64 {
    6
}

/// 客户摘要行：id / 用户名 / 昵称 / status / 套餐名 / 磁盘 / 最后登录 / 创建时间
type CustomerRow = (i64, String, String, i64, String, i64, i64, i64);

/// 经销商首页「客户概览」的轻量查询。
///
/// 不复用 `/system/user/list`：那个接口没有分页，`SELECT *` 每行还要带上权限数组、
/// 套餐映射和该客户名下全部站点，首页只要 6 行的 5 个字段。
/// 归属口径与 `/dashboard/counts` 的客户数、客户管理页完全一致：都只按 `owner_id`
/// 收敛（成员账号同样算在内），所以卡片数字和这张表对得上。
async fn customer_rows(pool: &sqlx::SqlitePool, owner: i64, limit: i64) -> Vec<CustomerRow> {
    sqlx::query_as::<_, CustomerRow>(
        "SELECT u.id, u.username, COALESCE(u.nickname, ''), COALESCE(u.status, 0), \
         COALESCE(p.name, ''), COALESCE(u.disk_used_bytes, 0), \
         COALESCE(u.last_login_time, 0), COALESCE(u.created_at, 0) \
         FROM user u LEFT JOIN packages p ON p.id = u.package_id \
         WHERE u.owner_id = ? ORDER BY u.id DESC LIMIT ?",
    )
    .bind(owner)
    .bind(limit)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
}

/// 名下客户摘要（默认前 6 条，按创建顺序倒序）
pub async fn customers(claims: ValidatedClaims, Query(q): Query<CustomersQuery>) -> ZapJsonResult {
    let limit = q.limit.clamp(1, 50);
    let pool = get_db_pool().await;
    let rows = customer_rows(pool, claims.id as i64, limit).await;

    let items: Vec<_> = rows
        .iter()
        .map(
            |(id, username, nickname, status, package, disk, last_login, created)| {
                json!({
                    "id": id,
                    "username": username,
                    "nickname": nickname,
                    "status": status,
                    "package_name": package,
                    "disk_used_bytes": disk,
                    "last_login_time": last_login,
                    "created_at": created,
                })
            },
        )
        .collect();
    Ok(Json(json!({
        "code": 0,
        "message": "OK",
        "data": { "items": items }
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    /// 固定「当前时间」，让到期窗口可断言
    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 86400;

    /// 站长 uid=10，成员 uid=11，越权用户 uid=99；站点 3 已软删
    async fn fixture_pool() -> sqlx::SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for ddl in [
            "CREATE TABLE user (id INTEGER PRIMARY KEY, owner_id INTEGER DEFAULT 0, \
             user_kind INTEGER DEFAULT 0, username TEXT, nickname TEXT, status INTEGER DEFAULT 1, \
             package_id INTEGER DEFAULT 0, disk_used_bytes INTEGER DEFAULT 0, \
             last_login_time INTEGER DEFAULT 0, created_at INTEGER DEFAULT 0)",
            "CREATE TABLE packages (id INTEGER PRIMARY KEY, name TEXT)",
            "CREATE TABLE site (id INTEGER PRIMARY KEY, user_id INTEGER, name TEXT, status INTEGER, \
             deleted INTEGER DEFAULT 0, run_state TEXT, traffic_month_bytes INTEGER DEFAULT 0, \
             traffic_month TEXT DEFAULT '', disk_used_bytes INTEGER DEFAULT 0, \
             created_at INTEGER DEFAULT 0)",
            "CREATE TABLE site_domain (id INTEGER PRIMARY KEY, site_id INTEGER, domain TEXT)",
            "CREATE TABLE site_apps (id INTEGER PRIMARY KEY, site_id INTEGER)",
            "CREATE TABLE ssl_cert (id INTEGER PRIMARY KEY, user_id INTEGER, not_after INTEGER)",
            "CREATE TABLE site_traffic_daily (id INTEGER PRIMARY KEY, site_id INTEGER, day TEXT, \
             bytes INTEGER, requests INTEGER)",
        ] {
            sqlx::query(ddl).execute(&pool).await.unwrap();
        }
        // 证书到期样本：已过期 / 30 天内到期 / 有效 / 未解析出有效期
        let expired = NOW - DAY;
        let expiring = NOW + 10 * DAY;
        let valid = NOW + 365 * DAY;
        let unparsed = 0;
        let rows: Vec<String> = vec![
            // 10 站长本人 / 11 其成员 / 12·13 其客户 / 99 越权（不挂任何人名下）
            "INSERT INTO user (id, owner_id, user_kind, username, nickname, status, package_id, \
             disk_used_bytes, last_login_time, created_at) VALUES \
             (10, 0, 0, 'owner', '站长', 1, 1, 10, 10, 8), \
             (11, 10, 1, 'member', '成员', 1, 1, 100, 1000, 6), \
             (12, 10, 0, 'cust-b', '客户B', 1, 2, 200, 2000, 7), \
             (13, 10, 0, 'cust-c', NULL, -1, 0, NULL, NULL, 9), \
             (99, 0, 0, 'other', '路人', 1, 0, 0, 0, 1)"
                .to_string(),
            "INSERT INTO packages (id, name) VALUES (1, '基础版'), (2, '进阶版')".to_string(),
            "INSERT INTO site (id, user_id, name, status, deleted, run_state, traffic_month_bytes, disk_used_bytes, created_at) \
             VALUES (1, 10, 'a.com', 1, 0, 'running', 100, 1000, 5), \
                    (2, 11, 'b.com', 0, 0, 'stopped', 50, 500, 4), \
                    (3, 10, 'c.com', 1, 1, 'running', 9, 9, 3), \
                    (4, 99, 'd.com', 1, 0, 'running', 9, 9, 2)"
                .to_string(),
            "INSERT INTO site_domain (id, site_id, domain) VALUES (1, 1, 'a.com'), (2, 1, 'www.a.com'), \
             (3, 2, 'b.com'), (4, 3, 'c.com'), (5, 4, 'd.com')"
                .to_string(),
            "INSERT INTO site_apps (id, site_id) VALUES (1, 1), (2, 1), (3, 2), (4, 4)".to_string(),
            // 1 站长已过期 / 2 站长将到期 / 3 站长仍有效 / 4 未解析 / 5 成员已过期 / 6 越权已过期
            format!(
                "INSERT INTO ssl_cert (id, user_id, not_after) VALUES \
                 (1, 10, {expired}), (2, 10, {expiring}), (3, 10, {valid}), \
                 (4, 10, {unparsed}), (5, 11, {expired}), (6, 99, {expired})"
            ),
            "INSERT INTO site_traffic_daily (id, site_id, day, bytes, requests) VALUES \
             (1, 1, '20260110', 1000, 10), (2, 2, '20260110', 500, 5), \
             (3, 4, '20260110', 7, 7), (4, 1, '20260109', 10, 1), \
             (5, 3, '20260110', 100, 100)"
                .to_string(),
        ];
        for row in rows {
            sqlx::query(sqlx::AssertSqlSafe(row))
                .execute(&pool)
                .await
                .unwrap();
        }
        pool
    }

    /// 与 site::group_scope_cond 同形：站长 + 名下成员可见
    fn group_scope() -> Scope {
        Scope {
            tpl: "({c} = ? OR {c} IN (SELECT id FROM user WHERE user_kind = ? AND owner_id = ?))"
                .to_string(),
            binds: vec![10, 1, 10],
        }
    }

    fn admin_scope() -> Scope {
        Scope {
            tpl: "1=1".to_string(),
            binds: vec![],
        }
    }

    #[tokio::test]
    async fn scope_counts_match_list_page_semantics() {
        let pool = fixture_pool().await;
        let sc = scope_counts(&pool, &group_scope(), NOW).await;
        assert_eq!(sc.sites, 2, "软删站点与越权站点都不该计入");
        assert_eq!(sc.sites_running, 1);
        assert_eq!(sc.domains, 3, "域名要 JOIN 回站点再套范围");
        assert_eq!(sc.apps, 3);
        assert_eq!(sc.certs, 5);
        assert_eq!(
            sc.certs_expired, 2,
            "not_after = 0 是未解析，不是 1970 年就过期"
        );
        assert_eq!(sc.certs_expiring, 1);
    }

    #[tokio::test]
    async fn admin_scope_sees_all_but_deleted() {
        let pool = fixture_pool().await;
        let sc = scope_counts(&pool, &admin_scope(), NOW).await;
        assert_eq!(sc.sites, 3);
        assert_eq!(sc.certs, 6);
        assert_eq!(sc.certs_expired, 3);
    }

    #[tokio::test]
    async fn traffic_merges_in_scope_sites_by_day() {
        let pool = fixture_pool().await;
        let rows = traffic_rows(&pool, &group_scope(), "20260101").await;
        // 越权站点 4 与软删站点 3 的量都不该并进来
        assert_eq!(
            rows,
            vec![
                ("20260109".to_string(), 10, 1),
                ("20260110".to_string(), 1500, 15)
            ]
        );
    }

    #[tokio::test]
    async fn site_rows_take_newest_first_with_primary_domain() {
        let pool = fixture_pool().await;
        let rows = site_rows(&pool, &group_scope(), 6).await;
        let ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![2, 1]);
        assert_eq!(rows[0].4, "b.com");
        // 主域名取最早绑定的一条，不是第二个 www.
        assert_eq!(rows[1].4, "a.com");
    }

    #[tokio::test]
    async fn customer_rows_scope_by_owner_and_normalize_nulls() {
        let pool = fixture_pool().await;
        let rows = customer_rows(&pool, 10, 6).await;
        // 与 /dashboard/counts 的客户数同口径：成员同样算名下，按 id 倒序
        let ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
        assert_eq!(ids, vec![13, 12, 11]);
        // NULL 昵称 / 未绑套餐 / 未采集磁盘与登录时间都归一成空值，前端不必再判 null
        assert_eq!(
            rows[0],
            (
                13,
                "cust-c".to_string(),
                String::new(),
                -1,
                String::new(),
                0,
                0,
                9
            )
        );
        assert_eq!(rows[1].4, "进阶版");
        // limit 生效，且别人的客户不会串进来
        assert_eq!(customer_rows(&pool, 10, 2).await.len(), 2);
        assert!(customer_rows(&pool, 99, 6).await.is_empty());
    }
}
