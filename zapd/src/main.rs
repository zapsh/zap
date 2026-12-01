#![recursion_limit = "256"]
// SPDX-License-Identifier: AGPL-3.0-only

use std::{env, sync::Arc, time::Duration};

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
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

/// 访问日志的请求 span：字段同 tower-http 默认，但 uri 只记 path。
/// WS 类接口的 token 挂在 query 上（浏览器建 WS 带不了自定义头），
/// 按默认记完整 URI 等于把长效 JWT 写进日志。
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
    // 必须早于任何 rustls 用法（原因见 create_tls_acceptor）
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

    if !zap::certmgr::ensure_certs(&cert_file, &key_file) {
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
    let app = Router::new().merge(routers::routers()).layer((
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
        tokio::spawn(async move {
            serve_connection(stream, client_addr, tls_acceptor, app).await;
        });
    }
}

async fn serve_connection(
    stream: tokio::net::TcpStream,
    client_addr: std::net::SocketAddr,
    acceptor: Arc<TlsAcceptor>,
    app: Router,
) {
    // TLS ClientHello 首字节恒为 0x16：peek 一个字节即可在同一端口上区分 HTTPS 与明文 HTTP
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
    } else if let Err(e) = serve_plain_http(stream, client_addr).await {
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
/// Parsed by hyper rather than by hand, so oversized headers and odd requests behave correctly.
async fn serve_plain_http(
    stream: tokio::net::TcpStream,
    _client_addr: std::net::SocketAddr,
) -> anyhow::Result<()> {
    let redirect =
        hyper::service::service_fn(move |req: Request<hyper::body::Incoming>| async move {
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
        });

    hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(stream), redirect)
        .await?;

    Ok(())
}

/// Build a rustls TLS acceptor from the PEM cert/key files.
/// ALPN 通告 h2 + http/1.1，协商不上就回落 1.1（配合 hyper_util auto 的前言探测）。
fn create_tls_acceptor(cert: &str, key: &str) -> Arc<TlsAcceptor> {
    // 显式装 ring（纯 Rust，省掉 aws-lc-rs 的 C 工具链）：依赖树里同时有 aws-lc-rs 时，
    // 不选定后端会在构造 ServerConfig 时 panic。重复 install_default 无害。
    let _ = rustls::crypto::ring::default_provider().install_default();

    let certs = load_certs(cert).expect("failed to load TLS certificate chain");
    let key = load_private_key(key).expect("failed to load TLS private key");

    let mut config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .expect("TLS 证书与私钥不匹配，无法构建服务端配置");

    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];

    Arc::new(TlsAcceptor::from(Arc::new(config)))
}

/// 读取 PEM 证书链（fullchain 时含中间证书，按文件顺序全部加载）。
fn load_certs(path: &str) -> anyhow::Result<Vec<CertificateDer<'static>>> {
    let file = std::fs::File::open(path)
        .map_err(|e| anyhow::anyhow!("打开证书文件 {} 失败: {}", path, e))?;
    let mut reader = std::io::BufReader::new(file);
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| anyhow::anyhow!("解析证书 {} 失败: {}", path, e))?;
    if certs.is_empty() {
        return Err(anyhow::anyhow!("证书文件 {} 中没有证书", path));
    }
    Ok(certs)
}

/// 读取 PEM 私钥（PKCS#8 / PKCS#1 / SEC1 均可）。
fn load_private_key(path: &str) -> anyhow::Result<PrivateKeyDer<'static>> {
    let file = std::fs::File::open(path)
        .map_err(|e| anyhow::anyhow!("打开私钥文件 {} 失败: {}", path, e))?;
    let mut reader = std::io::BufReader::new(file);
    rustls_pemfile::private_key(&mut reader)
        .map_err(|e| anyhow::anyhow!("解析私钥 {} 失败: {}", path, e))?
        .ok_or_else(|| anyhow::anyhow!("私钥文件 {} 中没有可用的私钥", path))
}
