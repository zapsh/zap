// SPDX-License-Identifier: AGPL-3.0-only
//! 站点 → Nginx vhost 的同步引擎：状态标记、失败原因、单站渲染与执行。
//! 从 site.rs 拆出：这段自带 vhost_state 状态机，失败语义与 HTTP 层不同。

use super::*;

/// 将站点档案同步为 Nginx vhost：按域名/状态/PHP 实例渲染 conf → nginx -t → reload
pub(crate) async fn site_sync(
    claims: ValidatedClaims,
    Extension(client_addr): Extension<SocketAddr>,
    Json(payload): Json<SiteSyncPayload>,
) -> ZapJsonResult {
    require_manageable(&claims)?;
    site_in_scope(&claims, payload.id).await?;
    let (msg, data, name, status) = match sync_one_site(payload.id).await {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let _ = audit::log(
        Some(&claims),
        Some(client_addr.ip().to_string().as_str()),
        "site_sync",
        &format!("id={}", payload.id),
        &format!("name={} status={} {}", name, status, msg),
    )
    .await;
    info!("site sync: id={} status={}", payload.id, status);
    Ok(Json(json!({ "code": 0, "message": msg, "data": data })))
}

// vhost 同步状态机
// pending（同步中）→ synced（成功）/ failed（失败，原因写入 vhost_error）
// 面板可据此展示「已同步 / 同步中 / 失败（原因）」并提供重试入口。

pub(crate) async fn mark_sync_start(id: i64) {
    let pool = db::get_db_pool().await;
    let _ = sqlx::query("UPDATE site SET vhost_state = 'pending', vhost_error = '' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await;
}

pub(crate) async fn mark_sync_result(id: i64, ok: bool, error: &str) {
    let pool = db::get_db_pool().await;
    let now = chrono::Local::now().timestamp();
    let state = if ok { "synced" } else { "failed" };
    let _ = sqlx::query(
        "UPDATE site SET vhost_state = ?, vhost_error = ?, vhost_synced_at = ? WHERE id = ?",
    )
    .bind(state)
    .bind(error)
    .bind(now)
    .bind(id)
    .execute(pool)
    .await;
}

/// 单个站点全量同步（幂等，被 /site/sync、/site/sync_all、启停与数据迁移复用）。
/// 无论成功失败都会把结果写回 `vhost_state` / `vhost_error`。
pub(crate) async fn sync_one_site(
    id: i64,
) -> Result<(String, Option<serde_json::Value>, String, i32), ZapError> {
    mark_sync_start(id).await;
    match sync_one_site_inner(id).await {
        Ok(v) => {
            mark_sync_result(id, true, "").await;
            Ok(v)
        }
        Err(e) => {
            mark_sync_result(id, false, &e.to_string()).await;
            Err(e)
        }
    }
}

/// 站点归属用户是否处于「暂停」状态（暂停期间禁止启动网站）。
pub(crate) async fn site_owner_suspended(site_id: i64) -> bool {
    let pool = db::get_db_pool().await;
    let owner: Option<i64> = sqlx::query_scalar("SELECT user_id FROM site WHERE id = ?")
        .bind(site_id)
        .fetch_optional(pool)
        .await
        .unwrap_or(None);
    match owner {
        Some(uid) if uid > 0 => crate::routers::user::is_suspended(uid).await,
        _ => false,
    }
}

/// 暂停用户：停止其名下所有在运行的网站/服务，并记录原运行状态以便恢复。
pub(crate) async fn suspend_user_services(user_id: i64) {
    let pool = db::get_db_pool().await;
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, run_state FROM site WHERE user_id = ? AND run_state <> 'stopped'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    // 记录原状态：恢复时按原样拉起（running / maintenance）
    let prev: std::collections::HashMap<i64, String> =
        rows.iter().map(|(id, rs)| (*id, rs.clone())).collect();
    let _ = sqlx::query("UPDATE user SET suspend_sites = ? WHERE id = ?")
        .bind(serde_json::to_string(&prev).unwrap_or_default())
        .bind(user_id)
        .execute(pool)
        .await;
    let now = chrono::Local::now().timestamp();
    for (id, _) in &rows {
        let _ = sqlx::query(
            "UPDATE site SET run_state = 'stopped', status = 0, vhost_state = 'pending', updated_at = ? WHERE id = ?",
        )
        .bind(now)
        .bind(id)
        .execute(pool)
        .await;
        // 真实撤掉 vhost / 停服（幂等，失败仅记日志不阻断）
        let _ = sync_one_site(*id).await;
    }
}

/// 恢复用户：把暂停时记录的运行中网站/服务按原状态重新拉起。
pub(crate) async fn resume_user_services(user_id: i64) {
    let pool = db::get_db_pool().await;
    let raw: Option<String> = sqlx::query_scalar("SELECT suspend_sites FROM user WHERE id = ?")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
    let _ = sqlx::query("UPDATE user SET suspend_sites = '' WHERE id = ?")
        .bind(user_id)
        .execute(pool)
        .await;
    let prev: std::collections::HashMap<i64, String> = raw
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let now = chrono::Local::now().timestamp();
    for (id, state) in prev {
        let state = normalize_run_state(&state).unwrap_or(RUN_RUNNING);
        let status = run_state_to_status(state);
        let _ = sqlx::query(
            "UPDATE site SET run_state = ?, status = ?, vhost_state = 'pending', updated_at = ? WHERE id = ?",
        )
        .bind(state)
        .bind(status)
        .bind(now)
        .bind(id)
        .execute(pool)
        .await;
        let _ = sync_one_site(id).await;
    }
}

/// 同步执行体（不负责状态落库，由 sync_one_site 统一处理）
pub(crate) async fn sync_one_site_inner(
    id: i64,
) -> Result<(String, Option<serde_json::Value>, String, i32), ZapError> {
    let pool = db::get_db_pool().await;

    // 站点 + 归属用户（LEFT JOIN：站点可能无主 / 用户已删）
    let row: Option<SyncOneRow> = sqlx::query_as(
        "SELECT s.name, s.status, s.php_instance, s.web_root, s.log_root, s.run_state,
                u.id, u.home_dir, u.linux_user, u.fpm_pool, u.fpm_spec_ref, u.owner_id
         FROM site s LEFT JOIN user u ON u.id = s.user_id
         WHERE s.id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some((
        name,
        status,
        php_instance_raw,
        web_root,
        log_root,
        run_state,
        uid,
        uhome,
        _ulu,
        ufpm,
        uref,
        uowner,
    )) = row
    else {
        return Err(ZapError::New(-1, "站点不存在".to_string()));
    };
    // PHP 实例归一到脚本登记的 instance（php74 / php83）：
    // 站点里可能存着槽位名（多版本 `74`、旧布局 `default`）或版本写法（`8.3`），
    // 执行端按登记名定位安装目录并命名 pool，面板又按它推导 socket，必须是同一个串。
    let php_instance = crate::zap::appstore::canonical_php_instance(&php_instance_raw);
    // 域名 → server_name
    let mut domains = Vec::new();
    let dsql = "SELECT domain FROM site_domain WHERE site_id = ? ORDER BY id";
    let dq = sqlx::query_as::<_, (String,)>(dsql);
    for (d,) in dq.bind(id).fetch_all(pool).await? {
        let d = d.trim().to_string();
        if !d.is_empty() {
            domains.push(d);
        }
    }
    // 防御性二次校验：即便 DB 内域名（如绕过保存接口直接写入）也必须在发给
    // root 守护进程渲染 server_name 前通过严格校验，杜绝 Nginx 配置注入。
    for d in &domains {
        if !valid_domain(d) {
            return Err(ZapError::New(
                -1,
                format!("站点域名 {d} 格式非法，已拦截同步（疑似数据被篡改，请检查站点配置）"),
            ));
        }
    }

    // 站点扩展档案（类型 / 伪静态 / 自定义目录 / upstream / location）
    let prof = load_profile(id).await;
    let s_type = norm_site_type(&prof.0)
        .map(str::to_string)
        .unwrap_or_else(|_| "php".to_string());
    let is_proxy = s_type == "proxy";

    // 运行实体准备（幂等）：站点必须绑定面板用户。
    // 每个面板用户对应一个 Linux 系统账号（nologin）：站点文件属主 = 该账号，
    // PHP-FPM pool 也以该账号运行（每用户 × 每 PHP 版本一个 pool）。
    let uid = uid.ok_or_else(|| {
        ZapError::New(
            -1,
            "站点未绑定面板用户，无法同步（请先为该站点指定归属用户）".to_string(),
        )
    })?;
    crate::routers::user::ensure_user_runtime(uid)
        .await
        .map_err(|e| ZapError::New(-1, e))?;
    let lu: Option<String> = sqlx::query_scalar("SELECT linux_user FROM user WHERE id = ?")
        .bind(uid)
        .fetch_one(pool)
        .await?;
    let linux_user = lu.filter(|s| !s.trim().is_empty()).ok_or_else(|| {
        ZapError::New(-1, format!("用户 {uid} 缺少 Linux 账号（linux_user 为空）"))
    })?;
    let owner_user = Some(linux_user.clone());

    // PHP 通道：先为归属用户同步「该用户 × 该 PHP 版本」专属 pool，
    // 通道固定为 /var/run/php-fpm-{linux_user}-{ver}.sock
    let php_socket = if is_proxy || php_instance.is_empty() {
        // 反向代理站点不绑定 PHP（有 PHP 实例也忽略，避免为不用的 pool 做联动）
        None
    } else {
        // 解析用户最终 pool 规格：存量自定义 fpm_pool → 模板/inherit(继承 reseller) → 全局默认
        let spec = crate::routers::fpm_spec::resolve_user_spec(
            ufpm.as_deref(),
            uref.as_deref().unwrap_or(""),
            uowner,
        )
        .await;
        let resp = crate::zapexec::call(Request::PhpPoolSync {
            php_instance: php_instance.clone(),
            linux_user: linux_user.clone(),
            home_dir: uhome.unwrap_or_default(),
            spec,
        })
        .await?;
        if resp.code != 0 {
            return Err(ZapError::New(
                resp.code,
                format!("PHP-FPM pool 同步失败：{}", resp.message),
            ));
        }
        // 前缀 unix: 是 nginx upstream / fastcgi_pass 的必需写法
        Some(format!(
            "unix:/var/run/php-fpm-{linux_user}-{}.sock",
            php_version_suffix(&php_instance)
        ))
    };

    let web_root_opt = (!web_root.trim().is_empty()).then_some(web_root);
    let log_root_opt = (!log_root.trim().is_empty()).then_some(log_root);
    let run_state = normalize_run_state(&run_state).unwrap_or(if status == 1 {
        RUN_RUNNING
    } else {
        RUN_STOPPED
    });

    // SSL/TLS：站点绑定证书库证书（prof.4 = cert id / prof.5 = force_https）。
    // 证书缺失或材料不全时降级为不启用 HTTPS（记 warn），不阻塞站点 HTTP 服务。
    let (ssl_fullchain, ssl_key) = if prof.4 > 0 {
        let cert: Option<(String, String, String)> = sqlx::query_as(
            "SELECT cert_content, key_content, ca_bundle FROM ssl_cert WHERE id = ?",
        )
        .bind(prof.4)
        .fetch_optional(pool)
        .await?;
        match cert {
            Some((leaf, key, ca)) if !leaf.trim().is_empty() && !key.trim().is_empty() => {
                // 私钥解密（历史明文行兼容）；磁盘/备份中始终为密文
                let key = crate::zap::crypto::decrypt_at_rest(&key);
                // 归一化后再落盘：早期版本签发的证书存在 END 标记与 base64 粘连，
                // 原样写出会让 `nginx -t` 失败（OpenSSL 要求 END 独立成行）
                let mut chain = crate::routers::ssl::normalize_pem(leaf.trim());
                let ca = ca.trim();
                if !ca.is_empty() {
                    if !chain.ends_with('\n') {
                        chain.push('\n');
                    }
                    chain.push_str(&crate::routers::ssl::normalize_pem(ca));
                }
                (Some(chain), Some(key.trim().to_string()))
            }
            Some(_) => {
                warn!(
                    "site {} 绑定的证书 {} 缺少证书/私钥材料，本次同步跳过 HTTPS",
                    id, prof.6
                );
                (None, None)
            }
            None => {
                warn!(
                    "site {} 绑定的证书 {} 不存在，本次同步跳过 HTTPS",
                    id, prof.6
                );
                (None, None)
            }
        }
    } else {
        (None, None)
    };

    // 共享主机地址：面板基础设置「默认 IPv4/IPv6」非空时，站点 vhost 绑定 IP:80 / IP:443；
    // 留空则沿用通配监听（listen 80）。存量站点重新同步（保存/启停）即生效。
    let listen_ipv4 = server_env::conf_get(K_DEFAULT_IPV4).unwrap_or_default();
    let listen_ipv6 = server_env::conf_get(K_DEFAULT_IPV6).unwrap_or_default();

    // 站点独立绑定 IP（来自 IP 池、按归属分配）：非空时 vhost 仅监听这些 IP，
    // 不再使用上面的共享主机 IPv4/IPv6（多用户多 IP 隔离的关键）
    let site_ips: Vec<String> =
        sqlx::query_as::<_, (String,)>("SELECT ip FROM site_ip WHERE site_id = ? ORDER BY id")
            .bind(id)
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|r| r.0)
            .collect();

    // 站点安全配置（WAF / 限速 / 限并发）：渲染进 vhost 的 server 上下文
    let security = Some(sec_to_proto(load_site_sec(id).await));

    // 默认首页：档案里自定义了才传（空 = 执行端按站点类型取默认）
    let index_files_opt = {
        let f = index_files_of(id).await;
        (!f.is_empty()).then_some(f)
    };
    let resp = crate::zapexec::call(Request::SiteVhostSync {
        site_id: id,
        name: name.clone(),
        domains,
        enabled: status == 1,
        mode: Some(run_state.to_string()),
        php_socket,
        index_files: index_files_opt,
        web_root: web_root_opt,
        log_root: log_root_opt,
        owner_user,
        site_type: prof.0,
        web_root_custom: prof.1,
        upstreams: parse_specs(&prof.2),
        locations: parse_specs(&prof.3),
        ssl_fullchain,
        ssl_key,
        force_https: prof.5,
        ssl_protocols: prof.6,
        ssl_ciphers: prof.7,
        ssl_prefer_server_ciphers: prof.8,
        ssl_http2: prof.9,
        listen_ipv4,
        listen_ipv6,
        site_ips,
        security,
    })
    .await?;

    if resp.code != 0 {
        return Err(ZapError::New(
            resp.code,
            format!("vhost 同步失败：{}", resp.message),
        ));
    }

    info!(
        "site sync core: id={} status={} run_state={}",
        id, status, run_state
    );
    Ok((resp.message, resp.data, name, status))
}

// 站点安全配置（site_sec）：WAF / 限速 / 限并发

/// 站点安全配置（与 site_sec 列一一对应）
#[derive(Debug, Clone, Deserialize)]
pub struct SiteSecurity {
    /// 该站点启用 WAF（仍需全局 ModSecurity 已安装并启用）
    pub waf_enable: bool,
    /// 站点级引擎：0 = 跟随全局 / 1 = On（拦截）/ 2 = DetectionOnly（仅检测）
    pub waf_mode: u8,
    /// 站点自定义 ModSecurity 规则（管理组维护）
    pub waf_rules: String,
    /// 开启站点独立 WAF 审计日志（写入站点日志目录下的 waf.log）
    pub waf_audit: bool,
    /// 限速 / WAF 白名单：IP 或 CIDR，逗号或换行分隔（管理组维护）
    pub whitelist: String,
    /// 限速干跑：命中只记日志不拦（需 nginx ≥ 1.17.1）
    pub limit_dry_run: bool,
    pub limit_req_enable: bool,
    /// 每秒请求数上限
    pub limit_req_rate: u32,
    /// 突发放行数
    pub limit_req_burst: u32,
    pub limit_conn_enable: bool,
    /// 单 IP 并发连接上限
    pub limit_conn_num: u32,
    /// 防盗链：开启后执行端生成 valid_referers + if($invalid_referer) return 403
    pub anti_hotlink_enable: bool,
    /// 防盗链保护的文件扩展名（竖线分隔，空=内置默认列表）
    pub anti_hotlink_exts: String,
    /// 防盗链额外允许的 Referer（空格分隔的域名 / *.域名 / ~正则）
    pub anti_hotlink_referers: String,
}

impl Default for SiteSecurity {
    fn default() -> Self {
        Self {
            waf_enable: false,
            waf_mode: 1,
            waf_rules: String::new(),
            waf_audit: true,
            whitelist: String::new(),
            limit_dry_run: false,
            limit_req_enable: false,
            limit_req_rate: 10,
            limit_req_burst: 20,
            limit_conn_enable: false,
            limit_conn_num: 50,
            anti_hotlink_enable: false,
            anti_hotlink_exts: String::new(),
            anti_hotlink_referers: String::new(),
        }
    }
}

/// 站点安全配置的 SQL 行映射。
pub(crate) type SiteSecRow = (
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    String,
    i64,
    String,
    i64,
    i64,
    String,
    String,
);
