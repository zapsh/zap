// SPDX-License-Identifier: AGPL-3.0-only
//! 「系统设置 → Zap 设置 → 功能开关」后端：客户管理（多租户）总开关。
//!
//! 端点：
//! - GET  /system/config/reseller   读取生效值 / 是否人工设定 / 现有客户账号数
//! - POST /system/config/reseller   保存开关

use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::zap::ZapError;
use crate::zap::ZapJsonResult;
use crate::zap::audit;
use crate::zap::feature;
use crate::zap::jwt::ValidatedClaims;
use crate::zap::jwt::is_admin;
use crate::zap::reseller_flag;

fn require_admin(claims: &ValidatedClaims) -> Result<(), ZapError> {
    if is_admin(claims) {
        Ok(())
    } else {
        Err(ZapError::New(-1, "仅管理员可修改功能开关".to_string()))
    }
}

/// 当前状态。`manual = false` 表示管理员没动过开关，生效值由客户账号数量自动判定。
async fn snapshot() -> serde_json::Value {
    let (enabled, manual, tenant_count) = reseller_flag::status().await;
    json!({
        "enabled": enabled,
        "manual": manual,
        "tenant_count": tenant_count,
    })
}

/// GET /system/config/reseller —— 客户管理功能当前状态（仅管理员）。
pub async fn reseller_get(_: ValidatedClaims) -> ZapJsonResult {
    Ok(Json(
        json!({ "code": 0, "message": "OK", "data": snapshot().await }),
    ))
}

#[derive(Debug, Default, Deserialize)]
pub struct ResellerFeaturePayload {
    /// 缺省表示「不改」，避免半填的请求体把开关误置。
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// POST /system/config/reseller —— 保存客户管理功能开关（仅管理员）。
pub async fn reseller_set(
    claims: ValidatedClaims,
    Json(payload): Json<ResellerFeaturePayload>,
) -> ZapJsonResult {
    require_admin(&claims)?;
    let Some(enabled) = payload.enabled else {
        return Err(ZapError::New(-1, "缺少 enabled 参数".to_string()));
    };
    reseller_flag::set_enabled(enabled);
    // 让菜单门禁立刻重算：不等 60s TTL，侧栏在当前这轮路由刷新里就能出现 / 消失。
    feature::invalidate(feature::FEATURE_RESELLER);

    let _ = audit::log(
        Some(&claims),
        None,
        if enabled {
            "reseller_enable"
        } else {
            "reseller_disable"
        },
        "",
        "",
    )
    .await;

    Ok(Json(json!({
        "code": 0,
        "message": if enabled { "客户管理功能已开启" } else { "客户管理功能已关闭" },
        "data": snapshot().await,
    })))
}
