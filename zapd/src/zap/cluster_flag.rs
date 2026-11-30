// SPDX-License-Identifier: AGPL-3.0-only
//! 集群功能开关：面板是否启用「纳管其它 ZAP 实例」这一整套能力。
//!
//! 为什么要这个开关：绝大多数实例只管一台服务器，压根不会去纳管第二台节点，
//! 但侧栏的「集群」（监控大屏 / 节点管理）、首页的节点概览卡、顶栏的节点视图
//! 切换器，以及每 15s 的节点采集与每分钟的节点告警巡检都一直在。对单机的用户
//! 来说，这些既占地方又白跑。
//!
//! ## 取值规则
//!
//! - **没手动设置过**（conf 里没有 `cluster_enabled`）：按实例自身情况自动判定——
//!   `nodes` 表里有节点就算开、一个都没有就算关。老用户升级后行为不变（配过节点的
//!   照样看得见），从没碰过集群的实例则直接得到干净的侧栏；
//! - **设置过**（`"1"` / `"0"`）：以显式值为准，此后不再跟随节点数量。
//!   否则会出现「删完最后一个节点，整个集群入口跟着消失」——那时候人已经进不去
//!   页面，再想开回来就没地方点了。
//!
//! 开关只影响**可见性与运行**，不删任何数据：关掉再打开，节点配置、
//! 历史监控曲线、告警事件都还在原处。
//!
//! ## 为什么存 server_env conf 而不是 global_settings
//!
//! 这个值要在**每个集群接口的守卫**里读一次。`global_settings` 是 SQLite，
//! 每次读都发一条查询；`server_env` 走内存 + mtime 失效，同步返回。
//! 另外集群的其它参数（`node_alert_cpu` 等阈值）本来就存在这里，
//! 同类配置放一处，排查时不必跨两张表找。

use sqlx::Row;

/// conf 键名。删掉这个键 = 回到「自动判定」。
const K_CLUSTER_ENABLED: &str = "cluster_enabled";

const REMARK: &str = "集群功能总开关：1 开启，0 关闭，删除该键则按是否已纳管节点自动判定";

/// 把存下来的字符串解释成三态：只认 `"0"` / `"1"`。
///
/// 脏值（键不存在、空串、被人手改过）一律返回 `None` = 未设置，退回自动判定；
/// 不能把它当成「关闭」——那会让一个写坏的配置神秘地摘掉整个功能，
/// 而页面上又完全看不出原因。
fn parse_value(raw: Option<&str>) -> Option<bool> {
    match raw.unwrap_or_default().trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// 管理员显式设置过的值；`None` = 没设置过。
fn explicit() -> Option<bool> {
    parse_value(crate::zap::server_env::conf_get(K_CLUSTER_ENABLED).as_deref())
}

/// `nodes` 表里配了几个节点（含被停用的）。
///
/// 查不到按 0 处理：这只影响自动判定的默认档，显式设置过之后根本不看这个数。
async fn node_count() -> i64 {
    let Some(pool) = crate::db::get_db_pool_opt().await else {
        return 0;
    };
    sqlx::query("SELECT COUNT(*) AS cnt FROM nodes")
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .and_then(|row| row.try_get::<i64, _>("cnt").ok())
        .unwrap_or(0)
}

/// 生效值：显式设置优先，否则「有节点即开」。抽成纯函数便于把三态逻辑讲清楚并单测。
fn effective(explicit: Option<bool>, node_count: i64) -> bool {
    explicit.unwrap_or(node_count > 0)
}

/// 集群功能当前是否启用。
///
/// 菜单门禁（`zap::feature`）、接口守卫、后台任务都走这一个函数，
/// 三处判断不会各写一套语义而对不上。
pub async fn is_enabled() -> bool {
    match explicit() {
        // 显式设置过就不必再查节点表，守卫因此能在不碰数据库的情况下放行/拒绝
        Some(v) => v,
        None => node_count().await > 0,
    }
}

/// 写入显式值。此后不再跟随节点数量（见模块文档）。
pub fn set_enabled(enabled: bool) {
    crate::zap::server_env::conf_set(K_CLUSTER_ENABLED, if enabled { "1" } else { "0" }, REMARK);
}

/// 供接口返回的状态：生效值 + 是否人工设定 + 现有节点数。
///
/// 节点数给提示文案用：在「还挂着 3 个节点」时关掉开关，管理员应该看得见这个数字，
/// 才知道关掉之后有多少台机器的监控会停。
pub async fn status() -> (bool, bool, i64) {
    let explicit = explicit();
    let count = node_count().await;
    (effective(explicit, count), explicit.is_some(), count)
}

/// 给菜单门禁的探测：恒为 `Some`——这个开关不依赖宿主机装了什么，
/// 读不到节点数量时也只是判成「关闭」，不存在「本轮没探到」。
pub async fn probe() -> Option<bool> {
    Some(is_enabled().await)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 键名是持久化契约的一部分：改名字等于把所有实例的开关静默重置成「自动」，
    /// 所以钉在这里，改动会被这条测试挡一下。
    #[test]
    fn setting_key_is_stable() {
        assert_eq!(K_CLUSTER_ENABLED, "cluster_enabled");
    }

    /// 显式值必须压过节点数：关掉之后哪怕还有节点也保持关闭（否则关不掉），
    /// 打开之后哪怕节点清零也保持关闭以外的行为——即保持打开（否则删完最后一个
    /// 节点，人就再也进不去设置页把开关拨回来）。
    #[test]
    fn explicit_value_wins_over_node_count() {
        assert!(!effective(Some(false), 5));
        assert!(effective(Some(true), 0));
    }

    /// 未设置时的自动判定：有节点才开。老集群实例升级后行为不变，
    /// 单机实例则一上来就没有集群入口。
    #[test]
    fn unset_follows_node_count() {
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
        // 脏值 + 有节点 → 仍然开着，不会因为一行写坏的配置把功能判死
        assert!(effective(parse_value(Some("yes")), 2));
    }
}
