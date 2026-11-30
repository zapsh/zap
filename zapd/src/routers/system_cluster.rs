// SPDX-License-Identifier: AGPL-3.0-only
//! 「系统设置 → Zap 设置 → 功能开关」后端：集群（纳管其它 ZAP 实例）总开关。
//!
//! 为什么单独成一对接口，而不是塞进 `/system/config/zap`：
//! 那个端点读的是 `zap.yaml` 的 `server.*`，改完必须重启 zapd 才生效，
//! 所以保存流程绑着「确认重启」的交互；集群开关是纯运行期的可见性开关，
//! 存 `server_env` conf，保存即生效，不该拖着用户重启面板。
//!
//! 两个方法都只给管理员：读的是生效状态 + 现有节点数（属于部署规模信息），
//! 写的是全局开关。消费者也全是管理员页面（「Zap 设置 → 功能开关」与管理员首页）。
//!
//! 这个路径**不**列进节点代理的主控自有面（`zap::node::PROXY_DENY_ROOTS`）：
//! 接管状态下打开这个面板，用户在看的是被接管那台机器，读到的就应该是它自己的档位，
//! 与同页其它 `/system/config/*` 保持一致。
//!
//! 端点：
//! - GET  /system/config/cluster   读取生效值 / 是否人工设定 / 现有节点数
//! - POST /system/config/cluster   保存开关

use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::zap::ZapError;
use crate::zap::ZapJsonResult;
use crate::zap::audit;
use crate::zap::cluster_flag;
use crate::zap::feature;
use crate::zap::jwt::ValidatedClaims;
use crate::zap::jwt::is_admin;

fn require_admin(claims: &ValidatedClaims) -> Result<(), ZapError> {
    if is_admin(claims) {
        Ok(())
    } else {
        Err(ZapError::New(-1, "仅管理员可修改功能开关".to_string()))
    }
}

/// 当前状态。`manual = false` 表示管理员没动过开关，生效值由节点数量自动判定。
async fn snapshot() -> serde_json::Value {
    let (enabled, manual, node_count) = cluster_flag::status().await;
    json!({
        "enabled": enabled,
        "manual": manual,
        "node_count": node_count,
    })
}

/// GET /system/config/cluster —— 集群功能当前状态（仅管理员）。
pub async fn cluster_get(_: ValidatedClaims) -> ZapJsonResult {
    Ok(Json(
        json!({ "code": 0, "message": "OK", "data": snapshot().await }),
    ))
}

#[derive(Debug, Default, Deserialize)]
pub struct ClusterFeaturePayload {
    /// 缺省表示「不改」，避免半填的请求体把开关误置。
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// POST /system/config/cluster —— 保存集群功能开关（仅管理员）。
pub async fn cluster_set(
    claims: ValidatedClaims,
    Json(payload): Json<ClusterFeaturePayload>,
) -> ZapJsonResult {
    require_admin(&claims)?;
    let Some(enabled) = payload.enabled else {
        return Err(ZapError::New(-1, "缺少 enabled 参数".to_string()));
    };
    cluster_flag::set_enabled(enabled);
    // 让菜单门禁立刻重算：不等 60s TTL，侧栏在当前这轮路由刷新里就能出现 / 消失。
    feature::invalidate(feature::FEATURE_CLUSTER);

    let _ = audit::log(
        Some(&claims),
        None,
        if enabled {
            "cluster_enable"
        } else {
            "cluster_disable"
        },
        "",
        "",
    )
    .await;

    Ok(Json(json!({
        "code": 0,
        "message": if enabled { "集群功能已开启" } else { "集群功能已关闭" },
        "data": snapshot().await,
    })))
}
