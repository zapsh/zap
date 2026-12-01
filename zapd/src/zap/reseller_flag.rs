// SPDX-License-Identifier: AGPL-3.0-only
//! 客户管理（多租户）功能开关：是否启用「经销商 / 客户 / 套餐 / 群发通知」这一整套。
//!
//! 绝大多数实例是一个人管自己的站，用不上这套，但侧栏的「客户管理」一直在。
//!
//! 取值规则与集群开关同构（见 [`crate::zap::cluster_flag`]），三态而不是一个 bool：
//!
//! - **没设置过**（conf 里没有 `reseller_enabled`）：库里有管理员之外的独立账号就算开。
//!   全新安装只有 admin，开箱即关；建过客户的老库升级后入口不变。
//! - **设置过**（`"1"` / `"0"`）：以显式值为准，此后不再跟随账号数量。否则「删完最后
//!   一个客户，管理入口跟着消失」，人已经进不去页面，再想开回来没地方点。
//!
//! 只影响可见性、不删数据，打开就回来。接口不设守卫——`/system/user/*` 与「个人中心 →
//! 团队成员」共用，按开关拒了会连带打断成员子账号管理；入口摘掉后动态路由也不注册，
//! 手敲 URL 落 404，够用了。

use sqlx::Row;

/// conf 键名。删掉这个键 = 回到「自动判定」。
const K_RESELLER_ENABLED: &str = "reseller_enabled";

const REMARK: &str =
    "客户管理（多租户）功能总开关：1 开启，0 关闭，删除该键则按是否已有客户账号自动判定";

/// 把存下来的字符串解释成三态，只认 `"0"` / `"1"`。
/// 脏值（缺键、空串、手改过）一律 `None` = 未设置，退回自动判定；当成「关闭」的话，
/// 一行写坏的配置就会神秘地摘掉整个功能，页面上还看不出原因。
fn parse_value(raw: Option<&str>) -> Option<bool> {
    match raw.unwrap_or_default().trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// 管理员显式设置过的值；`None` = 没设置过。
fn explicit() -> Option<bool> {
    parse_value(crate::zap::server_env::conf_get(K_RESELLER_ENABLED).as_deref())
}

/// 管理员之外的独立账号数（客户 + 经销商），含已停用的。
///
/// 口径同「客户管理」列表：`user_kind = 0` 才算独立账号（成员子账号归团队成员管）；
/// 角色串含 `admin` 的算站长自己，个人实例常再建一个管理员账号，不该把功能位顶开；
/// 停用的客户仍占着套餐与站点归属，所以也算。
/// 查不到按 0：只影响自动判定的默认档，显式设置过就不看这个数。
async fn tenant_count() -> i64 {
    let Some(pool) = crate::db::get_db_pool_opt().await else {
        return 0;
    };
    sqlx::query(
        "SELECT COUNT(*) AS cnt FROM user \
         WHERE user_kind = 0 AND (roles IS NULL OR roles NOT LIKE '%admin%')",
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .and_then(|row| row.try_get::<i64, _>("cnt").ok())
    .unwrap_or(0)
}

/// 生效值：显式设置优先，否则「有客户账号即开」。抽成纯函数便于把三态逻辑讲清楚并单测。
fn effective(explicit: Option<bool>, tenant_count: i64) -> bool {
    explicit.unwrap_or(tenant_count > 0)
}

/// 客户管理功能当前是否启用（菜单门禁 `zap::feature` 走这里）。
pub async fn is_enabled() -> bool {
    match explicit() {
        // 显式设置过就不必再查用户表
        Some(v) => v,
        None => tenant_count().await > 0,
    }
}

/// 写入显式值。此后不再跟随账号数量（见模块文档）。
pub fn set_enabled(enabled: bool) {
    crate::zap::server_env::conf_set(K_RESELLER_ENABLED, if enabled { "1" } else { "0" }, REMARK);
}

/// 供接口返回的状态：生效值 + 是否人工设定 + 现有客户账号数。
/// 账号数给确认提示用：关掉前让管理员看见「还挂着 12 个客户账号」。
pub async fn status() -> (bool, bool, i64) {
    let explicit = explicit();
    let count = tenant_count().await;
    (effective(explicit, count), explicit.is_some(), count)
}

/// 给菜单门禁的探测：恒为 `Some`，这个开关不依赖宿主机装了什么，不存在「本轮没探到」。
pub async fn probe() -> Option<bool> {
    Some(is_enabled().await)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 键名是持久化契约：改名等于把所有实例的开关静默重置成「自动」，所以钉在这里。
    #[test]
    fn setting_key_is_stable() {
        assert_eq!(K_RESELLER_ENABLED, "reseller_enabled");
    }

    /// 显式值压过账号数：关掉后哪怕还有客户也保持关闭（否则关不掉），
    /// 打开后哪怕客户清零也保持打开（否则删完最后一个客户就进不去设置页拨回来）。
    #[test]
    fn explicit_value_wins_over_tenant_count() {
        assert!(!effective(Some(false), 12));
        assert!(effective(Some(true), 0));
    }

    /// 未设置时按账号数判定：个人实例只有 admin，开箱即关。
    #[test]
    fn unset_follows_tenant_count() {
        assert!(!effective(None, 0));
        assert!(effective(None, 1));
    }

    /// 脏值退回自动判定，不解释成「关闭」。
    #[test]
    fn parse_only_accepts_zero_and_one() {
        assert_eq!(parse_value(Some("1")), Some(true));
        assert_eq!(parse_value(Some("0")), Some(false));
        assert_eq!(parse_value(Some(" 1 ")), Some(true));
        assert_eq!(parse_value(None), None);
        // conf_get 会滤掉空串，但这里也要能自己判空
        assert_eq!(parse_value(Some("")), None);
        assert_eq!(parse_value(Some("yes")), None);
        // 脏值 + 有客户 → 仍然开着，不会因为一行写坏的配置把功能判死
        assert!(effective(parse_value(Some("yes")), 3));
    }
}
