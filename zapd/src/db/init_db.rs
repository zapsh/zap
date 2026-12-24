// SPDX-License-Identifier: AGPL-3.0-only
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::Executor;
use tracing::{info, warn};

use super::get_db_pool;
use super::get_db_pool_opt;
use super::menu_seed;

/// 当前 schema 版本，取面板 crate 版本号。每次发版 bump 版本即视为一次 schema 升级。
/// 升级前的一致性快照由升级器 `zapupgrade` 在备份二进制时一并完成（写入同一个
/// `data/upgrade/backup/<ts>-<ver>/zap.db`，与二进制备份共享回滚生命周期），不在此处做。
const APP_SCHEMA_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 建表与种子数据入口。
///
/// 迁移策略：所有建表采用 `CREATE TABLE IF NOT EXISTS`，完整 schema（含全部列）直接写在建表语句里，
/// 建库即完整、天然可重复执行。本函数在此之上补上**版本记录**与**回滚检测**：
/// - 记录 `schema_migrations` 中已应用的版本，使升级可观测、可回溯；
/// - 升级前的一致性快照由 `zapupgrade` 在备份二进制的同一步完成（见升级器源码），
///   与二进制备份落在同一个 `data/upgrade/backup/<ts>-<ver>/` 目录，回滚时一并恢复；
/// - 当检测到数据库版本高于代码版本（降级 / 跨大版本回滚）时，不崩溃，但告警——旧代码可能
///   不认识新 schema（如回收站列、异地备份表），此时应还原升级前自动备份而非继续跑向前迁移。
pub async fn init_schema() {
    // 迁移框架：版本记录 + 回滚检测
    ensure_schema_migrations_table().await;
    let current = APP_SCHEMA_VERSION;
    match get_applied_version().await {
        Some(applied) if applied != current && version_cmp(&applied, current) >= 0 => {
            // 数据库版本高于代码（降级 / 跨大版本回滚）：不崩溃，但告警，
            // 提示用升级前自动备份恢复（down migration = 还原快照）。
            warn!(
                "数据库 schema 版本 {applied} 高于当前代码版本 {current}，疑似降级/回滚；\
                 若旧代码无法识别新 schema，请使用升级前自动备份（data/upgrade/backup/<ts>-<ver>/zap.db）恢复"
            );
        }
        _ => {}
    }

    // system user
    init_system_user_table_schema().await;
    // 登出只失效面板 JWT、不吊销静态 API Token（集群受控端采集依赖它）：
    // 会话版本号拆成 user.jwt_version（JWT）与 user.token_version（静态 Token）。
    // 老库补列后初始化为 token_version，保证已签发的 JWT 不因升级被踢下线。
    ensure_column("user", "jwt_version", "INTEGER NOT NULL DEFAULT 0").await;
    migrate_jwt_version().await;
    init_system_monitor_table_schema().await;
    init_system_monitor_networks_table_schema().await;
    init_monitor_indexes().await;
    // 集群：受管节点注册表 + 节点指标时序（主控侧采集，历史不落在节点上）
    init_node_tables().await;

    // roles
    init_roles_table().await;
    // 菜单：建表 + 结构化种子（id 自增），随后按种子里的 roles 生成 role_menus
    let menu_ids = init_menus_table().await;
    init_role_menus_table(&menu_ids).await;
    // 用户级菜单例外：给单个用户开小灶 / 收窄入口（仅渲染层）
    init_user_menus_table().await;
    // 老库可能残留已移除的 Zap Pro 菜单，清掉避免侧栏出现指向空白页的入口
    remove_legacy_pro_menus().await;
    // 「多节点」菜单更名为「集群」：只改仍叫旧名的行，管理员自定义过的标题不动
    rename_cluster_menu().await;
    // 新版本新增的菜单（如「集群」）在存量库上补插；只插缺失行，
    // 不覆盖管理员改过的标题 / 图标 / 隐藏状态。
    match menu_seed::backfill_missing_menus(get_db_pool().await).await {
        0 => {}
        n => info!("菜单补种: 新增 {n} 项"),
    }
    // 存量库里的集群 / 客户管理菜单补打功能门禁标记（新库由种子直接带上）
    tag_cluster_menu_feature().await;
    tag_reseller_menu_feature().await;
    // 菜单与授权在建表那一步一次性播种完毕（见 menu_seed），加入口只改种子清单。
    // 动作级权限点（请求级鉴权依据；role_menus 仅用于菜单渲染）
    init_role_permissions_table().await;
    init_audit_table().await;
    init_login_attempts_table().await;
    // 登录记录（个人中心「最近登录」用）
    init_login_history_table().await;
    init_hourly_stats_tables().await;
    crate::routers::ssh_terminal::init_table().await;
    // 终端会话录制（依赖 ssh_connections 的归属规则，紧随其后）
    crate::routers::ssh_record::init_table().await;
    // 通用任务队列（应用商店安装 / Docker 构建 / 备份 / 升级 / 计划任务都登记在这里）
    init_task_queue_table().await;
    // IP 池管理表
    init_ip_pool_table().await;
    // 用户站点管理表
    init_site_table().await;
    // 站点扩展档案（类型/伪静态/upstream/location/自定义目录 + TLS 高级设置）
    init_site_profile_table().await;
    init_site_sec_table().await;
    // 站点应用（Application Manager）：python / nodejs 进程，以站点用户身份跑在 systemd 下
    init_site_apps_table().await;
    // PHP-FPM 规格模板表（user.fpm_spec_ref 已在 user 表中定义）
    init_fpm_spec_table().await;
    // 套餐（Packages）表：创建客户时可选择的资源套餐
    init_packages_table().await;
    // go / rust 类型已下线（编译型改走「通用」）：存量应用行与套餐白名单一起转过去
    migrate_retired_app_types().await;
    // 四层转发（Nginx stream）规则表 + 全局自定义片段
    init_nginx_stream_table().await;
    init_nginx_stream_global_table().await;
    // 站内信（通知中心）表
    init_notice_message_table().await;
    // 邮件通知模板表（全局 / reseller 覆盖，独立存储）
    init_mail_templates_table().await;
    // 群发通知模板表（用户自建命名模板：全局 / 私有）
    init_broadcast_templates_table().await;
    // API Token 管理表
    init_api_token_table().await;
    // SSL/TLS 证书管理表
    init_ssl_cert_table().await;
    // SSL/TLS：ACME 账户 / 订单 / DNS 服务商凭据（Let's Encrypt 申请）
    init_ssl_acme_account_table().await;
    init_ssl_acme_order_table().await;
    init_ssl_acme_dns_provider_table().await;
    // 备份中心：任务表 + 历史记录表
    init_backup_tables().await;
    // 额外备份目录（客户 / 用户追加的备份路径）
    init_backup_paths_table().await;
    // 备份策略全局 KV（是否允许用户自助备份 / 全局保留份数 / 全量备份开关与调度）
    init_backup_policy_table().await;

    // 记录当前已应用 schema 版本（upsert）
    record_version(current, "auto-migrate").await;
}

/// 迁移版本表：记录每一版已应用的 schema 版本（无版本记录 → 跨大版本回滚不可观测）。
async fn ensure_schema_migrations_table() {
    let _ = get_db_pool()
        .await
        .execute(
            "CREATE TABLE IF NOT EXISTS schema_migrations (\
                version TEXT NOT NULL PRIMARY KEY, \
                name TEXT NOT NULL DEFAULT '', \
                applied_at INTEGER NOT NULL DEFAULT 0)",
        )
        .await;
}

/// 读取当前已应用的 schema 版本（最高版本）。无记录返回 None（新库 / 老库首次运行）。
async fn get_applied_version() -> Option<String> {
    let pool = get_db_pool_opt().await?;
    sqlx::query_scalar::<_, String>(
        "SELECT version FROM schema_migrations ORDER BY version DESC LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

/// 记录 / 更新已应用版本（upsert，重复运行安全）。
async fn record_version(version: &str, name: &str) {
    let pool = match get_db_pool_opt().await {
        Some(p) => p,
        None => return,
    };
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let _ = sqlx::query(
        "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?,?,?) \
         ON CONFLICT(version) DO UPDATE SET name=excluded.name, applied_at=excluded.applied_at",
    )
    .bind(version)
    .bind(name)
    .bind(ts)
    .execute(pool)
    .await;
}

/// 语义化版本比较：`a < b` 返回负，`a == b` 返回 0，`a > b` 返回正。
/// 逐段按整数比较（缺省段视为 0），兼容 `1.4.40` 形式的版本号。
fn version_cmp(a: &str, b: &str) -> i32 {
    let pa: Vec<i32> = a.split('.').filter_map(|x| x.parse().ok()).collect();
    let pb: Vec<i32> = b.split('.').filter_map(|x| x.parse().ok()).collect();
    let n = pa.len().max(pb.len());
    for i in 0..n {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        if x != y {
            return if x < y { -1 } else { 1 };
        }
    }
    0
}

/// 备份策略全局 KV 表：key 主键，value 字符串。
/// 仅存开关类 / 数值类策略（是否允许用户自助备份、全局保留份数、全量备份开关与 cron）。
async fn init_backup_policy_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS global_settings (
        key TEXT NOT NULL PRIMARY KEY,
        value TEXT NOT NULL DEFAULT ''
    );
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

/// 额外备份目录：客户在策略一下为站点追加的目录、或策略二下为用户追加的家目录外路径
/// （如 Docker 卷挂载点）。`owner_type` 区分归属维度，读取入口统一。
async fn init_backup_paths_table() {
    if table_exists("backup_paths").await {
        return;
    }
    let sql = r#"
    CREATE TABLE backup_paths (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        owner_type TEXT NOT NULL DEFAULT 'site',
        owner_id INTEGER NOT NULL DEFAULT 0,
        path TEXT NOT NULL DEFAULT '',
        note TEXT NOT NULL DEFAULT '',
        created_at INTEGER,
        updated_at INTEGER
    );
    CREATE INDEX idx_backup_paths_owner ON backup_paths(owner_type, owner_id);
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

// user

async fn init_system_user_table_schema() {
    if table_exists("user").await {
        return;
    }
    // Create table
    let create_sql = r#"
    CREATE TABLE user (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        username VARCHAR(128) UNIQUE NOT NULL,
        password VARCHAR(256) NOT NULL,
        email VARCHAR(256) UNIQUE NOT NULL,
        phone VARCHAR(32) UNIQUE,
        nickname TEXT,
        home_dir TEXT NOT NULL DEFAULT '',
        linux_user TEXT NOT NULL DEFAULT '',
        fpm_pool TEXT NOT NULL DEFAULT '',
        -- fpm_spec_ref：''=面板全局默认 / 'inherit'=继承 owner(reseller) 名下默认 / 模板名
        fpm_spec_ref TEXT NOT NULL DEFAULT '',
        -- prefs：个人中心 → 偏好设置（JSON 字符串）
        prefs TEXT NOT NULL DEFAULT '',
        last_login_time INTEGER,
        last_login_ip TEXT,
        status INTEGER DEFAULT 1,
        roles TEXT,
        permissions TEXT,
        owner_id INTEGER DEFAULT 0,
        -- user_kind：0=普通用户/客户（独立家目录与 Linux 账号）/ 1=成员（子账号）
        --   成员共享父账号（owner_id）的家目录与 Linux 系统账号，不另建系统账号，
        --   权限默认继承父账号的生效权限，由父账号通过 perm_deny 再收紧
        user_kind INTEGER NOT NULL DEFAULT 0,
        -- perm_deny：父账号对该成员取消（收紧）的权限点，逗号分隔；仅 user_kind=1 生效
        perm_deny TEXT NOT NULL DEFAULT '',
        -- read_only：只读账号（1=是）。生效权限一律只保留查看类（{ns}:view），
        --   用于「共享可见但不能改」的成员 / 客户（新建用户时勾选即可）
        read_only INTEGER NOT NULL DEFAULT 0,
        package_id INTEGER NOT NULL DEFAULT 0,
        -- max_users：该账户名下（owner_id=自己）可创建的账号上限（0 = 不限）。
        --   仅对具备建客户/成员能力的账户（reseller）有意义，admin 不受限。
        max_users INTEGER NOT NULL DEFAULT 0,
        -- suspend_sites：账号被「暂停」时，记录名下原在运行的站点及其状态（JSON map: {site_id: run_state}），
        --   恢复为正常时按原状态重新拉起；空串表示未暂停或无记录。
        suspend_sites TEXT NOT NULL DEFAULT '',
        -- suspend_apps：账号被「暂停」时，记录名下原在运行的应用（JSON 数组: [{site_id, name}]），
        --   恢复为正常时按原样重新拉起；空串表示未暂停或无记录。
        suspend_apps TEXT NOT NULL DEFAULT '',
        totp_secret TEXT NOT NULL DEFAULT '',
        totp_enabled INTEGER NOT NULL DEFAULT 0,
        -- token_version：静态 API Token 吊销版本号。「下线所有设备」/ 改密 / 禁用账号时 +1，
        --   落后于它的 zap_ Token 一律判为已下线（见 zap::session）。
        token_version INTEGER NOT NULL DEFAULT 0,
        -- jwt_version：面板 JWT 会话版本号。「登出」只推高它，不动 token_version，
        --   这样集群受控端采集用的静态 API Token 不会因管理员登出而失效。
        jwt_version INTEGER NOT NULL DEFAULT 0,
        -- 磁盘用量（字节）与采集时间：定时任务 du 家目录写入（0 = 尚未采集）
        disk_used_bytes INTEGER NOT NULL DEFAULT 0,
        disk_stat_at INTEGER NOT NULL DEFAULT 0,
        -- 本月出站流量（字节）：解析名下站点 nginx access.log 汇总（0 = 尚未采集）
        bandwidth_used_bytes INTEGER NOT NULL DEFAULT 0,
        -- 流量统计周期（YYYYMM）：跨月自动重置本月计数
        bandwidth_period TEXT NOT NULL DEFAULT '',
        bandwidth_stat_at INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER,
        updated_at INTEGER
    )
    "#;
    get_db_pool().await.execute(create_sql).await.unwrap();
}

/// 面板用户名合法性：Linux 账号名与家目录末段都派生自它，因此必须同时满足
/// `useradd` 的约束——小写字母或 `_` 开头，只含 `[a-z0-9_-]`，长度 ≤ 32。
pub fn valid_admin_username(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 32
        && u.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && u.chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
}

/// Default admin credentials: `admin` / `123456`。
///
/// install.sh 会在 zapd 首次启动前执行 `zapd --init-admin <username> --admin-password <password>`
static INITIAL_ADMIN: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();

/// 设定初始管理员凭据（`--init-admin` 用）。用户名同时派生 Linux 账号与家目录
/// `/home/{linux_user}`，规则与面板新建用户一致（`zap_proto::linux_username`）。
pub fn set_initial_admin(username: &str, password: &str) {
    let _ = INITIAL_ADMIN.set((username.to_string(), password.to_string()));
}

/// 库里还没有任何 admin 时插入初始管理员，返回是否真的插入了。
///
/// 幂等：已有 admin 一律不动（既不插入第二条，也不改现有账号的密码——重跑安装
/// 脚本不会把线上密码改回去）。**建表后调用**（`init_schema` 之后）。
pub async fn ensure_initial_admin() -> bool {
    let existing: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user WHERE roles LIKE '%admin%'")
        .fetch_one(get_db_pool().await)
        .await
        .unwrap_or(0);
    if existing > 0 {
        return false;
    }

    let (username, password) = INITIAL_ADMIN
        .get()
        .cloned()
        .unwrap_or_else(|| ("admin".to_string(), "123456".to_string()));
    let linux_user = zap_proto::linux_username(&username);
    let home_dir = format!("/home/{linux_user}");
    // bcrypt 在运行时生成（避免 $2y$ 前缀兼容问题）
    let hashed =
        bcrypt::hash(&password, bcrypt::DEFAULT_COST).expect("failed to hash admin password");
    let now = chrono::Utc::now().timestamp();

    sqlx::query(
        "INSERT INTO user (username, home_dir, linux_user, password, email, nickname, phone, last_login_time, last_login_ip, status, roles, permissions, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, 'admin', '', ?, ?)",
    )
    .bind(&username)
    .bind(&home_dir)
    .bind(&linux_user)
    .bind(&hashed)
    .bind(format!("{username}@demo.zap.cn"))
    .bind(&username)
    .bind("")
    .bind(now)
    .bind("127.0.0.1")
    .bind(now)
    .bind(now)
    .execute(get_db_pool().await)
    .await
    .unwrap();
    info!("初始管理员已创建：{username}（Linux 账号 {linux_user}，家目录 {home_dir}）");
    true
}

// packages（套餐）

/// 套餐（Packages）：创建客户时选用的资源套餐（对齐 cPanel/WHM 的 Packages）。
/// - owner_id = 0：全局套餐（admin 维护，所有人可用）
/// - owner_id != 0：reseller 自建套餐，仅创建者自己可用
/// - 限制项：磁盘配额 / 最大站点数 / 单站点域名数 / 月流量（仅记录）/ MySQL 与 MariaDB 库数 /
///   PostgreSQL 库数 / FTP 用户数 / FPM 规格模板 / SSH 终端开关
/// - 能力项：allow_php（PHP 站点，默认开放）/ allow_proxy（普通用户可用反向代理）/
///   allow_docker（容器，默认关闭，且**仅在运行时为 Podman 时**对普通用户生效）；
///   已对全部用户开放（home 目录内任意目录可选）
/// - 数值 0 表示「不限」
async fn init_packages_table() {
    let pool = get_db_pool().await;
    let _ = pool
        .execute(
            r#"
    CREATE TABLE IF NOT EXISTS packages (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        name VARCHAR(64) UNIQUE NOT NULL,
        remark TEXT NOT NULL DEFAULT '',
        disk_quota_mb INTEGER NOT NULL DEFAULT 0,
        max_sites INTEGER NOT NULL DEFAULT 0,
        max_domains INTEGER NOT NULL DEFAULT 0,
        max_bandwidth_mb INTEGER NOT NULL DEFAULT 0,
        max_mysql_dbs INTEGER NOT NULL DEFAULT 0,
        max_pgsql_dbs INTEGER NOT NULL DEFAULT 0,
        max_ftp_users INTEGER NOT NULL DEFAULT 0,
        fpm_spec_ref TEXT NOT NULL DEFAULT '',
        allow_ssh INTEGER NOT NULL DEFAULT 0,
        allow_terminal INTEGER NOT NULL DEFAULT 0,
        allow_proxy INTEGER NOT NULL DEFAULT 0,
        allow_php INTEGER NOT NULL DEFAULT 1,
        allow_docker INTEGER NOT NULL DEFAULT 0,
        allow_waf INTEGER NOT NULL DEFAULT 0,
        allow_apps INTEGER NOT NULL DEFAULT 0,
        app_types TEXT NOT NULL DEFAULT '',
        max_apps INTEGER NOT NULL DEFAULT 0,
        app_port_span INTEGER NOT NULL DEFAULT 0,
        app_max_total INTEGER NOT NULL DEFAULT 0,
        owner_id INTEGER NOT NULL DEFAULT 0,
        status INTEGER NOT NULL DEFAULT 1,
        created_at INTEGER,
        updated_at INTEGER
    );"#,
        )
        .await;

    // 默认套餐：全局（owner_id=0）启用（status=1），资源全「不限」(0)。
    // 列对齐 + 每个能力开关单独成行并带注释，方便增改与开关功能；
    // 末尾 WHERE 保证幂等：仅当库里还没有「默认套餐」时才插入（重复启动不报错/不重复）。
    let seed = r#"
    INSERT INTO packages (
        name, remark,
        -- ── resources quota (0 = unlimited) ──
        disk_quota_mb, max_sites, max_domains, max_bandwidth_mb,
        max_mysql_dbs, max_pgsql_dbs, max_ftp_users,
        fpm_spec_ref,
        -- ── feature ( 0 = deny / 1 = allow)──
        allow_ssh,
        allow_terminal,
        allow_proxy,
        allow_php,
        allow_docker,          -- beta: only run when podman is available
        allow_waf,
        allow_apps,
        -- ── App Types ( empty = unlimited ; number 0 = unlimited ) ──
        app_types, max_apps, app_port_span, app_max_total,
        -- ── owner_id / status ──
        owner_id, status, created_at, updated_at
    )
    SELECT
        'Default Package',
        'unlimited disk, unlimited sites, unlimited domains, unlimited databases and FTP accounts, allow SSH terminal, PHP sites and site WAF (reverse proxy, container default disabled, can be enabled in "edit package"); custom directories are fully open',
        0, 0, 0, 0,            -- disk_quota_mb / max_sites / max_domains / max_bandwidth_mb
        0, 0, 0,               -- max_mysql_dbs / max_pgsql_dbs / max_ftp_users
        '',                    -- fpm_spec_ref   : default
        0,                     -- allow_ssh      : SSH Terminal
        0,                     -- allow_terminal : local terminal (own Linux account)
        0,                     -- allow_proxy    : reverse proxy (upstream / location)
        1,                     -- allow_php      : PHP sites
        0,                     -- allow_docker   : containers
        1,                     -- allow_waf      : site WAF / rate limiting / concurrent limiting
        0,                     -- allow_apps     : application hosting
        '', 0, 0, 0,           -- app_types / max_apps / app_port_span / app_max_total
        0, 1,                  -- owner_id=0 Global Package;status=1 Enabled
        strftime('%s','now'), strftime('%s','now')
    WHERE NOT EXISTS (SELECT 1 FROM packages WHERE name = 'Default Package');
   "#;
    if let Err(e) = sqlx::query(seed).execute(pool).await {
        eprintln!("播种默认套餐失败（可忽略，重复启动会触发唯一约束）: {e}");
    }

    // 老库升级：本地终端能力列（新库由上面的 CREATE TABLE 带上）
    ensure_column("packages", "allow_terminal", "INTEGER NOT NULL DEFAULT 0").await;
}

// nginx_stream（四层转发）

/// 四层转发规则（Nginx `stream { }`）：监听端口 → 后端地址。
///
/// 端口组合唯一（同一 IP + 端口 + 协议只能有一条），否则 `nginx -t` 会因
/// 重复监听失败，面板这边提前挡掉。
///
/// 两种模式：
/// - `basic`：面板按字段渲染 `upstream` + `server`（覆盖常用参数：多后端、
///   超时、listen 参数、TLS 终止、`ssl_preread`）；
/// - `advanced`：`raw` 里直接写 stream 块内的任意配置（`map` / 多个 `upstream`
///   / 自定义 `server`），面板原样插入，适合 SNI 分流这类复杂写法。
async fn init_nginx_stream_table() {
    if table_exists("nginx_stream").await {
        return;
    }
    let sql = r#"
    CREATE TABLE nginx_stream (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        name VARCHAR(64) UNIQUE NOT NULL,
        listen_ip TEXT NOT NULL DEFAULT '0.0.0.0',
        listen_port INTEGER NOT NULL,
        protocol TEXT NOT NULL DEFAULT 'tcp',
        target_host TEXT NOT NULL,
        target_port INTEGER NOT NULL,
        -- basic / advanced：advanced 时下面的结构化字段不参与渲染，改用 raw
        mode TEXT NOT NULL DEFAULT 'basic',
        -- advanced：stream 块内的整段自定义配置（upstream / map / server…）
        raw TEXT NOT NULL DEFAULT '',
        -- basic：single = 直接 proxy_pass 到单个后端；group = 生成 upstream 负载组
        backend_mode TEXT NOT NULL DEFAULT 'group',
        -- basic：多后端（负载组），一行一个 `host:port[ 参数]`；
        -- 为空则用 target_host/target_port 作为组内唯一成员
        targets TEXT NOT NULL DEFAULT '',
        -- basic：listen 附加参数（reuseport / ssl / backlog=1024 …）
        listen_opts TEXT NOT NULL DEFAULT '',
        proxy_connect_timeout TEXT NOT NULL DEFAULT '',
        proxy_timeout TEXT NOT NULL DEFAULT '',
        -- UDP 等无连接场景要等几个响应包；0 = 不输出该指令
        proxy_responses INTEGER NOT NULL DEFAULT 0,
        -- 监听侧 TLS 终止（后端走明文）
        ssl_enable INTEGER NOT NULL DEFAULT 0,
        ssl_certificate TEXT NOT NULL DEFAULT '',
        ssl_certificate_key TEXT NOT NULL DEFAULT '',
        ssl_protocols TEXT NOT NULL DEFAULT '',
        ssl_ciphers TEXT NOT NULL DEFAULT '',
        -- 从证书库（ssl_cert）选证书：选了就用它落盘出的文件，优先于上面的手工路径
        ssl_certificate_id INTEGER NOT NULL DEFAULT 0,
        -- SNI 预读：配合 map 出的变量做分流
        ssl_preread INTEGER NOT NULL DEFAULT 0,
        -- 自定义 proxy_pass 目标（如 `$backend`），为空则用本规则的 upstream
        proxy_pass TEXT NOT NULL DEFAULT '',
        -- basic：server 块内追加的自定义指令（整段原样插入）
        extra TEXT NOT NULL DEFAULT '',
        remark TEXT NOT NULL DEFAULT '',
        status INTEGER NOT NULL DEFAULT 1,
        created_at INTEGER,
        updated_at INTEGER
    );
    CREATE UNIQUE INDEX IF NOT EXISTS idx_nginx_stream_port
        ON nginx_stream(listen_ip, listen_port, protocol);
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

/// 四层转发的**全局自定义片段**：`resolver` / `map` / 自定义 `upstream` /
/// `log_format` 这类要写在 `stream { }` 顶层、又不属于某条规则的指令。
///
/// 单行表（id 恒为 1），没有内容时渲染时整段跳过。
async fn init_nginx_stream_global_table() {
    if table_exists("nginx_stream_global").await {
        return;
    }
    let sql = r#"
    CREATE TABLE nginx_stream_global (
        id INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
        content TEXT NOT NULL DEFAULT '',
        updated_at INTEGER
    );
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

// monitor

async fn init_system_monitor_table_schema() {
    if table_exists("system_stats").await {
        return;
    }
    let sql_script = r#"
    CREATE TABLE system_stats (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        loadavg_one REAL,
        loadavg_five REAL,
        loadavg_fifteen REAL,
        cpu_usage REAL,
        memory_usage REAL,
        swap_usage REAL,
        created_at BIGINT
    )
    "#;
    let _ = get_db_pool().await.execute(sql_script).await;
}

/// 监控历史查询按 created_at 范围过滤 + 分桶聚合：这两张表没有索引的话，
/// 一次 30 天范围查询就是 ~26 万行全表扫描（原始数据 10s 一条），
/// 表现就是「切换时间范围没反应，隔一会数据才跳出来」。
async fn init_monitor_indexes() {
    let pool = get_db_pool().await;
    let _ = pool
        .execute("CREATE INDEX IF NOT EXISTS idx_system_stats_created ON system_stats(created_at)")
        .await;
    let _ = pool
        .execute(
            "CREATE INDEX IF NOT EXISTS idx_networks_stats_created ON networks_stats(created_at)",
        )
        .await;
}

async fn init_system_monitor_networks_table_schema() {
    if table_exists("networks_stats").await {
        return;
    }
    let sql_script = r#"
    CREATE TABLE networks_stats (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        name TEXT,
        received BIGINT,
        transmitted BIGINT,
        errors_on_received BIGINT,
        errors_on_transmitted BIGINT,
        packets_received BIGINT,
        packets_transmitted BIGINT,
        total_received BIGINT,
        total_transmitted BIGINT,
        total_packets_received BIGINT,
        total_packets_transmitted BIGINT,
        total_errors_on_received BIGINT,
        total_errors_on_transmitted BIGINT,
        ipaddrs TEXT,
        created_at BIGINT
    )
    "#;
    let _ = get_db_pool().await.execute(sql_script).await;
}

// multi-node

/// 受管节点注册表 + 节点指标时序表。
///
/// 设计要点：
/// - `api_token` 存密文（与 `ssh_connections.password` 同一套 `crypto`），
///   接口永不回传原文，只回传 `has_token` 标记；
/// - 静态信息（OS/主机名/核数/内存总量/磁盘明细）缓存在 `nodes`，
///   `node_stats` 只存随时间变化的百分比，时序表保持窄行；
/// - 历史曲线由**主控**每 15s 采样写入，因此查询不需要访问节点，
///   也不要求节点开放 `Required::Admin` 的 `/system/status`。
async fn init_node_tables() {
    let pool = get_db_pool().await;
    if !table_exists("nodes").await {
        let _ = pool
            .execute(
                r#"
    CREATE TABLE nodes (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL,
        base_url TEXT NOT NULL,
        api_token TEXT NOT NULL,
        remark TEXT NOT NULL DEFAULT '',
        insecure_tls INTEGER NOT NULL DEFAULT 1,
        status INTEGER NOT NULL DEFAULT 1,
        online INTEGER NOT NULL DEFAULT 0,
        last_seen BIGINT NOT NULL DEFAULT 0,
        last_error TEXT NOT NULL DEFAULT '',
        os_name TEXT NOT NULL DEFAULT '',
        host_name TEXT NOT NULL DEFAULT '',
        version TEXT NOT NULL DEFAULT '',
        public_ip TEXT NOT NULL DEFAULT '',
        uptime TEXT NOT NULL DEFAULT '',
        cpu_num INTEGER NOT NULL DEFAULT 0,
        memory_total_b BIGINT NOT NULL DEFAULT 0,
        disk_total_b BIGINT NOT NULL DEFAULT 0,
        disk_json TEXT NOT NULL DEFAULT '[]',
        group_id INTEGER NOT NULL DEFAULT 0,
        owner_id INTEGER NOT NULL DEFAULT 0,
        cred_issued_at BIGINT NOT NULL DEFAULT 0,
        cred_expires_at BIGINT NOT NULL DEFAULT 0,
        cred_issued_by TEXT NOT NULL DEFAULT '',
        top_processes TEXT NOT NULL DEFAULT '[]',
        top_processes_error TEXT NOT NULL DEFAULT '',
        created_at BIGINT,
        updated_at BIGINT
    )
    "#,
            )
            .await;
    }
    // 存量库补列：新装库已在 CREATE TABLE 里带齐，这里对老库幂等 ALTER。
    // 0 / 空串是「未分组 / 管理员公有 / 签发时间未知」的安全默认值。
    for (column, decl) in [
        ("group_id", "INTEGER NOT NULL DEFAULT 0"),
        ("owner_id", "INTEGER NOT NULL DEFAULT 0"),
        ("cred_issued_at", "BIGINT NOT NULL DEFAULT 0"),
        ("cred_expires_at", "BIGINT NOT NULL DEFAULT 0"),
        ("cred_issued_by", "TEXT NOT NULL DEFAULT ''"),
        ("top_processes", "TEXT NOT NULL DEFAULT '[]'"),
        ("top_processes_error", "TEXT NOT NULL DEFAULT ''"),
    ] {
        ensure_column("nodes", column, decl).await;
    }
    if !table_exists("node_groups").await {
        let _ = pool
            .execute(
                r#"
    CREATE TABLE node_groups (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL UNIQUE,
        sort_order INTEGER NOT NULL DEFAULT 0,
        created_at BIGINT NOT NULL DEFAULT 0
    )
    "#,
            )
            .await;
    }
    if !table_exists("node_alert_events").await {
        let _ = pool
            .execute(
                r#"
    CREATE TABLE node_alert_events (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        node_id INTEGER NOT NULL,
        node_name TEXT NOT NULL DEFAULT '',
        kind TEXT NOT NULL,
        message TEXT NOT NULL DEFAULT '',
        created_at BIGINT NOT NULL DEFAULT 0
    )
    "#,
            )
            .await;
    }
    if !table_exists("node_stats").await {
        let _ = pool
            .execute(
                r#"
    CREATE TABLE node_stats (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        node_id INTEGER NOT NULL,
        cpu_usage REAL,
        memory_usage REAL,
        swap_usage REAL,
        disk_usage REAL,
        loadavg_one REAL,
        loadavg_five REAL,
        loadavg_fifteen REAL,
        net_rx_bps REAL NOT NULL DEFAULT 0,
        net_tx_bps REAL NOT NULL DEFAULT 0,
        created_at BIGINT
    )
    "#,
            )
            .await;
    }
    for (column, decl) in [
        ("net_rx_bps", "REAL NOT NULL DEFAULT 0"),
        ("net_tx_bps", "REAL NOT NULL DEFAULT 0"),
    ] {
        ensure_column("node_stats", column, decl).await;
    }
    // 大屏与下钻曲线都按 (node_id, created_at) 过滤 + 分桶，缺索引就是全表扫
    let _ = pool
        .execute("CREATE UNIQUE INDEX IF NOT EXISTS idx_nodes_name ON nodes(name)")
        .await;
    let _ = pool
        .execute("CREATE UNIQUE INDEX IF NOT EXISTS idx_nodes_url ON nodes(base_url)")
        .await;
    let _ = pool
        .execute(
            "CREATE INDEX IF NOT EXISTS idx_node_stats_node_time \
             ON node_stats(node_id, created_at)",
        )
        .await;
    let _ = pool
        .execute("CREATE INDEX IF NOT EXISTS idx_nodes_group ON nodes(group_id)")
        .await;
    let _ = pool
        .execute("CREATE INDEX IF NOT EXISTS idx_nodes_owner ON nodes(owner_id)")
        .await;
    let _ = pool
        .execute(
            "CREATE INDEX IF NOT EXISTS idx_node_alert_events_time \
             ON node_alert_events(created_at)",
        )
        .await;
}

// roles

async fn init_roles_table() {
    if table_exists("roles").await {
        return;
    }
    let sql = r#"
    CREATE TABLE roles (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        name VARCHAR(64) UNIQUE NOT NULL,
        role_key VARCHAR(64) UNIQUE NOT NULL,
        description TEXT DEFAULT '',
        status INTEGER DEFAULT 1,
        created_at INTEGER,
        updated_at INTEGER
    );
    INSERT INTO roles (name, role_key, description, status, created_at, updated_at)
    VALUES ('Administrator', 'admin', 'System Administrator', 1, strftime('%s','now'), strftime('%s','now'));
    INSERT INTO roles (name, role_key, description, status, created_at, updated_at)
    VALUES ('User', 'user', 'Regular User', 1, strftime('%s','now'), strftime('%s','now'));
    INSERT INTO roles (name, role_key, description, status, created_at, updated_at)
    VALUES ('Reseller', 'reseller', 'Reseller', 1, strftime('%s','now'), strftime('%s','now'));
    INSERT INTO roles (name, role_key, description, status, created_at, updated_at)
    VALUES ('Demo', 'demo', 'Demo', 1, strftime('%s','now'), strftime('%s','now'));
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

// menus

/// 建表 + 播种菜单（仅新建库）。
///
/// 种子是 [`menu_seed::MENU_SEEDS`] 那张结构化清单：id 由 SQLite 自增、父子用
/// name 关联、隐藏 / 停用 / feature 都写在种子里（最终形态，不用再靠 UPDATE 收敛）。
/// 返回 `name → id`，交给 [`init_role_menus_table`] 生成授权。
async fn init_menus_table() -> HashMap<String, i64> {
    if table_exists("menus").await {
        return HashMap::new();
    }
    let sql = r#"
    CREATE TABLE menus (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        parent_id INTEGER DEFAULT 0,
        -- name 同时是前端路由名与种子的逻辑键：父子关联靠它，故唯一
        name VARCHAR(64) NOT NULL UNIQUE,
        path VARCHAR(128) NOT NULL DEFAULT '',
        component VARCHAR(256) DEFAULT '',
        redirect VARCHAR(128) DEFAULT '',
        type VARCHAR(16) NOT NULL DEFAULT 'menu',
        title VARCHAR(64) NOT NULL DEFAULT '',
        icon VARCHAR(64) DEFAULT '',
        hidden INTEGER DEFAULT 0,
        keep_alive INTEGER DEFAULT 0,
        affix INTEGER DEFAULT 0,
        -- 环境能力门禁：空串=常显；'docker' 等表示仅在该能力可用时才下发
        -- （见 zap::feature）。控制的是「能不能用」，与人工开关 hidden 无关。
        feature TEXT NOT NULL DEFAULT '',
        roles TEXT DEFAULT '',
        sort_order INTEGER DEFAULT 0,
        status INTEGER DEFAULT 1,
        created_at INTEGER,
        updated_at INTEGER
    );
    "#;
    let pool = get_db_pool().await;
    let _ = pool.execute(sql).await;
    menu_seed::seed_menus(pool).await
}

/// 清理旧库里已下线的 Zap Pro 菜单及其角色 / 用户授权（幂等，每次启动执行）。
async fn remove_legacy_pro_menus() {
    let pool = get_db_pool().await;
    let sqls: [&str; 3] = [
        "DELETE FROM role_menus WHERE menu_id IN \
         (SELECT id FROM menus WHERE name IN ('pro','pro-dash','pro-cluster','pro-license'))",
        "DELETE FROM user_menus WHERE menu_id IN \
         (SELECT id FROM menus WHERE name IN ('pro','pro-dash','pro-cluster','pro-license'))",
        "DELETE FROM menus WHERE name IN ('pro','pro-dash','pro-cluster','pro-license')",
    ];
    for sql in sqls {
        if let Err(e) = sqlx::query(sql).execute(pool).await {
            warn!("清理旧版 Pro 菜单失败: {e}");
        }
    }
}

/// 菜单更名：「多节点」→「集群」（backfill 只插新行、不碰已有标题，改名要单独补一刀）。
///
/// WHERE 里带上 `title = '多节点'`：管理员把标题改成别的名字说明有自己的用意，
/// 不能被升级悄悄覆盖回去。
async fn rename_cluster_menu() {
    let pool = get_db_pool().await;
    if let Err(e) =
        sqlx::query("UPDATE menus SET title = '集群' WHERE name = 'cluster' AND title = '多节点'")
            .execute(pool)
            .await
    {
        warn!("菜单更名「多节点」→「集群」失败: {e}");
    }
}

/// 给存量库的集群菜单补上 `feature = 'cluster'` 门禁（新库由种子直接带上）。
///
/// 条件里带 `feature = ''`：管理员若已给这条菜单设过别的门禁，说明是他自己的安排，
/// 升级不能悄悄改掉。三个 name 都写上是必要的——`cluster` 是目录、摘掉它整棵子树
/// 就不显示，但「菜单管理」页会逐条列出门禁状态，子菜单留着空字符串会让人以为
/// 它们各自不受开关约束（与 docker / mysql 组的既有做法一致）。
async fn tag_cluster_menu_feature() {
    let pool = get_db_pool().await;
    if let Err(e) = sqlx::query(
        "UPDATE menus SET feature = 'cluster' \
         WHERE name IN ('cluster', 'cluster-monitor', 'cluster-nodes') AND feature = ''",
    )
    .execute(pool)
    .await
    {
        warn!("集群菜单补打功能门禁标记失败: {e}");
    }
}

/// 给存量库的客户管理菜单补上 `feature = 'reseller'` 门禁（新库由种子直接带上）。
/// 理由同 [`tag_cluster_menu_feature`]：只动 `feature = ''` 的行，父目录与子菜单都要列上。
/// 没显式设置过开关时库里已有客户就照常显示，所以老的多租户实例升级后入口不变。
async fn tag_reseller_menu_feature() {
    let pool = get_db_pool().await;
    if let Err(e) = sqlx::query(
        "UPDATE menus SET feature = 'reseller' \
         WHERE name IN ('reseller-users', 'reseller-users-index', 'reseller-packages', \
                        'reseller-account', 'notify-templates', 'notify-broadcast') \
           AND feature = ''",
    )
    .execute(pool)
    .await
    {
        warn!("客户管理菜单补打功能门禁标记失败: {e}");
    }
}

/// `go` / `rust` 类型已下线，编译型应用统一走 `generic`（构建命令 + 产物当启动命令）。
///
/// 存量行必须迁：不迁的话 systemd unit 照跑，但面板上重新部署 / Git 更新会被执行端
/// 那句「不支持的应用类型」拒掉，等于把在跑的应用变成改不动的历史记录。
/// 迁移只改类型名，并把原先由 `entry` 推导的启动命令显式落到 `command` 上
/// （口径同执行端 `default_command`：绝对路径原样、相对路径补 `./`）；
/// workdir、构建命令、端口、挂载点都不动，重渲染出来的 ExecStart 与迁移前一致。
async fn migrate_retired_app_types() {
    let pool = get_db_pool().await;
    let retyped = match sqlx::query(
        "UPDATE site_apps SET app_type = 'generic' WHERE app_type IN ('go', 'rust')",
    )
    .execute(pool)
    .await
    {
        Ok(r) => r.rows_affected(),
        Err(e) => {
            warn!("应用类型迁移（go / rust → generic）失败: {e}");
            return;
        }
    };
    if retyped > 0 {
        // 类型已经改了，按 generic 找；启动命令为空的话执行端会拿 entry 兜底，
        // 这里显式落库是为了让面板上看得见真正会执行的命令
        if let Err(e) = sqlx::query(
            "UPDATE site_apps SET command = CASE \
                WHEN substr(entry, 1, 1) = '/' THEN entry \
                ELSE './' || CASE WHEN substr(entry, 1, 2) = './' THEN substr(entry, 3) \
                                  ELSE entry END \
             END \
             WHERE app_type = 'generic' AND command = '' AND entry <> ''",
        )
        .execute(pool)
        .await
        {
            warn!("补写迁移应用的启动命令失败: {e}");
        }
        info!("应用类型迁移: {retyped} 个 go / rust 应用改为通用部署");
    }

    // 套餐白名单里的 go / rust 换成 generic：直接删会让「只勾了 Go 的套餐」变成
    // 空 = 不限，反而放宽了配额；换成通用正好是这类套餐想要的效果（自己填编译命令）。
    let pkgs: Vec<(i64, String)> = match sqlx::query_as(
        "SELECT id, app_types FROM packages \
             WHERE app_types LIKE '%go%' OR app_types LIKE '%rust%'",
    )
    .fetch_all(pool)
    .await
    {
        Ok(v) => v,
        Err(e) => {
            warn!("套餐应用类型迁移失败: {e}");
            return;
        }
    };
    for (id, raw) in pkgs {
        let mut out: Vec<String> = Vec::new();
        for t in raw.split(',').map(|s| s.trim()) {
            let t = if t == "go" || t == "rust" {
                "generic"
            } else {
                t
            };
            if !t.is_empty() && !out.iter().any(|x| x == t) {
                out.push(t.to_string());
            }
        }
        let joined = out.join(",");
        if joined != raw
            && let Err(e) = sqlx::query("UPDATE packages SET app_types = ? WHERE id = ?")
                .bind(&joined)
                .bind(id)
                .execute(pool)
                .await
        {
            warn!("套餐 #{id} 应用类型迁移失败: {e}");
        }
    }
}

// role_menus

/// 角色 → 菜单授权（仅新建库）。
///
/// 授权集合来自菜单种子的 `roles` 字段（见 [`menu_seed::seed_role_menus`]）：
/// 角色按 role_key、菜单按 name 解析 id，不再手写数字对，也就不会出现
/// 「菜单加了、授权忘了」的孤儿入口。
async fn init_role_menus_table(menu_ids: &HashMap<String, i64>) {
    if table_exists("role_menus").await {
        return;
    }
    let sql = r#"
    CREATE TABLE role_menus (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        role_id INTEGER NOT NULL,
        menu_id INTEGER NOT NULL,
        UNIQUE(role_id, menu_id)
    );
    "#;
    let pool = get_db_pool().await;
    let _ = pool.execute(sql).await;
    menu_seed::seed_role_menus(pool, menu_ids).await;
}

// user_menus（用户级菜单例外）

/// 单用户的菜单例外：在「角色 → role_menus」之外，单独给某个人放行的侧边栏入口。
///
/// 与 `role_menus` 同构，只是作用域从「一类用户」收窄到「一个人」：给个别成员 /
/// 客户开小灶（例如把隐藏入口只对他显示）时，不必为此新建一个角色。
///
/// **只影响菜单渲染**，不是请求级鉴权依据（安全边界仍在 `routers::access`）——
/// 勾了菜单但缺 `*:view` / `*:edit` 权限点，页面照样会 403。
async fn init_user_menus_table() {
    let pool = get_db_pool().await;
    let sql = r#"
    CREATE TABLE IF NOT EXISTS user_menus (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        user_id INTEGER NOT NULL,
        menu_id INTEGER NOT NULL,
        created_at BIGINT,
        UNIQUE(user_id, menu_id)
    )
    "#;
    let _ = pool.execute(sql).await;
    let _ = pool
        .execute("CREATE INDEX IF NOT EXISTS idx_user_menus_user ON user_menus(user_id)")
        .await;
    let _ = pool
        .execute("CREATE INDEX IF NOT EXISTS idx_user_menus_menu ON user_menus(menu_id)")
        .await;
}

// role_permissions（动作级权限点）

/// 角色 → 权限点（`{ns}:view` / `{ns}:edit`）。
///
/// 与 `role_menus` 的区别：`role_menus` 只决定**前端菜单渲染**，
/// 这里才是**请求级鉴权**的依据（见 `routers::access`）。
///
/// 种子数据直接由 `access` 的权限矩阵推导：内置角色升级前后的可达范围完全一致，
/// 不会出现「加了权限校验后普通用户被锁死」的情况。新增自定义角色默认无权限，
/// 需管理员在「角色权限」中显式勾选（fail-closed）。
async fn init_role_permissions_table() {
    if !table_exists("role_permissions").await {
        let sql = r#"
    CREATE TABLE role_permissions (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        role_id INTEGER NOT NULL,
        perm_key VARCHAR(64) NOT NULL,
        UNIQUE(role_id, perm_key)
    );
    CREATE INDEX idx_role_permissions_role ON role_permissions(role_id);
    "#;
        let _ = get_db_pool().await.execute(sql).await;
    }

    // 建表与补齐分开：权限矩阵新增模块（如 database）后，老安装的内置角色
    // 也要拿到对应权限点，否则新功能对老用户直接 403。
    sync_builtin_role_permissions().await;
}

/// 把内置角色的权限点补齐到「权限矩阵推导出的默认值」。
///
/// 内置角色（admin/reseller/user/demo）属于系统定义，权限随代码升级而扩展；
/// 只做 INSERT OR IGNORE —— 只补缺失的权限点，不会删除管理员额外授予的权限点。
/// 自定义角色不受影响（保持 fail-closed，需管理员在「角色权限」中显式勾选）。
async fn sync_builtin_role_permissions() {
    let pool = get_db_pool().await;
    let roles: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, role_key FROM roles WHERE role_key IN ('admin','reseller','user','demo')",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    for (role_id, role_key) in roles {
        for perm in crate::routers::access::default_permissions_for(&role_key) {
            let _ = sqlx::query(
                "INSERT OR IGNORE INTO role_permissions (role_id, perm_key) VALUES (?, ?)",
            )
            .bind(role_id)
            .bind(perm)
            .execute(pool)
            .await;
        }
    }
}

// audit logs

async fn init_audit_table() {
    if !table_exists("audit_logs").await {
        let sql = r#"
        CREATE TABLE audit_logs (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL DEFAULT 0,
            username VARCHAR(128) NOT NULL DEFAULT '',
            action VARCHAR(64) NOT NULL DEFAULT '',
            target TEXT NOT NULL DEFAULT '',
            detail TEXT NOT NULL DEFAULT '',
            ip VARCHAR(64) NOT NULL DEFAULT '',
            result VARCHAR(16) NOT NULL DEFAULT '',
            user_agent VARCHAR(512) NOT NULL DEFAULT '',
            created_at INTEGER
        );
        CREATE INDEX idx_audit_logs_action ON audit_logs(action);
        CREATE INDEX idx_audit_logs_user ON audit_logs(username);
        CREATE INDEX idx_audit_logs_created ON audit_logs(created_at);
        "#;
        let _ = get_db_pool().await.execute(sql).await;
    }
}

// login attempt lockout

async fn init_login_attempts_table() {
    if table_exists("login_attempts").await {
        return;
    }
    let sql = r#"
    CREATE TABLE login_attempts (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        username VARCHAR(128) NOT NULL DEFAULT '',
        ip VARCHAR(64) NOT NULL DEFAULT '',
        failed_count INTEGER NOT NULL DEFAULT 0,
        locked_until INTEGER NOT NULL DEFAULT 0,
        updated_at INTEGER,
        UNIQUE(username, ip)
    );
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

// login history

async fn init_login_history_table() {
    if table_exists("login_history").await {
        return;
    }
    let sql = r#"
    CREATE TABLE login_history (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        user_id INTEGER NOT NULL DEFAULT 0,
        username VARCHAR(128) NOT NULL DEFAULT '',
        ip VARCHAR(64) NOT NULL DEFAULT '',
        -- user_agent：登录来源（浏览器 / 设备），失败记录同样留存便于追溯
        user_agent TEXT NOT NULL DEFAULT '',
        -- status：success | failed | 2fa_failed
        status VARCHAR(32) NOT NULL DEFAULT '',
        created_at INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX idx_login_history_user ON login_history(user_id, created_at);
    CREATE INDEX idx_login_history_created ON login_history(created_at);
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

// hourly aggregated monitoring stats

async fn init_hourly_stats_tables() {
    if !table_exists("system_stats_hourly").await {
        let sql = r#"
        CREATE TABLE system_stats_hourly (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            hour_start INTEGER NOT NULL,
            avg_loadavg_one REAL,
            avg_cpu_usage REAL,
            max_cpu_usage REAL,
            avg_memory_usage REAL,
            max_memory_usage REAL,
            avg_swap_usage REAL,
            UNIQUE(hour_start)
        );
        "#;
        let _ = get_db_pool().await.execute(sql).await;
    }
    if !table_exists("networks_stats_hourly").await {
        let sql = r#"
        CREATE TABLE networks_stats_hourly (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            hour_start INTEGER NOT NULL,
            avg_received REAL,
            avg_transmitted REAL,
            max_received REAL,
            max_transmitted REAL,
            UNIQUE(name, hour_start)
        );
        "#;
        let _ = get_db_pool().await.execute(sql).await;
    }
}

// appstore

// cron（脚本/自动化：计划任务）已改为 data/users/<user>/cron-jobs.yaml

// appstore

/// 通用任务队列表 `task_queue`。
///
/// 这张表最早只服务应用商店的安装任务，现在 Docker 构建、家目录备份、系统升级、
/// 计划任务都在往里登记，因此表名与用途对齐为 `task_queue`。
/// 改表结构一律直接改下面的 `CREATE TABLE`（开发阶段不做存量库兼容，需 `--reset-db`）。
async fn init_task_queue_table() {
    if table_exists("task_queue").await {
        return;
    }
    let sql = r#"
    CREATE TABLE task_queue (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        task_id TEXT NOT NULL UNIQUE,
        -- kind：任务大类（appstore / docker / backup / system / cron / crontab / site / script），
        --   管理页按它分组展示；action 是类内的具体动作（install / image_build / ...）
        kind TEXT NOT NULL DEFAULT 'appstore',
        action TEXT NOT NULL DEFAULT '',
        -- pkg：任务对象（包名 / 镜像名 / 脚本路径 / 备份目标），由各 kind 自行解释
        pkg TEXT NOT NULL DEFAULT '',
        username TEXT NOT NULL DEFAULT '',
        -- status：pending（排队等并发槽）/ running / success / failed / canceled
        status TEXT NOT NULL DEFAULT 'running',
        exit_code INTEGER NOT NULL DEFAULT -1,
        log_path TEXT NOT NULL DEFAULT '',
        -- 归属键：同一次触发（如某个计划任务）的多次运行串在一起，
        --   "cron:<username>:<id>" | "crontab:<username>:<id>" | "docker-build:<username>"；
        --   空串表示手动触发。改表结构直接改这里（列直接写进 CREATE TABLE）。
        job_key TEXT NOT NULL DEFAULT '',
        -- 并发互斥组 + 组内并行上限：group_key 相同且 group_limit>0 时，
        --   组内同时处于 pending/running 的任务不得超过 group_limit
        --   （如应用商店编译全局只允许 1 个：group_key='appstore:compile', limit=1）。
        --   超出上限的登记为 pending，由调度器在前一个结束后放行。0 = 不限制。
        group_key TEXT NOT NULL DEFAULT '',
        group_limit INTEGER NOT NULL DEFAULT 0,
        -- 管理页展示用：人类可读标题与进度（0-100，-1 = 不适用）
        title TEXT NOT NULL DEFAULT '',
        progress INTEGER NOT NULL DEFAULT -1,
        -- control：控制指令（''=无 / 'cancel'=请求取消 / 'pause'=请求暂停），
        --   由管理页写入，执行侧（zapexec）读取并执行，执行后清空
        control TEXT NOT NULL DEFAULT '',
        -- payload：排队任务的启动参数（序列化后的 zapexec 请求）。
        --   排队任务要等前一个结束才启动，那时 HTTP 请求早已返回，
        --   只有把"该干什么"落库，调度器才知道怎么把它跑起来。
        payload TEXT NOT NULL DEFAULT '',
        started_at INTEGER NOT NULL DEFAULT 0,
        finished_at INTEGER NOT NULL DEFAULT 0,
        updated_at INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX idx_task_queue_started ON task_queue(started_at);
    CREATE INDEX idx_task_queue_job ON task_queue(job_key, started_at);
    CREATE INDEX idx_task_queue_group ON task_queue(group_key, status);
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

// ip_pool（IP 池管理）

async fn init_ip_pool_table() {
    if !table_exists("ip_pool").await {
        let sql = r#"
        CREATE TABLE ip_pool (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            address TEXT NOT NULL UNIQUE,
            version INTEGER NOT NULL DEFAULT 4,
            ip_type TEXT NOT NULL DEFAULT 'shared',
            reserved INTEGER NOT NULL DEFAULT 0,
            -- owner_id：归属用户（0 = 未分配 / 系统持有）
            owner_id INTEGER NOT NULL DEFAULT 0,
            remark TEXT NOT NULL DEFAULT '',
            created_at INTEGER,
            updated_at INTEGER
        );
        "#;
        let _ = get_db_pool().await.execute(sql).await;
    }
}

// site（用户站点管理）

async fn init_site_table() {
    // 仅当 site 表不存在时才建表（已存在的库跳过，避免破坏存量数据）
    if !table_exists("site").await {
        let sql = r#"
        -- 站点主表：一个站点可绑定多个域名 / 多个 IP（见 site_domain / site_ip）
        CREATE TABLE site (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL DEFAULT 0,
            name TEXT NOT NULL DEFAULT '',
            php_instance TEXT NOT NULL DEFAULT '',
            vhost_state TEXT NOT NULL DEFAULT 'pending',
            vhost_error TEXT NOT NULL DEFAULT '',
            vhost_synced_at INTEGER NOT NULL DEFAULT 0,
            run_state TEXT NOT NULL DEFAULT 'running',
            web_root TEXT NOT NULL DEFAULT '',
            log_root TEXT NOT NULL DEFAULT '',
            status INTEGER NOT NULL DEFAULT 1,
            remark TEXT NOT NULL DEFAULT '',
            -- 流量统计：access.log 增量解析游标（inode 变化 / 文件变小 = 日志轮转，从 0 重读）
            traffic_offset INTEGER NOT NULL DEFAULT 0,
            traffic_inode TEXT NOT NULL DEFAULT '',
            traffic_total_bytes INTEGER NOT NULL DEFAULT 0,
            -- 本月流量（字节）与所属周期（YYYYMM）
            traffic_month_bytes INTEGER NOT NULL DEFAULT 0,
            traffic_month TEXT NOT NULL DEFAULT '',
            traffic_stat_at INTEGER NOT NULL DEFAULT 0,
            -- 站点磁盘占用（字节）：web_root + log_root 的 du 结果（0 = 尚未采集）
            disk_used_bytes INTEGER NOT NULL DEFAULT 0,
            disk_stat_at INTEGER NOT NULL DEFAULT 0,
            -- 软删标记：1 = 已删除（进回收站；site_list 过滤时排除），由 drop_db 写入
            deleted INTEGER NOT NULL DEFAULT 0,
            deleted_at INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER,
            updated_at INTEGER
        );
        CREATE INDEX idx_site_user_id ON site(user_id);

        -- 站点按天流量（解析 access.log 增量累加，供站点流量分析曲线使用）
        CREATE TABLE IF NOT EXISTS site_traffic_daily (
            site_id INTEGER NOT NULL,
            day TEXT NOT NULL,              -- YYYYMMDD
            bytes INTEGER NOT NULL DEFAULT 0,
            requests INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (site_id, day)
        );

        -- 站点按天 Top URL（每天每站点最多保留 TOP_PATH_KEEP 条，其余按 hits 修剪）
        CREATE TABLE IF NOT EXISTS site_traffic_path (
            site_id INTEGER NOT NULL,
            day TEXT NOT NULL,              -- YYYYMMDD
            path TEXT NOT NULL,
            hits INTEGER NOT NULL DEFAULT 0,
            bytes INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (site_id, day, path)
        );
        CREATE INDEX idx_traffic_path_day ON site_traffic_path(site_id, day);

        CREATE TABLE site_domain (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            site_id INTEGER NOT NULL DEFAULT 0,
            domain TEXT NOT NULL DEFAULT ''
        );
        CREATE INDEX idx_site_domain_site_id ON site_domain(site_id);
        CREATE UNIQUE INDEX idx_site_domain_domain ON site_domain(domain);

        CREATE TABLE site_ip (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            site_id INTEGER NOT NULL DEFAULT 0,
            ip TEXT NOT NULL DEFAULT ''
        );
        CREATE INDEX idx_site_ip_site_id ON site_ip(site_id);
        "#;
        let pool = get_db_pool().await;
        let _ = pool.execute(sql).await;
    }

    let pool = get_db_pool().await;

    // 回收站（数据库删除）：db_trash 记录表。无论新旧库都创建（drop_db 写入依赖它）。
    let _ = sqlx::query(
        "CREATE TABLE IF NOT EXISTS db_trash (\
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT, \
            original TEXT NOT NULL DEFAULT '', \
            trash_name TEXT NOT NULL DEFAULT '', \
            owner_prefix TEXT NOT NULL DEFAULT '', \
            deleted_at INTEGER NOT NULL DEFAULT 0)",
    )
    .execute(pool)
    .await;
}

// site_profile（站点扩展档案，1:1 site.id）

/// 站点安全配置（site_sec）：WAF 开关 + 请求限速 + 并发连接限制。
///
/// 单独成表而不并入 site_profile：后者在代码里是以 12 元元组整体读写的，
/// 加列会牵动所有解构点；安全配置读写频率与生命周期都不同（保存即触发 vhost 同步）。
/// 站点应用（Application Manager）。
/// - 一个站点下可部署多个应用，进程一律以**站点归属的 unix 用户**运行（systemd `User=`），
///   绝不以 root 身份启动用户代码
/// - 工作目录强制收敛在站点目录内；日志落在站点日志目录（面板可查看）
async fn init_site_apps_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS site_apps (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        site_id INTEGER NOT NULL,
        -- 应用名：站点内唯一，决定 unit 名 zap-app-{site_id}-{name}.service
        name VARCHAR(64) NOT NULL,
        -- python | nodejs（后续扩展类型在此放宽）
        app_type VARCHAR(32) NOT NULL,
        -- 运行时版本（python 3.11 / nodejs 20）；空 = 系统默认
        runtime_version VARCHAR(16) NOT NULL DEFAULT '',
        -- 构建 / 编译命令（部署时先执行，如 npm run build）；空 = 不构建
        build_cmd TEXT NOT NULL DEFAULT '',
        -- git 部署元数据（公开仓库拉取 + 手动更新用）
        repo_url TEXT NOT NULL DEFAULT '',
        branch TEXT NOT NULL DEFAULT '',
        git_ref TEXT NOT NULL DEFAULT '',
        git_subdir TEXT NOT NULL DEFAULT '',
        git_depth INTEGER NOT NULL DEFAULT 0,
        build_output TEXT NOT NULL DEFAULT '',
        git_commit TEXT NOT NULL DEFAULT '',
        output_dir TEXT NOT NULL DEFAULT '',
        -- 挂载点：站点上发布应用的 location 前缀（默认 /）；静态型填子路径可部署到子目录
        mount_path TEXT NOT NULL DEFAULT '',
        -- 工作目录（站点目录内的绝对路径）
        workdir TEXT NOT NULL DEFAULT '',
        -- 入口文件 / 模块
        entry TEXT NOT NULL DEFAULT '',
        -- 自定义启动命令（非空则覆盖类型默认模板）
        command TEXT NOT NULL DEFAULT '',
        -- 应用监听端口（面板展示 + 反代提示）
        port INTEGER NOT NULL DEFAULT 0,
        -- 环境变量，每行一条 KEY=VALUE
        env TEXT NOT NULL DEFAULT '',
        -- 部署时是否执行依赖安装（管理器由锁文件 / 依赖清单探测）
        install_deps INTEGER NOT NULL DEFAULT 0,
        -- 自定义依赖安装命令：空 = 自动探测该用 npm / pnpm / yarn / bun / uv
        deps_cmd TEXT NOT NULL DEFAULT '',
        -- 开机自启
        autostart INTEGER NOT NULL DEFAULT 1,
        -- 期望状态：1 = 运行中（面板目标），0 = 已停止
        running INTEGER NOT NULL DEFAULT 0,
        remark TEXT NOT NULL DEFAULT '',
        -- 部署状态：pending / deploying / success / failed（提交即建记录，失败也留痕）
        deploy_status TEXT NOT NULL DEFAULT 'success',
        -- 最近一次部署 / 更新对应的后台任务号（前端据此打开实时日志）
        task_id TEXT NOT NULL DEFAULT '',
        created_at INTEGER,
        updated_at INTEGER,
        UNIQUE(site_id, name)
    );
    CREATE INDEX IF NOT EXISTS idx_site_apps_site ON site_apps(site_id);
    "#;
    let pool = get_db_pool().await;
    if let Err(e) = sqlx::query(sql).execute(pool).await {
        eprintln!("创建 site_apps 表失败: {e}");
    }
    // 老库升级：自定义依赖命令列（新库由上面的 CREATE TABLE 带上）
    ensure_column("site_apps", "deps_cmd", "TEXT NOT NULL DEFAULT ''").await;
}

async fn init_site_sec_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS site_sec (
        site_id INTEGER NOT NULL PRIMARY KEY,
        waf_enable INTEGER NOT NULL DEFAULT 0,
        -- 站点级 WAF 引擎：0=跟随全局 1=On(拦截) 2=DetectionOnly(仅检测)
        waf_mode INTEGER NOT NULL DEFAULT 1,
        -- 站点自定义 ModSecurity 规则（管理组维护）
        waf_rules TEXT NOT NULL DEFAULT '',
        -- 站点独立 WAF 审计日志（写入站点日志目录下的 waf.log）
        waf_audit INTEGER NOT NULL DEFAULT 1,
        -- 限速 / WAF 白名单（IP 或 CIDR，逗号分隔；管理组维护）
        whitelist TEXT NOT NULL DEFAULT '',
        -- 限速干跑：命中只记日志不拦截
        limit_dry_run INTEGER NOT NULL DEFAULT 0,
        limit_req_enable INTEGER NOT NULL DEFAULT 0,
        limit_req_rate INTEGER NOT NULL DEFAULT 10,
        limit_req_burst INTEGER NOT NULL DEFAULT 20,
        limit_conn_enable INTEGER NOT NULL DEFAULT 0,
        limit_conn_num INTEGER NOT NULL DEFAULT 50,
        -- 防盗链：开/关 + 保护扩展名（竖线分隔）+ 额外允许的 Referer（空格分隔）
        anti_hotlink_enable INTEGER NOT NULL DEFAULT 0,
        anti_hotlink_exts TEXT NOT NULL DEFAULT '',
        anti_hotlink_referers TEXT NOT NULL DEFAULT '',
        updated_at INTEGER NOT NULL DEFAULT 0
    );
    "#;
    let pool = get_db_pool().await;
    let _ = pool.execute(sql).await;
}

async fn init_site_profile_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS site_profile (
        site_id INTEGER NOT NULL PRIMARY KEY,
        site_type TEXT NOT NULL DEFAULT 'php',
        web_root_custom INTEGER NOT NULL DEFAULT 0,
        upstreams TEXT NOT NULL DEFAULT '[]',
        locations TEXT NOT NULL DEFAULT '[]',
        ssl_cert_id INTEGER NOT NULL DEFAULT 0,
        force_https INTEGER NOT NULL DEFAULT 0,
        -- TLS 高级设置（空串/缺省 = 面板默认：协议回退 TLSv1.2+TLSv1.3，密码套件不输出）
        ssl_http2 INTEGER NOT NULL DEFAULT 1,
        ssl_prefer_server_ciphers INTEGER NOT NULL DEFAULT 1,
        ssl_protocols TEXT NOT NULL DEFAULT '',
        ssl_ciphers TEXT NOT NULL DEFAULT '',
        -- 默认首页（空格分隔的文件名列表；空 = 面板默认：PHP 站 index.php index.html，静态站 index.html）
        index_files TEXT NOT NULL DEFAULT '',
        updated_at INTEGER NOT NULL DEFAULT 0
    );
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

// api_token（API Token 管理）

async fn init_api_token_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS api_token (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        user_id INTEGER NOT NULL DEFAULT 0,
        name TEXT NOT NULL DEFAULT '',
        token_hash TEXT NOT NULL DEFAULT '',
        prefix TEXT NOT NULL DEFAULT '',
        last_used_at INTEGER NOT NULL DEFAULT 0,
        expires_at INTEGER NOT NULL DEFAULT 0,
        status INTEGER NOT NULL DEFAULT 1,
        -- token_version：该 Token 记录的会话版本号。「下线所有设备」时统一推高，
        --   版本号落后的 Token 在下次请求时判为已下线（见 zap::session::bump）
        token_version INTEGER NOT NULL DEFAULT 0,
        -- scope：'' 普通用户 Token（预留给其它受限用途，如 'sudo' 代登录）
        scope TEXT NOT NULL DEFAULT '',
        created_at INTEGER,
        updated_at INTEGER
    );
    CREATE UNIQUE INDEX IF NOT EXISTS idx_api_token_hash ON api_token(token_hash);
    CREATE INDEX IF NOT EXISTS idx_api_token_user ON api_token(user_id);
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

// ssl_cert（SSL/TLS 证书管理）

async fn init_ssl_cert_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS ssl_cert (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        -- user_id：证书归属用户（0 = 历史系统证书，仅管理员可见，可在编辑中转为归属某用户）
        user_id INTEGER NOT NULL DEFAULT 0,
        name TEXT NOT NULL DEFAULT '',
        domains TEXT NOT NULL DEFAULT '',
        cert_type TEXT NOT NULL DEFAULT 'upload',
        cert_content TEXT NOT NULL DEFAULT '',
        key_content TEXT NOT NULL DEFAULT '',
        ca_bundle TEXT NOT NULL DEFAULT '',
        csr TEXT NOT NULL DEFAULT '',
        not_before INTEGER NOT NULL DEFAULT 0,
        not_after INTEGER NOT NULL DEFAULT 0,
        status INTEGER NOT NULL DEFAULT 1,
        remark TEXT NOT NULL DEFAULT '',
        -- ── 自动续期（仅 ACME 签发的证书可用）──
        -- auto_renew：1 = 到期自动重新签发并部署到绑定站点
        auto_renew INTEGER NOT NULL DEFAULT 0,
        -- 续期用的 ACME 邮箱（ACME 订单必填）
        acme_email TEXT NOT NULL DEFAULT '',
        -- 续期用的验证方式：http-01 | dns-01（空 = 沿用首次申请方式，未知则不可自动续期）
        challenge_type TEXT NOT NULL DEFAULT '',
        -- 仅 dns-01 有意义：manual | auto。manual 需人工加 TXT，无法自动续期
        dns_mode TEXT NOT NULL DEFAULT '',
        dns_provider_id INTEGER NOT NULL DEFAULT 0,
        -- 续期执行记录
        last_renew_at INTEGER NOT NULL DEFAULT 0,
        renew_status INTEGER NOT NULL DEFAULT 0,
        renew_msg TEXT NOT NULL DEFAULT '',
        -- 到期提醒冷却时间戳（避免重复打扰）
        expire_notified_at INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER,
        updated_at INTEGER
    );
    CREATE INDEX IF NOT EXISTS idx_ssl_cert_user ON ssl_cert(user_id);
    CREATE INDEX IF NOT EXISTS idx_ssl_cert_expire ON ssl_cert(not_after);
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

// SSL/TLS：ACME（Let's Encrypt）配套表
//
// 三张表围绕「异步订单」设计：
//   account     —— 复用 ACME 账户，避免每次申请都注册新账户（LE 有 rate limit）
//   order       —— 订单全流程落库，进程重启 / 前端刷新都能接着走
//   dns_provider—— DNS 服务商 API 凭据（DNS-01 自动模式），凭据一律加密存储

/// ssl_acme_account：ACME 账户（按 用户 + 邮箱 + 环境 唯一）。
async fn init_ssl_acme_account_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS ssl_acme_account (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        user_id INTEGER NOT NULL DEFAULT 0,
        -- letsencrypt | letsencrypt-staging
        directory TEXT NOT NULL DEFAULT 'letsencrypt',
        email TEXT NOT NULL DEFAULT '',
        -- AccountCredentials JSON（zap-crypto 加密后存储）
        credentials TEXT NOT NULL DEFAULT '',
        account_url TEXT NOT NULL DEFAULT '',
        created_at INTEGER,
        updated_at INTEGER
    );
    CREATE UNIQUE INDEX IF NOT EXISTS idx_ssl_acme_account_uniq
        ON ssl_acme_account(user_id, directory, email);
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

/// ssl_acme_order：ACME 订单与其挑战明细。
async fn init_ssl_acme_order_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS ssl_acme_order (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        user_id INTEGER NOT NULL DEFAULT 0,
        account_id INTEGER NOT NULL DEFAULT 0,
        -- 签发成功后回填 ssl_cert.id
        cert_id INTEGER NOT NULL DEFAULT 0,
        -- 证书名（签发后写入 ssl_cert.name）
        name TEXT NOT NULL DEFAULT '',
        remark TEXT NOT NULL DEFAULT '',
        -- 续期订单：>0 表示这是 ssl_cert.id 的自动续期订单，签发后更新原证书而非新增
        renew_cert_id INTEGER NOT NULL DEFAULT 0,
        domains TEXT NOT NULL DEFAULT '',
        -- let's encrypt 环境同 account.directory
        directory TEXT NOT NULL DEFAULT 'letsencrypt',
        -- pending | processing | issued | failed | cancelled | expired
        status TEXT NOT NULL DEFAULT 'pending',
        -- http-01 | dns-01
        challenge_type TEXT NOT NULL DEFAULT 'http-01',
        -- 仅 dns-01 有意义：manual（用户自行解析）| auto（调 DNS API）
        dns_mode TEXT NOT NULL DEFAULT 'manual',
        dns_provider_id INTEGER NOT NULL DEFAULT 0,
        -- 订单 URL：配合账户凭据即可用 Account::order(url) 恢复句柄
        order_url TEXT NOT NULL DEFAULT '',
        -- 私钥 PEM（zap-crypto 加密存）；签发后明文转入 ssl_cert.key_content
        key_pem TEXT NOT NULL DEFAULT '',
        -- JSON 数组：[{domain, status, challenge_url, token, key_auth, dns_host, dns_value,
        --             dns_record_id, propagated}]
        challenges TEXT NOT NULL DEFAULT '[]',
        error TEXT NOT NULL DEFAULT '',
        expires_at INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER,
        updated_at INTEGER
    );
    CREATE INDEX IF NOT EXISTS idx_ssl_acme_order_user ON ssl_acme_order(user_id);
    CREATE INDEX IF NOT EXISTS idx_ssl_acme_order_status ON ssl_acme_order(status);
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

/// ssl_acme_dns_provider：DNS 服务商 API 凭据（DNS-01 自动验证用）。
async fn init_ssl_acme_dns_provider_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS ssl_acme_dns_provider (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        user_id INTEGER NOT NULL DEFAULT 0,
        name TEXT NOT NULL DEFAULT '',
        -- cloudflare | dnspod（与 zap::acme::dns::providers() 保持一致）
        provider TEXT NOT NULL DEFAULT '',
        -- 各服务商所需字段的 JSON（zap-crypto 加密后存储），读接口一律脱敏
        credentials TEXT NOT NULL DEFAULT '',
        remark TEXT NOT NULL DEFAULT '',
        status INTEGER NOT NULL DEFAULT 1,
        created_at INTEGER,
        updated_at INTEGER
    );
    CREATE INDEX IF NOT EXISTS idx_ssl_acme_dns_provider_user ON ssl_acme_dns_provider(user_id);
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

// 备份中心（目录 / 数据库备份与定时任务）

async fn init_backup_tables() {
    if !table_exists("backup_jobs").await {
        let sql = r#"
        CREATE TABLE backup_jobs (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL DEFAULT '',
            target_type TEXT NOT NULL DEFAULT 'dir',
            target TEXT NOT NULL DEFAULT '',
            schedule TEXT NOT NULL DEFAULT '',
            enabled INTEGER NOT NULL DEFAULT 1,
            retain_count INTEGER NOT NULL DEFAULT 7,
            cloud_id TEXT NOT NULL DEFAULT '',
            owner TEXT NOT NULL DEFAULT '',
            last_run_at INTEGER NOT NULL DEFAULT 0,
            last_status INTEGER NOT NULL DEFAULT 0,
            last_message TEXT NOT NULL DEFAULT '',
            created_at INTEGER,
            updated_at INTEGER
        );
        CREATE TABLE backup_records (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            job_id INTEGER NOT NULL DEFAULT 0,
            kind TEXT NOT NULL DEFAULT '',
            name TEXT NOT NULL DEFAULT '',
            path TEXT NOT NULL DEFAULT '',
            -- 备份归属：普通用户自助备份 / 管理员全量备份都按资源主人打标（owner），
            -- dest_root 记录该归档所在的备份根（空 = 系统备份根；否则用户家目录 backups），
            -- 还原 / 删除时据此把对应目录作为安全根传入 zapexec 的 assert_in_root。
            owner TEXT NOT NULL DEFAULT '',
            dest_root TEXT NOT NULL DEFAULT '',
            -- 备份清单：记录本次归档实际包含的来源路径（站点 = web_root + 应用 workdir + 客户目录；
            -- 家目录 = home + 额外路径），还原「到原路径」时据此把 tar 解包回绝对位置。
            manifest TEXT NOT NULL DEFAULT '',
            size INTEGER NOT NULL DEFAULT 0,
            -- 归档 sha256（备份时计算、还原前校验，防损坏/篡改；空 = 旧归档未记录）
            sha256 TEXT NOT NULL DEFAULT '',
            status INTEGER NOT NULL DEFAULT 0,
            message TEXT NOT NULL DEFAULT '',
            created_at INTEGER
        );
        "#;
        let _ = get_db_pool().await.execute(sql).await;
    }

    let pool = get_db_pool().await;
    // 异地备份远端配置表：无论新旧库都创建（可插拔远端，首期实现 rsync）
    let _ = sqlx::query(
        "CREATE TABLE IF NOT EXISTS backup_remotes (\
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT, \
            name TEXT NOT NULL DEFAULT '', \
            kind TEXT NOT NULL DEFAULT 'rsync', \
            host TEXT NOT NULL DEFAULT '', \
            port INTEGER NOT NULL DEFAULT 0, \
            user TEXT NOT NULL DEFAULT '', \
            remote_path TEXT NOT NULL DEFAULT '', \
            ssh_opts TEXT NOT NULL DEFAULT '', \
            enabled INTEGER NOT NULL DEFAULT 1, \
            remark TEXT NOT NULL DEFAULT '', \
            created_at INTEGER, \
            updated_at INTEGER)",
    )
    .execute(pool)
    .await;
}

// fpm_spec（PHP-FPM 规格模板库，仅 admin 维护）

async fn init_fpm_spec_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS fpm_spec (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL DEFAULT '',
        spec TEXT NOT NULL DEFAULT '',
        remark TEXT NOT NULL DEFAULT '',
        created_at INTEGER,
        updated_at INTEGER
    );
    CREATE UNIQUE INDEX IF NOT EXISTS idx_fpm_spec_name ON fpm_spec(name);
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

// notice_message（站内信 / 通知中心）

async fn init_notice_message_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS notice_message (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        user_id INTEGER NOT NULL DEFAULT 0,
        type TEXT NOT NULL DEFAULT '',
        title TEXT NOT NULL DEFAULT '',
        body TEXT NOT NULL DEFAULT '',
        is_read INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX IF NOT EXISTS idx_notice_user ON notice_message(user_id, id);
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

/// 群发通知模板：用户自建的命名模板（如「维护通知」），列表预填群发用。
/// 作用域：`global`（owner_id=0，仅管理员可建/改/删）、`self`（owner_id=创建者，私有）。
async fn init_broadcast_templates_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS broadcast_templates (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        owner_id INTEGER NOT NULL DEFAULT 0,
        scope TEXT NOT NULL DEFAULT 'self',
        name TEXT NOT NULL DEFAULT '',
        subject TEXT NOT NULL DEFAULT '',
        body_text TEXT NOT NULL DEFAULT '',
        body_html TEXT NOT NULL DEFAULT '',
        is_html INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL DEFAULT 0,
        updated_at INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX IF NOT EXISTS idx_btpl_owner ON broadcast_templates(owner_id);
    CREATE INDEX IF NOT EXISTS idx_btpl_scope ON broadcast_templates(scope);
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

async fn init_mail_templates_table() {
    let sql = r#"
    CREATE TABLE IF NOT EXISTS mail_templates (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        owner_id INTEGER NOT NULL DEFAULT 0,
        event TEXT NOT NULL,
        subject TEXT NOT NULL DEFAULT '',
        body_text TEXT NOT NULL DEFAULT '',
        body_html TEXT NOT NULL DEFAULT '',
        is_html INTEGER NOT NULL DEFAULT 0,
        template_id TEXT NOT NULL DEFAULT '',
        updated_at INTEGER NOT NULL DEFAULT 0,
        UNIQUE(owner_id, event)
    );
    "#;
    let _ = get_db_pool().await.execute(sql).await;
}

// helper

async fn table_exists(table_name: &str) -> bool {
    let pool = get_db_pool().await;
    let result: Result<(String,), sqlx::Error> =
        sqlx::query_as("select name from sqlite_master where name = ?")
            .bind(table_name)
            .fetch_one(pool)
            .await;
    result.is_ok()
}

/// 幂等补列：列已存在则跳过，否则 `ALTER TABLE ... ADD COLUMN`。
///
/// 老库升级时按需调用（列名探查见 [`column_exists`]）。
/// 新装库的列直接写在对应 `CREATE TABLE` 里，建库即完整。
async fn ensure_column(table: &str, column: &str, decl: &str) {
    if !table_exists(table).await {
        return;
    }
    let pool = get_db_pool().await;
    let exists: bool =
        sqlx::query_scalar("SELECT COUNT(*) > 0 FROM pragma_table_info(?) WHERE name = ?")
            .bind(table)
            .bind(column)
            .fetch_one(pool)
            .await
            .unwrap_or(false);
    if exists {
        return;
    }
    let sql = format!("ALTER TABLE {table} ADD COLUMN {column} {decl}");
    if let Err(e) = sqlx::query(sqlx::AssertSqlSafe(sql.as_str()))
        .execute(pool)
        .await
    {
        eprintln!("补列失败 {table}.{column}: {e}");
    }
}

/// 老库新增 `jwt_version` 时，按 `token_version` 对齐，避免升级后已登录会话集体失效。
async fn migrate_jwt_version() {
    let pool = get_db_pool().await;
    let _ = sqlx::query(
        "UPDATE user SET jwt_version = token_version WHERE jwt_version = 0 AND token_version > 0",
    )
    .execute(pool)
    .await;
}

/// 列是否存在（`pragma_table_info` 查表结构，用于幂等改名 / 补列）。
///
/// 预留给将来的系统升级迁移（判断老库是否还需要 `ALTER TABLE`）。
#[allow(dead_code)]
async fn column_exists(table: &str, column: &str) -> bool {
    if !table_exists(table).await {
        return false;
    }
    let pool = get_db_pool().await;
    sqlx::query_scalar::<_, bool>("SELECT COUNT(*) > 0 FROM pragma_table_info(?) WHERE name = ?")
        .bind(table)
        .bind(column)
        .fetch_one(pool)
        .await
        .unwrap_or(false)
}
