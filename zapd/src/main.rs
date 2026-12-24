#![recursion_limit = "256"]
// SPDX-License-Identifier: AGPL-3.0-only

use std::{env, sync::Arc, time::Duration};

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    middleware,
};
use clap::Parser;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tower_http::compression::CompressionLayer;
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;
use tower_service::Service;
use tracing::{debug, error, info, warn};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

mod config;
mod db;
mod routers;
pub mod storage;
pub mod zap;
pub mod zapexec;

#[derive(clap::Parser)]
struct Cli {
    #[clap(short, long, action)]
    version: bool,

    /// 初始化管理员账号后退出（install.sh 部署完成后调用，不启动面板服务）。
    /// 库不存在则建库建表；已有管理员则原样不动。
    #[clap(long, value_name = "USER")]
    init_admin: Option<String>,

    /// `--init-admin` 的密码；省略时生成随机密码并打印到标准输出
    #[clap(long, value_name = "PASSWORD", requires = "init_admin")]
    admin_password: Option<String>,
}

/// 默认日志级别，可被 `RUST_LOG` 覆盖；debug 构建额外打开 tower_http 与 axum rejection
#[cfg(debug_assertions)]
const DEFAULT_LOG: &str = "zapd=debug,tower_http=debug,axum::rejection=trace";
#[cfg(not(debug_assertions))]
const DEFAULT_LOG: &str = "zapd=info,tower_http=info";

/// 首字节探测（区分 TLS 与明文）的等待上限
const PEEK_TIMEOUT: Duration = Duration::from_secs(10);

/// 防止tower-http::TraceLayer在日志中打印JWT Token，导致敏感信息泄露
fn request_span<B>(req: &Request<B>) -> tracing::Span {
    tracing::info_span!(
        "request",
        method = %req.method(),
        uri = %req.uri().path(),
        version = ?req.version(),
    )
}

#[tokio::main]
async fn main() {
    let _ = rustls::crypto::ring::default_provider().install_default();

    let cli = Cli::parse();
    if cli.version {
        println!("zapd version {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| DEFAULT_LOG.into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    let cfg_path = config::config_path();
    let cfg_display = cfg_path.canonicalize().unwrap_or_else(|_| cfg_path.clone());
    if cfg_path.exists() {
        info!("using config file: {}", cfg_display.display());
    } else {
        warn!("default config file : {}", cfg_display.display());
    }

    let (cert_file, key_file, bind, web_port) = {
        let cfg = config::get_config().read().unwrap();
        (
            cfg.server.cert_file.clone(),
            cfg.server.key_file.clone(),
            format!("{}:{}", cfg.server.address, cfg.server.port),
            cfg.server.port,
        )
    };
    let url_prefix = config::url_prefix();

    // `zapd --init-admin <用户> [--admin-password <密码>]`：建库 + 写初始管理员后退出，
    // 不绑端口、不碰证书（install.sh 以 root 在首次启动服务前调用它）
    if let Some(username) = cli.init_admin.as_deref() {
        let code =
            zap::admin_bootstrap::init_admin_cli(username, cli.admin_password.as_deref()).await;
        std::process::exit(code);
    }

    // init db
    db::init_db::init_schema().await;

    if let Err(e) = config::init_config() {
        error!("Configuration initialization failed. Zapd start failed : {e}");
        std::process::exit(1);
    }

    // 允许访问的域名清单：启动时快照进 HostGuard（保存后需重启生效，与端口/证书一致）
    let (allowed_hosts, default_host) = {
        let cfg = config::get_config().read().unwrap();
        (
            cfg.server.allowed_hosts.clone(),
            cfg.server.default_host.clone(),
        )
    };
    let host_guard = Arc::new(zap::host_guard::HostGuard::new(
        &allowed_hosts,
        &default_host,
        web_port,
    ));

    if !zap::certmgr::ensure_certs_with_hosts(&cert_file, &key_file, &allowed_hosts) {
        error!(
            "HTTPS certificate unavailable ({} / {}) , Please confirm that the Zapd running user (zapd.service User=)\
             has write permissions for the directory where the certificate files are located, or place the certificate manually and restart.",
            cert_file, key_file
        );
        std::process::exit(1);
    }

    let tls_acceptor = create_tls_acceptor(&cert_file, &key_file);
    let tcp_listener = TcpListener::bind(&bind).await.unwrap();
    let primary_ip = local_ip_address::local_ip()
        .unwrap_or_else(|_| std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
    info!("listening on https://{}:{}", primary_ip, web_port);
    info!("Zap server listening on https://{}/{}.", bind, url_prefix);

    // 兜底：一个 admin 都没有时补一个（默认 admin/123456）；--init-admin 走上面提前退出的分支
    db::init_db::ensure_initial_admin().await;
    // 会话版本号全量入内存，否则老库里已下线过设备的用户被当成 0，签出的 token 立刻失效
    zap::session::load_all().await;

    // 日志目录命名自检：历史 {name}-{id} → {id}-{name}（含目录 rename 与 vhost 重同步）
    routers::site::migrate_log_roots().await;

    // 启动对账：隔离数据库中已不存在、但 nginx 仍残留的孤儿 vhost（如 --reset-db 后）
    routers::site::reconcile_orphan_vhosts().await;

    // 运行环境状态（{data}/server_env.yaml）：加载 + 启动时重新探测（过期/缺失时）
    zap::server_env::init();
    zap::server_env::refresh_on_startup(zap::server_env::STARTUP_STALE_SECS).await;
    // 自动更新配置（{data}/update_config.yaml）：加载，缺失则写默认值
    zap::update_config::init();

    // 管理员的 Linux 账号 / 家目录缺失时自动补齐（后台执行，失败仅告警）
    tokio::spawn(zap::admin_bootstrap::ensure_admin_home());

    // init job scheduler for system monitoring
    zap::job::init_system_jobs().await;
    // 离线下载：先把上次面板重启前仍在跑的任务落定为失败，避免调度器放行 / 永远停在「进行中」
    zap::download::recover().await;
    // 通用任务队列调度器：并发组空出槽位就放行排队的任务（应用商店编译等）
    zap::task::spawn_scheduler();
    // init cron scheduler for 脚本/自动化 计划任务
    zap::script_cron::start();
    // init cron scheduler for 面板用户计划任务（crontab.yaml）
    zap::user_cron::start();
    // 备份任务调度器（目录 / 数据库定时备份）
    zap::backup_scheduler::start();
    // 自动更新（zapd/zapexec 系统升级）定时调度
    zap::auto_update::start();
    // IP Ban（默认关闭，面板开启后生效）
    zap::ip_ban::start();
    // 插件定时任务（cron）调度：Webhook 触发不走这里，由请求直接命中
    zap::plugin_schedule::start();
    // 回收上次运行遗留的僵死 ACME 订单（重启会丢掉内存里的签发任务）
    zap::acme::recover_stale_orders().await;
    // SSL 证书自动续期：扫描临近到期的 ACME 证书 → 自动续签 → 部署到站点 → 通知结果
    zap::cert_renew::start();

    // 安全响应头：防点击劫持 / MIME 嗅探 / 传输降级 / XSS。CSP 留着 unsafe-inline 与
    // unsafe-eval 是兼容 Vue SPA 内联脚本的代价，收紧前得先审计前端改走 nonce。
    const SECURITY_CSP: &str = "default-src 'self'; \
        script-src 'self' 'unsafe-inline' 'unsafe-eval'; \
        style-src 'self' 'unsafe-inline'; \
        img-src 'self' data: blob:; \
        font-src 'self' data:; \
        connect-src 'self'; \
        frame-ancestors 'none'; \
        base-uri 'self'; \
        form-action 'self'; \
        object-src 'none'";
    let app = Router::new()
        .merge(routers::routers())
        .layer((
            TraceLayer::new_for_http().make_span_with(request_span),
            // 全局超时只做兜底，给到 30 分钟：上传下载、云存储与节点互传都是长任务，秒级会误杀，
            // 细粒度超时交给各自客户端（zapexec、opendal/reqwest）。
            // TimeoutLayer::new 已废弃，with_status_code 是等价写法（超时返回 408）
            TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, Duration::from_secs(1800)),
            CompressionLayer::new(),
            SetResponseHeaderLayer::overriding(
                header::STRICT_TRANSPORT_SECURITY,
                HeaderValue::from_static("max-age=31536000; includeSubDomains"),
            ),
            SetResponseHeaderLayer::overriding(
                header::X_FRAME_OPTIONS,
                HeaderValue::from_static("DENY"),
            ),
            SetResponseHeaderLayer::overriding(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            SetResponseHeaderLayer::overriding(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(SECURITY_CSP),
            ),
            SetResponseHeaderLayer::overriding(
                header::REFERRER_POLICY,
                HeaderValue::from_static("strict-origin-when-cross-origin"),
            ),
        ))
        .layer(middleware::from_fn_with_state(
            host_guard.clone(),
            zap::host_guard::guard_middleware,
        ));

    loop {
        let (stream, client_addr) = match tcp_listener.accept().await {
            Ok(conn) => conn,
            Err(e) => {
                error!("failed to accept connection: {}", e);
                continue;
            }
        };

        // set_linger 被 tokio 标记废弃（SO_LINGER 会让线程在 drop 时阻塞），故显式 allow
        #[allow(deprecated)]
        stream.set_linger(Some(Duration::from_secs(30))).ok();

        let tls_acceptor = tls_acceptor.clone();
        let app = app.clone();
        let guard = host_guard.clone();
        tokio::spawn(async move {
            serve_connection(stream, client_addr, tls_acceptor, app, guard).await;
        });
    }
}

async fn serve_connection(
    stream: tokio::net::TcpStream,
    client_addr: std::net::SocketAddr,
    acceptor: Arc<TlsAcceptor>,
    app: Router,
    host_guard: Arc<zap::host_guard::HostGuard>,
) {
    let mut buf = [0; 1];
    let n = match tokio::time::timeout(PEEK_TIMEOUT, stream.peek(&mut buf)).await {
        Ok(Ok(n)) => n,
        Ok(Err(_)) => return,
        Err(_) => {
            debug!(
                "客户端 {} 建连后 {} 秒内未发送任何数据，断开连接",
                client_addr,
                PEEK_TIMEOUT.as_secs()
            );
            return;
        }
    };

    if n > 0 && buf[0] == 0x16 {
        serve_tls_connection(stream, client_addr, acceptor, app).await;
    } else if let Err(e) = serve_plain_http(stream, client_addr, host_guard).await {
        warn!("Error serving plain HTTP from {}: {}", client_addr, e);
    }
}

/// Serve a TLS connection with the axum app (HTTP/1.1 + HTTP/2 via ALPN).
async fn serve_tls_connection(
    stream: tokio::net::TcpStream,
    client_addr: std::net::SocketAddr,
    acceptor: Arc<TlsAcceptor>,
    app: Router,
) {
    // 握手（含 ALPN 协商）由 rustls 在 accept 内部完成
    let stream = match acceptor.accept(stream).await {
        Ok(stream) => stream,
        Err(e) => {
            error!("Error during TLS handshake from {}: {}", client_addr, e);
            return;
        }
    };

    let stream = TokioIo::new(stream);
    let hyper_service =
        hyper::service::service_fn(move |mut request: Request<hyper::body::Incoming>| {
            request.extensions_mut().insert(client_addr);
            app.clone().call(request)
        });

    if let Err(err) = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new())
        .serve_connection_with_upgrades(stream, hyper_service)
        .await
    {
        warn!("Error serving TLS connection from {}: {}", client_addr, err);
    }
}

/// Serve a plain HTTP connection: 301 everything to HTTPS, keeping host, path and query.
///
/// 启用访问域名白名单后，非白名单 Host（非回环来源）改跳 `default_host`；
/// 未配置 `default_host` 时直接返回 421，不再把错误 Host 带到 HTTPS 上。
/// Parsed by hyper rather than by hand, so oversized headers and odd requests behave correctly.
async fn serve_plain_http(
    stream: tokio::net::TcpStream,
    client_addr: std::net::SocketAddr,
    guard: Arc<zap::host_guard::HostGuard>,
) -> anyhow::Result<()> {
    let redirect = hyper::service::service_fn(move |req: Request<hyper::body::Incoming>| {
        let guard = guard.clone();
        async move {
            let host = req
                .headers()
                .get(hyper::header::HOST)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
                .unwrap_or_default();
            let target = req
                .uri()
                .path_and_query()
                .map(|p| p.as_str())
                .unwrap_or("/");

            let response = if host.is_empty() {
                // HTTP/1.1 requires a Host header — reject the request otherwise.
                axum::http::Response::builder()
                    .status(400)
                    .header("Content-Length", "0")
                    .body(axum::body::Body::empty())
                    .unwrap()
            } else if !client_addr.ip().is_loopback() && guard.is_enabled() && !guard.allows(&host)
            {
                match guard.redirect_url(target) {
                    Some(url) => axum::http::Response::builder()
                        .status(301)
                        .header("Location", url)
                        .header("Content-Length", "0")
                        .header("Connection", "close")
                        .body(axum::body::Body::empty())
                        .unwrap(),
                    None => axum::http::Response::builder()
                        .status(421)
                        .header("Content-Length", "0")
                        .header("Connection", "close")
                        .body(axum::body::Body::empty())
                        .unwrap(),
                }
            } else {
                axum::http::Response::builder()
                    .status(301)
                    .header("Location", format!("https://{}{}", host, target))
                    .header("Content-Length", "0")
                    .header("Connection", "close")
                    .body(axum::body::Body::empty())
                    .unwrap()
            };
            Ok::<_, std::convert::Infallible>(response)
        }
    });

    hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(stream), redirect)
        .await?;

    Ok(())
}

/// Build a rustls TLS acceptor from the PEM cert/key files.
/// ALPN 通告 h2 + http/1.1，协商不上就回落 1.1（配合 hyper_util auto 的前言探测）。
fn create_tls_acceptor(cert: &str, key: &str) -> Arc<TlsAcceptor> {
    let certs = load_certs(cert).expect("failed to load TLS certificate chain");
    let key = load_private_key(key).expect("failed to load TLS private key");

    let mut config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .expect("TLS Certificate and key are invalid");

    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];

    Arc::new(TlsAcceptor::from(Arc::new(config)))
}

/// 读取 PEM 证书链（fullchain 时含中间证书，按文件顺序全部加载）。
fn load_certs(path: &str) -> anyhow::Result<Vec<CertificateDer<'static>>> {
    let file = std::fs::File::open(path)
        .map_err(|e| anyhow::anyhow!("failed to open certificate file {}: {}", path, e))?;
    let mut reader = std::io::BufReader::new(file);
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| anyhow::anyhow!("failed to parse certificate {}: {}", path, e))?;
    if certs.is_empty() {
        return Err(anyhow::anyhow!("no certificates found in file {}", path));
    }
    Ok(certs)
}

/// 读取 PEM 私钥（PKCS#8 / PKCS#1 / SEC1 均可）。
fn load_private_key(path: &str) -> anyhow::Result<PrivateKeyDer<'static>> {
    let file = std::fs::File::open(path)
        .map_err(|e| anyhow::anyhow!("failed to open private key file {}: {}", path, e))?;
    let mut reader = std::io::BufReader::new(file);
    rustls_pemfile::private_key(&mut reader)
        .map_err(|e| anyhow::anyhow!("failed to parse private key {}: {}", path, e))?
        .ok_or_else(|| anyhow::anyhow!("no valid private key found in file {}", path))
}
