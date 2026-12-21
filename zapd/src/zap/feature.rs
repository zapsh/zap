// SPDX-License-Identifier: AGPL-3.0-only
//! 能力门禁（feature gate）：一条菜单能不能出现，取决于宿主机装了什么、管理员开了什么。
//!
//! 菜单的**结构**（路径、标题、授权，存 `menus` 表，支持线上热改）和**可见性**
//! （`menus.feature`，空串常显，填了则由本模块判定，不可用就连子树一起消失，
//! 见 `build_menu_tree`）分开管。两者与 `hidden` 是 AND 关系，别混用：
//! `hidden` 是单条菜单的人工开关，`feature` 是整组能力的开关——没装的
//! （docker / mysql）或没启的（cluster / reseller）。
//!
//! 探测要连 Docker daemon，不能挂在每次菜单请求上，所以进程内缓存 + TTL；
//! 装包、卸载、改开关都是低频动作，由调用方显式 `invalidate` 收口。
//!
//! 缓存另有一层 **stale-while-error**：exec 明确回答「没装」要立刻生效（卸载得能被
//! 感知），但「连不上 exec / 超时」不代表能力消失（zapexec 重启就会碰上），此时沿用
//! 上次结论并缩短缓存，免得入口跟着抖动闪没、也免得恢复后迟迟不收敛。没有历史可沿用
//! 才 fail-closed。

use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};

use zap_crypto;
use zap_proto::Request;

use crate::zapexec;

/// 探测成功结果的有效期：装包 / 卸载是分钟级的动作，60s 足够感知。
const CACHE_TTL: Duration = Duration::from_secs(60);

/// 「这一轮没探到」时的有效期：值是沿用旧快照来的，缓存太久会拖慢 exec 恢复后的收敛。
const DEGRADED_TTL: Duration = Duration::from_secs(10);

/// 单次探测超时：daemon 卡住时不能把登录、菜单请求一起拖死。
const DETECT_TIMEOUT: Duration = Duration::from_secs(5);

/// 容器管理（`/docker`）：宿主机装了 Docker 才给入口。
pub const FEATURE_DOCKER: &str = "docker";

/// 数据库管理（`/database`）：装了 MySQL/MariaDB **且** 配好面板用的 `zapadm` 凭据。
/// 只装引擎没配凭据时，数据库页既打不开也建不了库——这种「装了但没配好」和没装一样
/// 不给入口，否则用户点进去满屏报错，还以为面板坏了。
pub const FEATURE_MYSQL: &str = "mysql";

/// 集群（`/cluster`）：管理员在「Zap 设置 → 功能开关」里启用才给入口。
/// 与 docker / mysql 不同，这里读的是设置值而非宿主机装了什么
/// （见 [`crate::zap::cluster_flag`]）。走 feature 机制而不是前端 `v-if`，是为了让
/// 动态路由跟着消失——菜单是路由的唯一来源，只藏侧栏的话手敲 URL 还是进得去。
pub const FEATURE_CLUSTER: &str = "cluster";

/// 客户管理（`/reseller/users`）：经销商 / 客户 / 套餐 / 群发通知这一整片，
/// 判定同样走设置而非宿主机装了什么（见 [`crate::zap::reseller_flag`]），机制同 cluster。
pub const FEATURE_RESELLER: &str = "reseller";

/// 全部已实现的能力。菜单管理页的「能力门禁」下拉据此出选项，新增能力不必改前端。
pub const ALL: &[&str] = &[
    FEATURE_DOCKER,
    FEATURE_MYSQL,
    FEATURE_CLUSTER,
    FEATURE_RESELLER,
];

type FeatureMap = HashMap<String, bool>;

/// 探测结果：`None` = **链路不通**（exec 没起 / IPC 失败 / 超时），不是「没装」。
/// 两者必须分开，否则 Docker 入口会随 zapexec 重启闪没。
type ProbeResult = Option<bool>;

/// 一轮结果的快照。
struct Snapshot {
    at: Instant,
    map: FeatureMap,
    /// 本轮至少有一项是沿用旧值兜来的 → 缓存时间打折。
    degraded: bool,
}

impl Snapshot {
    fn ttl(&self) -> Duration {
        if self.degraded {
            DEGRADED_TTL
        } else {
            CACHE_TTL
        }
    }
}

static CACHE: OnceLock<RwLock<Option<Snapshot>>> = OnceLock::new();

fn cache_slot() -> &'static RwLock<Option<Snapshot>> {
    CACHE.get_or_init(|| RwLock::new(None))
}

/// 该能力当前是否可用。`feature` 为空串一律放行（绝大多数菜单没有门禁）。
pub async fn available(feature: &str) -> bool {
    let feature = feature.trim();
    if feature.is_empty() {
        return true;
    }
    // 未知 feature 放行：写错 key 的后果应该是「多显示一个入口」，
    // 而不是「功能消失且查不出原因」。
    snapshot().await.get(feature).copied().unwrap_or(true)
}

/// 能力清单 + 当前可用性，给菜单管理页的下拉用：带着可用性，管理员才看得见
/// 「这项现在不可用」，否则配完只会困惑侧栏为什么没有。
pub async fn catalog() -> Vec<(String, bool)> {
    let snap = snapshot().await;
    ALL.iter()
        .map(|k| (k.to_string(), snap.get(*k).copied().unwrap_or(true)))
        .collect()
}

/// 能力变更后立即失效全部缓存，下次请求菜单就重探，不等 TTL。
pub fn invalidate_all() {
    if let Ok(mut guard) = cache_slot().write() {
        *guard = None;
    }
}

/// 只失效某一个能力。
pub fn invalidate(feature: &str) {
    if let Ok(mut guard) = cache_slot().write()
        && let Some(s) = guard.as_mut()
        && s.map.remove(feature.trim()).is_some()
    {
        // 抠掉一项就当作整体过期：留着半张 map 会让 `available` 对这个未知 key
        // fail-open 返回 true，然后在 TTL 内一直错下去。能力只有三项，重探成本可忽略。
        s.at = Instant::now() - s.ttl();
    }
}

async fn snapshot() -> FeatureMap {
    if let Ok(guard) = cache_slot().read()
        && let Some(s) = guard.as_ref()
        && s.at.elapsed() < s.ttl()
    {
        return s.map.clone();
    }
    refresh().await
}

/// 上一份快照（可能已过期）：拿它是为了在探不到时兜底，而不是为了跳过探测。
fn previous_map() -> Option<FeatureMap> {
    cache_slot().read().ok()?.as_ref().map(|s| s.map.clone())
}

async fn refresh() -> FeatureMap {
    let prev = previous_map();

    let mut results: Vec<(String, ProbeResult)> = Vec::with_capacity(ALL.len());
    for key in ALL {
        let value = match *key {
            FEATURE_DOCKER => probe_docker().await,
            FEATURE_MYSQL => probe_database().await,
            FEATURE_CLUSTER => crate::zap::cluster_flag::probe().await,
            FEATURE_RESELLER => crate::zap::reseller_flag::probe().await,
            // 登记了却没实现探测：干脆不写进结果。若返回 None，`merge_results` 会把它
            // 当「链路不通」兜成 false，新能力一登记就把菜单藏掉；跳过才让 `available`
            // 对它 fail-open 放行，也不连累整轮被判降格。
            _ => continue,
        };
        results.push((key.to_string(), value));
    }

    let (map, degraded) = merge_results(prev.as_ref(), &results);
    if let Ok(mut guard) = cache_slot().write() {
        *guard = Some(Snapshot {
            at: Instant::now(),
            map: map.clone(),
            degraded,
        });
    }
    map
}

/// 合并本轮结果与上一份快照（stale-while-error）。抽成纯函数是为了能单测。
fn merge_results(
    prev: Option<&FeatureMap>,
    results: &[(String, ProbeResult)],
) -> (FeatureMap, bool) {
    let mut map = FeatureMap::new();
    let mut degraded = false;
    for (key, value) in results {
        match value {
            Some(v) => {
                map.insert(key.clone(), *v);
            }
            None => {
                degraded = true;
                // 沿用上一次的结论；连历史都没有才 fail-closed
                let fallback = prev.and_then(|p| p.get(key)).copied().unwrap_or(false);
                map.insert(key.clone(), fallback);
            }
        }
    }
    (map, degraded)
}

/// Docker：复用 zapexec 的 `/docker/status`，只看 `installed`（是否装过），不看 daemon
/// 是否在跑——装了没启动属于运行态，容器页自己会提示，入口跟着消失只会让人重装一遍。
/// exec 侧的 installed 已与 socket 解耦（二进制 / 服务单元 / 包记录任一命中），
/// 因为 daemon 一停 socket 就没了，拿它判断「装没装」必然误判。
async fn probe_docker() -> ProbeResult {
    match tokio::time::timeout(
        DETECT_TIMEOUT,
        zapexec::call(Request::DockerStatus {
            owner_user: String::new(),
        }),
    )
    .await
    {
        Ok(Ok(resp)) => resp
            .data
            .as_ref()
            .and_then(|d| d.get("installed"))
            .and_then(|v| v.as_bool()),
        // 链路不通 ≠ 没装，交给 merge_results 兜底
        Ok(Err(_)) | Err(_) => None,
    }
}

/// MySQL：装了引擎（zapexec `service_conf.status`，与「服务配置」页同源）**且**
/// `zapadm` 凭据可读（`zap_crypto::read_cred`，与 `routers/database.rs` 同源）。
/// 凭据那一步是纯本地读文件，不计入 IPC 抖动、也不影响降级判定。
async fn probe_database() -> ProbeResult {
    // 1) 引擎装了没（MySQL / MariaDB 任一命中即可，service_conf 已二合一识别）
    let installed = match tokio::time::timeout(
        DETECT_TIMEOUT,
        zapexec::call(Request::ServiceConfStatus {
            service: "mysql".into(),
        }),
    )
    .await
    {
        Ok(Ok(resp)) => resp
            .data
            .as_ref()
            .and_then(|d| d.get("installed"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        // 链路不通 ≠ 没装，交给 merge_results 兜底
        Ok(Err(_)) | Err(_) => return None,
    };
    if !installed {
        return Some(false);
    }
    // 2) zapadm 凭据就绪没（面板直连本机实例用的）
    let cred_ok = zap_crypto::read_cred("mysql", "zapadm").is_ok();
    Some(cred_ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 没打标记的菜单必须恒可见：不能因为加了这层让普通菜单整片消失。
    #[tokio::test]
    async fn empty_feature_is_always_available() {
        assert!(available("").await);
    }

    /// 没实现探测的能力放行：写错 key 的代价是「多一个入口」，不是「功能消失且查不出原因」。
    #[tokio::test]
    async fn unknown_feature_fails_open() {
        assert!(available("nonexistent-feature").await);
    }

    fn results(kv: &[(&str, ProbeResult)]) -> Vec<(String, ProbeResult)> {
        kv.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    /// zapexec 重启期间入口不能闪没：探不到时沿用上次结论。
    #[test]
    fn probe_failure_keeps_previous_value() {
        let mut prev = FeatureMap::new();
        prev.insert(FEATURE_DOCKER.to_string(), true);
        let (map, degraded) = merge_results(Some(&prev), &results(&[(FEATURE_DOCKER, None)]));

        assert!(map[FEATURE_DOCKER]);
        // 降格后只缓存 DEGRADED_TTL，好让 exec 恢复后尽快收敛
        assert!(degraded);
        assert_eq!(DEGRADED_TTL.as_secs(), 10);
        assert!(DEGRADED_TTL < CACHE_TTL);
    }

    /// 探测明确回答「没装」时，哪怕历史是 true 也要跟着变——卸载必须能被感知。
    #[test]
    fn explicit_not_installed_overrides_history() {
        let mut prev = FeatureMap::new();
        prev.insert(FEATURE_DOCKER.to_string(), true);
        let (map, degraded) =
            merge_results(Some(&prev), &results(&[(FEATURE_DOCKER, Some(false))]));

        assert!(!map[FEATURE_DOCKER]);
        assert!(!degraded);
    }

    /// 冷启动第一次就探不到（exec 还没起）：没有历史可沿用，只能 fail-closed。
    #[test]
    fn no_history_fails_closed() {
        let (map, degraded) = merge_results(None, &results(&[(FEATURE_DOCKER, None)]));
        assert!(!map[FEATURE_DOCKER]);
        assert!(degraded);
    }
}
