// SPDX-License-Identifier: AGPL-3.0-only
//! 建站 provision：套餐配额校验 + rewrite 预设 + 落库 + vhost 同步。
//! 从 site.rs 拆出：这是独立的业务流程，与列表 / 编辑 / 同步的生命周期不同。

use super::*;

/// PHP 实例 → 版本后缀：php74 / php-74 → 74，php83 → 83
///
/// 与执行端（zapexec `php::php_version`）**完全同一套规则**（去掉 php 前缀后只留数字），
/// 否则两侧推导出的 pool socket 路径会不一致（站点 502）。
pub(crate) fn php_version_suffix(php_instance: &str) -> String {
    let t = php_instance
        .trim()
        .trim_start_matches("php")
        .trim_start_matches('-');
    let d: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.is_empty() { t.to_string() } else { d }
}

// AppStore provision：为建站包准备站点

/// provision 查询「已存在站点」时的一行：(id, web_root, php_instance, 面板用户名, Linux 账号)
type ProvisionSiteRow = (i64, String, String, Option<String>, Option<String>);

/// provision 交付给安装脚本的站点信息。
#[derive(Debug, Clone)]
pub(crate) struct ProvisionedSite {
    pub id: i64,
    pub domain: String,
    /// 站点文档根（建站包的部署目标，脚本只能写这里）
    pub root: String,
    /// 归属面板用户名
    pub owner: String,
    /// 站点文件属主（Linux 账号，与降权脚本的运行账号一致）
    pub linux_user: String,
    pub php_instance: String,
    /// PHP 通道（unix socket）；未绑定 PHP 实例时为 None
    pub php_socket: Option<String>,
}

/// 组装交付信息：PHP 通道按「用户 × PHP 版本」专属 pool 规则推导。
pub(crate) fn provisioned_site_of(
    id: i64,
    domain: String,
    root: String,
    php_instance: String,
    owner: Option<String>,
    linux_user: Option<String>,
) -> ProvisionedSite {
    let linux_user = linux_user.unwrap_or_default();
    let php_socket = if php_instance.is_empty() || linux_user.is_empty() {
        None
    } else {
        Some(format!(
            "unix:/var/run/php-fpm-{linux_user}-{}.sock",
            php_version_suffix(&php_instance)
        ))
    };
    ProvisionedSite {
        id,
        domain,
        root,
        owner: owner.unwrap_or_default(),
        linux_user,
        php_instance,
        php_socket,
    }
}

/// PHP 实例标识归一：`8.3` / `php83` → `php83`（与 PHP 应用安装时写入的 instance 一致）。
/// 未指定时取面板默认 PHP（`server_env` 的 php_default）。
pub(crate) fn normalize_php_instance(raw: Option<&str>) -> String {
    let s = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| crate::zap::server_env::conf_get("php_default"))
        .unwrap_or_default();
    if s.is_empty() {
        return String::new();
    }
    let ver = s.trim_start_matches("php").replace('.', "");
    if ver.is_empty() {
        String::new()
    } else {
        format!("php{ver}")
    }
}

/// AppStore provision：为建站类包准备站点。
///
/// - 域名已存在（且落在操作者管理范围内）→ 直接复用，不重复建站；
/// - 不存在且 `mode=create`（缺省）→ 按 `/site/add` 的同一套规则新建 PHP 站点
///   （套餐站点数配额 → 域名唯一 → 目录规划 → 档案 → vhost 同步）；
/// - 不存在且 `mode=require` → 报错，提示先建站。
pub(crate) async fn provision_site(
    claims: &jwt::Claims,
    domain: &str,
    mode: Option<&str>,
    php_instance: Option<&str>,
    rewrite: Option<&str>,
) -> Result<ProvisionedSite, ZapError> {
    require_manageable(claims)?;
    let domains = norm_domains(&[domain.to_string()])?;
    let d = match domains.first() {
        Some(d) => d.clone(),
        None => return Err(ZapError::New(-1, "站点域名不能为空".to_string())),
    };

    let owner = claims.id as i64;
    let pool = db::get_db_pool().await;
    let gid = group_id_of(owner).await;

    // 1) 已有站点 → 复用（同一个域名重复安装不会建出第二个站）
    let sql = format!(
        "SELECT s.id, s.web_root, s.php_instance, u.username, u.linux_user \
         FROM site s JOIN site_domain d ON d.site_id = s.id \
         LEFT JOIN user u ON u.id = s.user_id \
         WHERE d.domain = ? AND {} LIMIT 1",
        group_scope_cond("s.user_id")
    );
    let found: Option<ProvisionSiteRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(&d)
        .bind(gid)
        .bind(USER_KIND_MEMBER)
        .bind(gid)
        .fetch_optional(pool)
        .await?;
    if let Some((id, root, php, username, linux_user)) = found {
        return Ok(provisioned_site_of(id, d, root, php, username, linux_user));
    }

    if matches!(
        mode.map(|m| m.trim().to_ascii_lowercase()).as_deref(),
        Some("require")
    ) {
        return Err(ZapError::New(
            -1,
            format!(
                "站点 {d} 不存在：请先在「站点」中创建该站点，或把包改为 provision.site.mode: create"
            ),
        ));
    }

    // 2) 新建站点：套餐站点数配额（0 = 不限）
    let pkg = crate::routers::package::package_of_user(owner).await;
    if let Some(pkg) = &pkg
        && pkg.max_sites > 0
    {
        let used: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM site WHERE user_id = ?")
            .bind(owner)
            .fetch_one(pool)
            .await?;
        if used.0 >= pkg.max_sites {
            return Err(ZapError::New(
                -1,
                format!(
                    "已达套餐「{}」的站点上限 {} 个（当前 {} 个），无法为建站包创建站点",
                    pkg.name, pkg.max_sites, used.0
                ),
            ));
        }
    }

    let name = fallback_name("", &domains);
    let php = normalize_php_instance(php_instance);
    // 建站包声明的 rewrite 预设 → 转换为「location /」内的 raw 自定义指令
    // （旧的伪静态预设概念已移除，统一走 location 机制）
    let provision_locs: Vec<LocationSpec> = rewrite
        .map(|r| r.trim().to_ascii_lowercase())
        .filter(|r| !r.is_empty() && r != "none")
        .and_then(|r| match r.as_str() {
            "generic" => Some("try_files $uri $uri/ /index.php$is_args$args;"),
            "yii" => Some("try_files $uri $uri/ /index.php?$args;"),
            "thinkphp" => {
                Some("if (!-e $request_filename) {\n    rewrite ^(.*)$ /index.php?s=$1 last;\n}")
            }
            "codeigniter" => {
                Some("if (!-e $request_filename) {\n    rewrite ^(.*)$ /index.php/$1 last;\n}")
            }
            "laravel" | "wordpress" | "drupal" | "typecho" => {
                Some("try_files $uri $uri/ /index.php?$query_string;")
            }
            _ => None,
        })
        .map(|raw| {
            vec![LocationSpec {
                path: "/".to_string(),
                kind: "raw".to_string(),
                raw: raw.to_string(),
                ..Default::default()
            }]
        })
        .unwrap_or_default();
    let now = chrono::Local::now().timestamp();
    let mut tx = pool.begin().await?;
    ensure_domains_unique(&mut tx, &domains, 0, jwt::is_admin(claims)).await?;
    let r = sqlx::query(
        "INSERT INTO site (user_id, name, php_instance, status, run_state, remark, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(owner)
    .bind(&name)
    .bind(&php)
    .bind(1i64)
    .bind(RUN_RUNNING)
    .bind("")
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let id = r.last_insert_rowid();
    for dm in &domains {
        sqlx::query("INSERT INTO site_domain (site_id, domain) VALUES (?, ?)")
            .bind(id)
            .bind(dm)
            .execute(&mut *tx)
            .await?;
    }
    let (web_root, log_root) = auto_dirs_for(owner, &name, id, None).await?;
    if !web_root.is_empty() {
        sqlx::query("UPDATE site SET web_root = ?, log_root = ? WHERE id = ?")
            .bind(&web_root)
            .bind(&log_root)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    let _ = save_profile(
        id,
        "php",
        false,
        &[],
        &provision_locs,
        0,
        false,
        "",
        "",
        false,
        false,
    )
    .await;
    // vhost 同步失败不阻断：站点已入库，用户可在站点页重新同步
    if let Err(e) = sync_one_site(id).await {
        warn!("provision 建站后 vhost 同步失败 (id={id}): {e}");
    }

    let row: Option<(String, String)> =
        sqlx::query_as("SELECT username, linux_user FROM user WHERE id = ?")
            .bind(owner)
            .fetch_optional(pool)
            .await?;
    let (username, linux_user) = match row {
        Some((u, l)) => (Some(u), Some(l)),
        None => (None, None),
    };
    Ok(provisioned_site_of(
        id, d, web_root, php, username, linux_user,
    ))
}
