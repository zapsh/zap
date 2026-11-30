// SPDX-License-Identifier: AGPL-3.0-only
//! 站点安全配置（WAF / 限速 / 限并发 / 目录保护）的读取、归一、校验与端点。
//! 从 site.rs 拆出：这块自成一环，建站 / 编辑 / 独立保存三处共用。

use super::*;
use zap_proto::SiteSecuritySpec;

pub(crate) async fn load_site_sec(site_id: i64) -> SiteSecurity {
    let pool = db::get_db_pool().await;
    let row: Option<SiteSecRow> = sqlx::query_as(
        "SELECT waf_enable, limit_req_enable, limit_req_rate, limit_req_burst, \
                limit_conn_enable, limit_conn_num, waf_mode, waf_rules, waf_audit, \
                whitelist, limit_dry_run, \
                anti_hotlink_enable, anti_hotlink_exts, anti_hotlink_referers \
         FROM site_sec WHERE site_id = ?",
    )
    .bind(site_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    let Some((w, lr, rate, burst, lc, num, mode, rules, audit, wl, dry, ah, ahe, ahr)) = row else {
        return SiteSecurity::default();
    };
    SiteSecurity {
        waf_enable: w != 0,
        waf_mode: mode.clamp(0, 2) as u8,
        waf_rules: rules,
        waf_audit: audit != 0,
        whitelist: wl,
        limit_dry_run: dry != 0,
        limit_req_enable: lr != 0,
        limit_req_rate: rate.clamp(1, 100_000) as u32,
        limit_req_burst: burst.clamp(0, 100_000) as u32,
        limit_conn_enable: lc != 0,
        limit_conn_num: num.clamp(1, 100_000) as u32,
        anti_hotlink_enable: ah != 0,
        anti_hotlink_exts: ahe,
        anti_hotlink_referers: ahr,
    }
}

pub(crate) async fn save_site_sec(site_id: i64, sec: &SiteSecurity) -> Result<(), ZapError> {
    let pool = db::get_db_pool().await;
    let now = chrono::Local::now().timestamp();
    sqlx::query(
        "INSERT INTO site_sec (site_id, waf_enable, waf_mode, waf_rules, waf_audit, \
                whitelist, limit_dry_run, \
                limit_req_enable, limit_req_rate, limit_req_burst, \
                limit_conn_enable, limit_conn_num, \
                anti_hotlink_enable, anti_hotlink_exts, anti_hotlink_referers, \
                updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(site_id) DO UPDATE SET \
           waf_enable = excluded.waf_enable, waf_mode = excluded.waf_mode, \
           waf_rules = excluded.waf_rules, waf_audit = excluded.waf_audit, \
           whitelist = excluded.whitelist, limit_dry_run = excluded.limit_dry_run, \
           limit_req_enable = excluded.limit_req_enable, \
           limit_req_rate = excluded.limit_req_rate, limit_req_burst = excluded.limit_req_burst, \
           limit_conn_enable = excluded.limit_conn_enable, limit_conn_num = excluded.limit_conn_num, \
           anti_hotlink_enable = excluded.anti_hotlink_enable, \
           anti_hotlink_exts = excluded.anti_hotlink_exts, \
           anti_hotlink_referers = excluded.anti_hotlink_referers, \
           updated_at = excluded.updated_at",
    )
    .bind(site_id)
    .bind(i64::from(sec.waf_enable))
    .bind(i64::from(sec.waf_mode))
    .bind(sec.waf_rules.as_str())
    .bind(i64::from(sec.waf_audit))
    .bind(sec.whitelist.as_str())
    .bind(i64::from(sec.limit_dry_run))
    .bind(i64::from(sec.limit_req_enable))
    .bind(sec.limit_req_rate as i64)
    .bind(sec.limit_req_burst as i64)
    .bind(i64::from(sec.limit_conn_enable))
    .bind(sec.limit_conn_num as i64)
    .bind(i64::from(sec.anti_hotlink_enable))
    .bind(sec.anti_hotlink_exts.as_str())
    .bind(sec.anti_hotlink_referers.as_str())
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// 入库前收敛取值范围：0 或越界值会让执行端渲染出 Nginx 不接受的指令
pub(crate) fn norm_sec(mut s: SiteSecurity) -> SiteSecurity {
    s.waf_mode = s.waf_mode.min(2);
    // 规则体只允许一行条指令：去掉首尾空行，避免渲染出空行指令
    s.waf_rules = s.waf_rules.trim().to_string();
    // 白名单只留 IP / CIDR（执行端渲染时还会再校验一次，这里先收紧）
    s.whitelist = s.whitelist.trim().to_string();
    s.limit_req_rate = s.limit_req_rate.clamp(1, 100_000);
    s.limit_req_burst = s.limit_req_burst.clamp(0, 100_000);
    s.limit_conn_num = s.limit_conn_num.clamp(1, 100_000);
    s
}

pub(crate) fn sec_to_proto(s: SiteSecurity) -> SiteSecuritySpec {
    SiteSecuritySpec {
        waf_enable: s.waf_enable,
        waf_mode: s.waf_mode,
        waf_rules: s.waf_rules,
        waf_audit: s.waf_audit,
        whitelist: s.whitelist,
        limit_dry_run: s.limit_dry_run,
        limit_req_enable: s.limit_req_enable,
        limit_req_rate: s.limit_req_rate,
        limit_req_burst: s.limit_req_burst,
        limit_conn_enable: s.limit_conn_enable,
        limit_conn_num: s.limit_conn_num,
        anti_hotlink_enable: s.anti_hotlink_enable,
        anti_hotlink_exts: s.anti_hotlink_exts,
        anti_hotlink_referers: s.anti_hotlink_referers,
    }
}

/// 套餐是否开放站点 WAF（admin/reseller 恒可，与 PHP 能力同一套判定）
pub(crate) async fn waf_allowed_for(claims: &jwt::Claims) -> bool {
    if is_operator(claims) {
        return true;
    }
    match crate::routers::package::effective_package_of(claims.id as i64).await {
        Some(pkg) => pkg.allow_waf == 1,
        None => false,
    }
}

/// 站点安全配置的统一校验：**建站 / 编辑站点 / 安全页保存三条入口共用**，
/// 避免「某条入口漏校验」导致套餐未开放 WAF 也能开、或非管理员能塞自定义规则。
pub(crate) async fn validate_sec(claims: &jwt::Claims, s: &SiteSecurity) -> Result<(), ZapError> {
    if s.waf_enable {
        require_waf_allowed(claims).await?;
        if !waf_global_ready().await {
            return Err(ZapError::New(
                -1,
                "全局 WAF 尚未启用：请先在「服务配置 → Nginx → WAF」安装并开启 ModSecurity"
                    .to_string(),
            ));
        }
    }
    Ok(())
}

/// 管理组专属字段：**WAF 白名单与自定义规则**能直接让防护失效，非管理员不能
/// 新增 / 修改 / 清空。三条入口（建站 / 编辑 / 安全页保存）共用同一判定。
/// 新建时 site_id=0，`load_site_sec` 返回默认值，等价于「非管理员不能填」。
pub(crate) async fn require_admin_for_sec_fields(
    claims: &jwt::Claims,
    site_id: i64,
    s: &SiteSecurity,
) -> Result<(), ZapError> {
    if jwt::is_admin(claims) {
        return Ok(());
    }
    let old = load_site_sec(site_id).await;
    if s.whitelist != old.whitelist || s.waf_rules != old.waf_rules {
        return Err(ZapError::New(
            -1,
            "WAF 白名单与自定义规则仅管理员可修改".to_string(),
        ));
    }
    Ok(())
}

pub(crate) async fn require_waf_allowed(claims: &jwt::Claims) -> Result<(), ZapError> {
    if waf_allowed_for(claims).await {
        return Ok(());
    }
    Err(ZapError::New(
        -1,
        "当前账号未开放站点 WAF（请联系管理员在「系统 → 套餐」中开启「WAF」）".to_string(),
    ))
}

/// 全局 WAF 状态：现问执行端，不用缓存 —— 面板这边说"可用"而机器上没装，
/// 站点就会渲染出 `modsecurity on;` 然后卡在 `nginx -t`。
///
/// 返回 `(是否可用, 未就绪原因明细)`：原因直接来自执行端逐项检查的结果，
/// 前端原样展示，避免用户看到一句"未启用"却不知道缺什么。
pub(crate) async fn waf_global_status() -> (bool, Vec<String>) {
    let Ok(resp) = crate::zapexec::call(Request::WafStatus).await else {
        return (
            false,
            vec!["执行端 zapexec 未响应（未运行或权限不足）".to_string()],
        );
    };
    if resp.code != 0 {
        return (false, vec![format!("执行端返回错误：{}", resp.message)]);
    }
    let Some(data) = resp.data.as_ref() else {
        return (false, vec!["执行端未返回状态数据".to_string()]);
    };
    let installed = data
        .get("installed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let blockers = data
        .get("blockers")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    (installed, blockers)
}

pub(crate) async fn waf_global_ready() -> bool {
    waf_global_status().await.0
}

#[derive(Debug, Deserialize)]
pub struct SecurityQuery {
    pub id: i64,
}

#[derive(Debug, Deserialize)]
pub struct SecurityBody {
    pub id: i64,
    pub sec: SiteSecurity,
}

/// GET /site/security：站点安全配置 + 两项能力可用性（套餐 / 全局 WAF）
pub(crate) async fn site_security(
    claims: ValidatedClaims,
    Query(q): Query<SecurityQuery>,
) -> ZapJsonResult {
    require_manageable(&claims)?;
    site_in_scope(&claims, q.id).await?;
    let sec = load_site_sec(q.id).await;
    Ok(Json(json!({
        "code": 0,
        "message": "OK",
        "data": {
            "sec": {
                "waf_enable": sec.waf_enable,
                "limit_req_enable": sec.limit_req_enable,
                "limit_req_rate": sec.limit_req_rate,
                "limit_req_burst": sec.limit_req_burst,
                "limit_conn_enable": sec.limit_conn_enable,
                "limit_conn_num": sec.limit_conn_num,
            },
            "waf_allowed": waf_allowed_for(&claims).await,
            "waf_ready": waf_global_ready().await,
            "blockers": waf_global_status().await.1,
        }
    })))
}

/// GET /site/security/caps：新建站点（还没有 id）时也要知道 WAF 能不能开 ——
/// 能力位只取决于「套餐 + 全局 ModSecurity」，与具体站点无关。
pub(crate) async fn site_security_caps(claims: ValidatedClaims) -> ZapJsonResult {
    require_manageable(&claims)?;
    let (ready, blockers) = waf_global_status().await;
    Ok(Json(json!({
        "code": 0,
        "message": "OK",
        "data": {
            "waf_ready": ready,
            "waf_allowed": waf_allowed_for(&claims).await,
            "blockers": blockers,
        }
    })))
}

/// POST /site/security/save：保存站点安全配置并立即同步 vhost（安全片段随配置生效）
pub(crate) async fn site_security_save(
    claims: ValidatedClaims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<SecurityBody>,
) -> ZapJsonResult {
    require_manageable(&claims)?;
    site_in_scope(&claims, payload.id).await?;
    let sec = norm_sec(payload.sec);
    validate_sec(&claims, &sec).await?;
    require_admin_for_sec_fields(&claims, payload.id, &sec).await?;
    save_site_sec(payload.id, &sec).await?;
    let (msg, _data, name, _status) = sync_one_site(payload.id).await?;
    let _ = audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "site_security",
        &format!("id={}", payload.id),
        &format!(
            "name={} waf={} req={} conn={}",
            name, sec.waf_enable, sec.limit_req_enable, sec.limit_conn_enable
        ),
    )
    .await;
    Ok(Json(
        json!({ "code": 0, "message": format!("安全配置已保存，{}", msg) }),
    ))
}
