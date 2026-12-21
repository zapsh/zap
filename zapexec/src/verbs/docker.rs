// SPDX-License-Identifier: AGPL-3.0-only
//! Docker 容器管理动词（面板「容器」页面的执行后端）。
//!
//! 走 **Docker Engine API**（[`bollard`]）而不是 `docker` CLI：
//! - 不要求宿主机安装 docker 客户端，只要 daemon 与其 socket 可达（zapexec 以 root 运行）
//! - 结构化数据直接来自 Engine API，不解析 `--format` 文本，不受 CLI 版本/列宽差异影响
//! - exec 终端能拿到真正的双向流（见 [`crate::verbs::docker_exec`]）
//! - 依旧是白名单动作：容器 / 镜像 id 只作为**被操作对象**传入，不参与命令构造
//!
//! 例外：`docker compose` 是 CLI 插件，Engine API 没有对应端点，
//! 因此 compose 段仍调用 CLI，且只调用固定子命令（见文件末尾）。

use std::collections::HashMap;
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use bollard::API_DEFAULT_VERSION;
use bollard::Docker;
use bollard::container::LogOutput;
use bollard::errors::Error as DockerError;
use bollard::models::{NetworkCreateRequest, Volume, VolumeCreateRequest};
use bollard::query_parameters::{
    CreateContainerOptions, CreateImageOptions, KillContainerOptions, ListContainersOptions,
    ListImagesOptions, ListNetworksOptions, ListVolumesOptions, LogsOptions, PruneImagesOptions,
    PruneVolumesOptions, RemoveContainerOptions, RemoveImageOptions, RemoveVolumeOptions,
    RestartContainerOptions, StatsOptions, StopContainerOptions,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::time::timeout;
use zap_proto::{DockerBuildArg, Response, normalize_image_tag, valid_image_ref};

/// 把日志 / exec 的输出帧统一取出字节（三种变体都是同一载荷）。
pub fn log_bytes(chunk: LogOutput) -> Vec<u8> {
    let (LogOutput::StdOut { message }
    | LogOutput::StdErr { message }
    | LogOutput::Console { message }) = chunk
    else {
        return Vec::new();
    };
    message.to_vec()
}

/// 默认 daemon socket（Docker）；可用 `DOCKER_HOST` 覆盖（`unix://` / `tcp://`）。
const DEFAULT_SOCKET: &str = "/var/run/docker.sock";
/// Podman 的 root 服务 socket（`podman system service` 起来后才有）。
///
/// Podman 本身无守护进程，面板要用 Engine API 就得靠这个兼容 socket；
/// 没有它时容器列表等 API 能力不可用（compose 走 CLI，不受影响）。
const PODMAN_SOCKET: &str = "/run/podman/podman.sock";
/// 查询类调用超时
const CALL_TIMEOUT: Duration = Duration::from_secs(20);
/// 写动作超时（启停 / 删除 / 创建）
const ACTION_TIMEOUT: Duration = Duration::from_secs(60);
/// 耗时动作超时（镜像拉取）
const LONG_TIMEOUT: Duration = Duration::from_secs(600);
/// compose 动作超时（up / pull 需要拉镜像）
const COMPOSE_TIMEOUT: Duration = Duration::from_secs(600);

// 普通用户的容器操作上下文：由 zapd 通过 IPC 请求下发，用于按用户路由 socket。
tokio::task_local! {
    pub static CONTAINER_OWNER: String;
}

pub fn current_owner() -> Option<String> {
    CONTAINER_OWNER.try_with(|v| v.clone()).ok()
}

/// 按 socket 缓存客户端：运维切换 `container_runtime` / `podman_socket` 后，
/// 下一次调用会按新 key 建连接，不必重启 zapexec。
static CLIENTS: OnceLock<Mutex<HashMap<String, Docker>>> = OnceLock::new();

fn clients() -> &'static Mutex<HashMap<String, Docker>> {
    CLIENTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 取 daemon 客户端（进程内复用连接池，返回克隆体，连接本身由缓存持有）。
fn docker() -> Result<Docker, String> {
    client()
}

/// 对外暴露的客户端（exec 会话复用到同一个连接池）。
pub fn client() -> Result<Docker, String> {
    let key = socket_path();
    if let Some(d) = clients().lock().ok().and_then(|m| m.get(&key).cloned()) {
        return Ok(d);
    }
    let host = std::env::var("DOCKER_HOST").unwrap_or_default();
    let d = if let Some(path) = host.strip_prefix("unix://") {
        Docker::connect_with_unix(path, CALL_TIMEOUT.as_secs(), API_DEFAULT_VERSION)
    } else if !host.is_empty() {
        Docker::connect_with_host(&host)
    } else {
        Docker::connect_with_unix(&key, CALL_TIMEOUT.as_secs(), API_DEFAULT_VERSION)
    }
    .map_err(|e| match runtime() {
        Runtime::Podman => format!(
            "连接 Podman 服务失败: {e}（Podman 无守护进程，请先启动兼容服务：\
             podman system service --time=0 unix://{key}）"
        ),
        Runtime::Docker => format!("连接 Docker daemon 失败: {e}"),
    })?;
    if let Ok(mut m) = clients().lock() {
        m.insert(key, d.clone());
    }
    Ok(d)
}

/// 去掉 `unix://` 前缀并 trim；面板里允许直接填完整 `DOCKER_HOST` 形式。
fn normalize_socket(raw: &str) -> String {
    raw.trim()
        .strip_prefix("unix://")
        .unwrap_or(raw.trim())
        .trim()
        .to_string()
}

/// 查用户 uid（短命令，进程内缓存）。
fn uid_of(user: &str) -> Option<String> {
    static UIDS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let map = UIDS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(uid) = map.lock().ok().and_then(|m| m.get(user).cloned()) {
        return Some(uid);
    }
    let out = std::process::Command::new("id")
        .args(["-u", user])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let uid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if uid.is_empty() {
        return None;
    }
    if let Ok(mut m) = map.lock() {
        m.insert(user.to_string(), uid.clone());
    }
    Some(uid)
}

/// daemon socket 路径（用于「是否已安装 / 可访问」探测）。
fn socket_path() -> String {
    let host = std::env::var("DOCKER_HOST").unwrap_or_default();
    if !host.is_empty() {
        return normalize_socket(&host);
    }
    // 普通用户走各自的 rootless socket，哪怕面板配置的是 rootful 全局 socket。
    if runtime() == Runtime::Podman
        && let Some(owner) = current_owner()
    {
        let uid = uid_of(&owner).unwrap_or_default();
        if !uid.is_empty() {
            return format!("/run/user/{uid}/podman/podman.sock");
        }
    }
    if runtime() == Runtime::Podman
        && let Some(p) = panel_conf(CONF_PODMAN_SOCKET)
    {
        let p = normalize_socket(&p);
        if !p.is_empty() {
            return p;
        }
    }
    runtime().socket().to_string()
}

/// Podman 是否以 rootless 方式接入：显式开关或 socket 落在用户 runtime 目录都算。
fn rootless() -> bool {
    if runtime() != Runtime::Podman {
        return false;
    }
    panel_conf(CONF_PODMAN_ROOTLESS).as_deref() == Some("true")
        || socket_path().contains("/run/user/")
}

// 容器运行时（Docker / Podman）

/// 面板当前操作哪一套容器引擎。
///
/// 由管理员在「运行环境」里指定（`container_runtime`）：`auto`（默认，跟随探测）/
/// `docker` / `podman`。命令执行、daemon socket、compose 探测都按它走，
/// 保证「面板干的」就是「管理员指定的那套」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Runtime {
    Docker,
    Podman,
}

impl Runtime {
    /// CLI 程序名
    fn bin(self) -> &'static str {
        match self {
            Runtime::Docker => "docker",
            Runtime::Podman => "podman",
        }
    }

    fn name(self) -> &'static str {
        self.bin()
    }

    fn socket(self) -> &'static str {
        match self {
            Runtime::Docker => DEFAULT_SOCKET,
            Runtime::Podman => PODMAN_SOCKET,
        }
    }
}

/// 面板设置项（server_env.yaml 的 `conf.*`）。
const CONF_RUNTIME: &str = "container_runtime";
const CONF_PODMAN_SOCKET: &str = "podman_socket";
const CONF_PODMAN_ROOTLESS: &str = "podman_rootless";
/// 部署级覆盖（便于容器化 / systemd 环境临时指定，不改面板设置）。
const ENV_RUNTIME: &str = "ZAP_CONTAINER_RUNTIME";

/// 当前运行时：环境变量 > 面板设置 > `auto` 探测（docker 优先）。
fn runtime() -> Runtime {
    let configured = std::env::var(ENV_RUNTIME)
        .ok()
        .or_else(|| panel_conf(CONF_RUNTIME))
        .unwrap_or_default();
    match configured.trim().to_ascii_lowercase().as_str() {
        "podman" => Runtime::Podman,
        "docker" => Runtime::Docker,
        _ => {
            if bin_exists("docker") {
                Runtime::Docker
            } else if bin_exists("podman") {
                Runtime::Podman
            } else {
                Runtime::Docker
            }
        }
    }
}

/// 读面板 conf 区的一个键（`{ZAP_PATH}/data/server_env.yaml`）。
///
/// 管理员选的运行时存在这里（与运行环境快照同一份文件），读不到就当 `auto`。
pub(crate) fn panel_conf(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(super::zap_path().join("data/server_env.yaml")).ok()?;
    let doc: serde_yaml::Value = serde_yaml::from_str(&text).ok()?;
    doc.get("conf")?
        .get(key)?
        .get("value")?
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 统一超时 + 错误文案：bollard 的错误里已带 daemon 给出的原始原因。
async fn call<T, F>(dur: Duration, what: &str, fut: F) -> Result<T, String>
where
    F: Future<Output = Result<T, DockerError>>,
{
    match timeout(dur, fut).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(format!("{what}失败: {e}")),
        Err(_) => Err(format!("{what}超时")),
    }
}

/// 字节数转人类可读（与 `docker ls` 的观感保持一致）。
fn human_size(n: u64) -> String {
    const KB: f64 = 1024.0;
    let b = n as f64;
    if b >= KB * KB * KB {
        format!("{:.2}GB", b / (KB * KB * KB))
    } else if b >= KB * KB {
        format!("{:.2}MB", b / (KB * KB))
    } else if b >= KB {
        format!("{:.2}KB", b / KB)
    } else {
        format!("{n}B")
    }
}

/// unix 秒 → 本地时间字符串。
fn fmt_time(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

/// 把任意 serde 值转成字符串（用于枚举字段，避免绑定具体模型类型）。
fn as_text(v: &impl serde::Serialize) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|x| x.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// 列表响应：{"items": [...]}。
fn list_response(result: Result<Vec<Value>, String>) -> Response {
    match result {
        Ok(items) => Response::ok("ok", Some(json!({ "items": items }))),
        Err(e) => Response::err(-1, e),
    }
}

/// 动作响应：{"output": ...}。
fn action_response(result: Result<String, String>) -> Response {
    match result {
        Ok(output) => Response::ok("ok", Some(json!({ "output": output }))),
        Err(e) => Response::err(-1, e),
    }
}

// 环境探测

/// compose 是否可用（`docker compose version --short`）。
///
/// compose 是 CLI 插件，Engine API 没有等价端点，只能这样探测。
/// Podman 5 自带 `podman compose`；更早的版本靠 `podman-compose` 顶上。
async fn compose_available() -> bool {
    if compose_probe(&[runtime().bin(), "compose", "version", "--short"]).await {
        return true;
    }
    if runtime() == Runtime::Podman {
        return compose_probe(&["podman-compose", "version"]).await;
    }
    false
}

/// 跑一次 compose 版本探测，能成功退出即视为可用。
async fn compose_probe(cmd: &[&str]) -> bool {
    let Ok(out) = timeout(CALL_TIMEOUT, bin_cmd(cmd[0], &cmd[1..]).output()).await else {
        return false;
    };
    matches!(out, Ok(o) if o.status.success())
}

/// Docker 是否**已安装**——与 daemon 此刻跑不跑无关。
///
/// 不能拿 socket 存不存在顶替：daemon 停掉后 `/var/run/docker.sock` 就被移除，
/// 而 `/run` 是 tmpfs，重启后同样没有。那样「装了但没启动」会被判成没装，
/// 面板侧栏的容器入口会跟着消失（门禁见 zapd 的 `zap::feature`），
/// 用户会以为 Docker 没了而重装一遍。
///
/// 任一命中即算装过：CLI 二进制 → daemon socket → 服务单元 → 包管理器记录。
fn installed() -> bool {
    // Podman 的「装没装」不能用 docker 的四档去判：CLI / 单元 / 包名都不一样
    if runtime() == Runtime::Podman {
        return installed_from(
            bin_exists("podman"),
            socket_exists(),
            unit_exists("podman"),
            package_installed(&["podman", "podman-compose"]),
        );
    }
    installed_from(
        cli_exists(),
        socket_exists(),
        unit_exists("docker"),
        package_installed(&["docker-ce", "docker.io", "docker"]),
    )
}

/// 四档探测的合并规则。抽出来是为了能单测——真正要防的回归是「拿 socket 当
/// installed」：daemon 一停 socket 就没了，装了也会被判成没装。
fn installed_from(cli: bool, socket: bool, unit: bool, pkg: bool) -> bool {
    cli || socket || unit || pkg
}

/// daemon socket 是否存在（只有 daemon 正在监听时才会有）。
fn socket_exists() -> bool {
    Path::new(&socket_path()).exists()
}

/// 容器 CLI 是否已安装：常见安装路径，再用 PATH 兜一次（nix、/opt 自编译等）。
fn bin_exists(bin: &str) -> bool {
    let dirs = [
        "/usr/bin",
        "/usr/local/bin",
        "/bin",
        "/usr/sbin",
        "/usr/local/sbin",
        "/sbin",
    ];
    if dirs.iter().any(|d| Path::new(d).join(bin).exists()) {
        return true;
    }
    super::root_cmd("/bin/sh")
        .args(["-c", &format!("command -v {bin} 2>/dev/null")])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some_and(|o| !String::from_utf8_lossy(&o.stdout).trim().is_empty())
}

/// docker CLI 是否已安装（Podman 环境下由 [`installed`] 走另一条判定）。
fn cli_exists() -> bool {
    bin_exists("docker")
}

/// 服务单元是否已注册（systemd，平台差异见 [`super::svc::exists`]）。
fn unit_exists(name: &str) -> bool {
    super::svc::exists(name)
}

/// 包管理器里是否还登记着这些包。
///
/// 最后一档兜底：二进制被删、装到非标准路径、单元也没注册时仍能认出来。
/// 只查 deb / rpm 两档，查不到就当没装——容器页面还有 daemon 探测兜底。
fn package_installed(pkgs: &[&str]) -> bool {
    let stdout = |prog: &str, args: &[&str]| -> String {
        super::root_cmd(prog)
            .args(args)
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default()
    };
    // deb：docker-ce（官方源）/ docker.io（发行版源）
    let mut deb = vec!["-W", "-f=${Status}"];
    deb.extend_from_slice(pkgs);
    if stdout("dpkg-query", &deb)
        .lines()
        .any(|l| l.contains("install ok installed"))
    {
        return true;
    }
    // rpm：同上，发行版源里的包名常就是 docker / podman
    let mut rpm = vec!["-q", "--qf", "%{NAME}\n"];
    rpm.extend_from_slice(pkgs);
    stdout("rpm", &rpm)
        .lines()
        .any(|l| !l.trim().is_empty() && !l.contains("not installed"))
}

/// GET 环境状态：是否装过、daemon 是否在跑、compose 插件是否可用。
///
/// 探测失败也是**正常返回**（`installed` / `daemon` = false），前端据此展示引导，
/// 而不是弹一个看不懂的错误。
pub async fn status() -> Response {
    // 「装没装」（installed）与「在不在跑」（daemon）必须分开：装了但没启动时
    // 入口仍要保留，由容器页提示去启动，而不是把入口藏掉。
    let installed_flag = tokio::task::spawn_blocking(installed)
        .await
        .unwrap_or(false);

    let rt = runtime();
    let rootless = rootless();
    let user_usable = rt == Runtime::Podman && rootless;
    let version_label = format!("读取 {} 版本", rt.name());
    let version = match docker() {
        Ok(d) => call(CALL_TIMEOUT, &version_label, d.version()).await,
        Err(e) => Err(e),
    };

    match version {
        Ok(v) => Response::ok(
            "ok",
            Some(json!({
                "installed": true,
                "daemon": true,
                "runtime": rt.name(),
                "rootless": rootless,
                "user_usable": user_usable,
                "version": v.version,
                "api_version": v.api_version,
                "compose": compose_available().await,
                "error": "",
            })),
        ),
        Err(e) => Response::ok(
            "ok",
            Some(json!({
                "installed": installed_flag,
                "daemon": false,
                "runtime": rt.name(),
                "rootless": rootless,
                "user_usable": user_usable,
                "version": "",
                "api_version": "",
                "compose": false,
                "error": e,
            })),
        ),
    }
}

// 容器

/// 端口映射的文本形式（`0.0.0.0:8080->80/tcp`），无宿主机端口时只显示容器端口。
fn ports_text(ports: &Option<Vec<bollard::models::PortSummary>>) -> String {
    let Some(ports) = ports else {
        return String::new();
    };
    ports
        .iter()
        .map(|p| {
            let proto = as_text(&p.typ);
            match (p.ip.as_deref().filter(|s| !s.is_empty()), p.public_port) {
                (Some(ip), Some(public)) => {
                    format!("{ip}:{public}->{}/{}", p.private_port, proto)
                }
                (None, Some(public)) => format!("{public}->{}/{}", p.private_port, proto),
                _ => format!("{}/{}", p.private_port, proto),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Compose 项目名：Docker Compose 与 podman-compose 的标签键不同。
fn compose_project(labels: &Option<HashMap<String, String>>) -> String {
    let Some(labels) = labels else {
        return String::new();
    };
    ["com.docker.compose.project", "io.podman.compose.project"]
        .iter()
        .find_map(|key| labels.get(*key).cloned().filter(|v| !v.is_empty()))
        .unwrap_or_default()
}

/// 容器列表（`all = true` 含已停止的）。
///
/// 额外补 `project` 字段：从 compose label 取所属项目，供前端分组筛选。
pub async fn containers(all: bool) -> Response {
    let result = async {
        let d = docker()?;
        let list = call(
            CALL_TIMEOUT,
            "查询容器列表",
            d.list_containers(Some(ListContainersOptions {
                all,
                ..Default::default()
            })),
        )
        .await?;

        Ok(list
            .iter()
            .map(|c| {
                // 名称带前导 `/`（历史原因），去掉后前端直接展示
                let names: Vec<String> = c
                    .names
                    .clone()
                    .unwrap_or_default()
                    .iter()
                    .map(|n| n.trim_start_matches('/').to_string())
                    .collect();
                let project = compose_project(&c.labels);
                json!({
                    "ID": c.id,
                    "Names": names.join(","),
                    "Image": c.image,
                    "State": as_text(&c.state),
                    "Status": c.status,
                    "Ports": ports_text(&c.ports),
                    "CreatedAt": c.created.map(fmt_time).unwrap_or_default(),
                    "project": project,
                })
            })
            .collect::<Vec<Value>>())
    }
    .await;
    list_response(result)
}

/// 单个容器动作（白名单）。
async fn container_one(id: &str, action: &str) -> Result<String, String> {
    let d = docker()?;
    match action {
        "start" => call(ACTION_TIMEOUT, "启动容器", d.start_container(id, None)).await,
        // 先发 SIGTERM 等 10 秒，超时才由 daemon 强杀；`signal` 留空即走默认行为
        "stop" => {
            call(
                ACTION_TIMEOUT,
                "停止容器",
                d.stop_container(
                    id,
                    Some(StopContainerOptions {
                        t: Some(10),
                        ..Default::default()
                    }),
                ),
            )
            .await
        }
        "restart" => {
            call(
                ACTION_TIMEOUT,
                "重启容器",
                d.restart_container(
                    id,
                    Some(RestartContainerOptions {
                        t: Some(10),
                        ..Default::default()
                    }),
                ),
            )
            .await
        }
        "pause" => call(ACTION_TIMEOUT, "暂停容器", d.pause_container(id)).await,
        "unpause" => call(ACTION_TIMEOUT, "恢复容器", d.unpause_container(id)).await,
        "kill" => {
            call(
                ACTION_TIMEOUT,
                "强制停止容器",
                d.kill_container(
                    id,
                    Some(KillContainerOptions {
                        signal: "SIGKILL".to_string(),
                    }),
                ),
            )
            .await
        }
        // 面板上删除的多半是运行中的容器，force 省掉「先停再删」两步
        "remove" => {
            call(
                ACTION_TIMEOUT,
                "删除容器",
                d.remove_container(
                    id,
                    Some(RemoveContainerOptions {
                        force: true,
                        ..Default::default()
                    }),
                ),
            )
            .await
        }
        _ => Err(format!("不支持的容器操作: {action}")),
    }?;
    Ok(id.to_string())
}

/// 批量容器动作：逐个执行，返回失败明细（一个失败不影响其余）。
pub async fn container_action(ids: &[String], action: &str) -> Response {
    let mut failed: Vec<Value> = Vec::new();
    let mut succeeded = 0usize;

    for id in ids {
        match container_one(id, action).await {
            Ok(_) => succeeded += 1,
            Err(e) => failed.push(json!({ "id": id, "error": e })),
        }
    }

    Response::ok(
        "ok",
        Some(json!({ "succeeded": succeeded, "failed": failed })),
    )
}

/// 容器详情：透传 `inspect` 的原始 JSON 对象。
pub async fn container_inspect(id: &str) -> Response {
    let result = async {
        let d = docker()?;
        let info = call(CALL_TIMEOUT, "查询容器详情", d.inspect_container(id, None)).await?;
        serde_json::to_value(info).map_err(|e| format!("序列化容器详情失败: {e}"))
    }
    .await;
    match result {
        Ok(v) => Response::ok("ok", Some(v)),
        Err(e) => Response::err(-1, e),
    }
}

/// 把 `--since` 的相对时间（10m / 1h / 24h）换算成 unix 秒。
fn since_to_unix(since: &str) -> i32 {
    let s = since.trim();
    let (num, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let Ok(n) = num.parse::<i64>() else {
        return 0;
    };
    let secs = match unit {
        "s" => n,
        "m" => n * 60,
        "h" => n * 3600,
        "d" => n * 86400,
        _ => n * 60, // 无单位按分钟处理，与 docker CLI 的默认行为一致
    };
    (chrono::Utc::now().timestamp() - secs) as i32
}

/// 容器日志尾部（一次性拉取；前端按需轮询实现跟随）。
pub async fn container_logs(
    id: &str,
    tail: Option<u32>,
    since: Option<&str>,
    timestamps: bool,
) -> Response {
    let result = async {
        let d = docker()?;
        let opts = LogsOptions {
            stdout: true,
            stderr: true,
            timestamps,
            tail: tail.unwrap_or(200).to_string(),
            since: since.map(since_to_unix).unwrap_or(0),
            ..Default::default()
        };
        let mut stream = d.logs(id, Some(opts));
        let mut buf: Vec<u8> = Vec::new();
        while let Some(item) = timeout(CALL_TIMEOUT, stream.next())
            .await
            .map_err(|_| "读取容器日志超时".to_string())?
        {
            // 只要进程还在输出就续等，超时按「单帧等待」计
            match item {
                Ok(chunk) => buf.extend_from_slice(&log_bytes(chunk)),
                Err(e) => return Err(format!("读取容器日志失败: {e}")),
            }
        }
        Ok(String::from_utf8_lossy(&buf).to_string())
    }
    .await;
    match result {
        Ok(log) => Response::ok("ok", Some(json!({ "log": log }))),
        Err(e) => Response::err(-1, e),
    }
}

/// 实时资源快照：对每个运行中的容器取一次 `stats`（等价 `docker stats --no-stream`）。
///
/// CPU 百分比按「自容器启动以来的累计占用」计算——与 `docker stats --no-stream`
/// 的首帧口径一致（CLI 也是拿不到上一次采样，只能算累计值）。
pub async fn stats() -> Response {
    let result = async {
        let d = docker()?;
        let running = call(
            CALL_TIMEOUT,
            "查询运行中的容器",
            d.list_containers(Some(ListContainersOptions::default())),
        )
        .await?;

        let mut tasks = tokio::task::JoinSet::new();
        for c in running {
            let id = match c.id.clone() {
                Some(id) => id,
                None => continue,
            };
            let name = c
                .names
                .clone()
                .unwrap_or_default()
                .first()
                .map(|n| n.trim_start_matches('/').to_string())
                .unwrap_or_else(|| id.clone());
            let d = d.clone();
            tasks.spawn(async move {
                let mut stream = d.stats(
                    &id,
                    Some(StatsOptions {
                        stream: false,
                        one_shot: false,
                    }),
                );
                let one = stream.next().await;
                (name, one)
            });
        }

        let mut items: Vec<Value> = Vec::new();
        while let Some(res) = tasks.join_next().await {
            let Ok((name, one)) = res else { continue };
            let Some(Ok(s)) = one else { continue };
            // 走 JSON 取值：不绑定具体模型字段，API 版本差异不会编译失败
            let v = serde_json::to_value(&s).unwrap_or_default();
            let cpu = {
                let total = v["cpu_stats"]["cpu_usage"]["total_usage"]
                    .as_u64()
                    .unwrap_or(0);
                let system = v["cpu_stats"]["system_cpu_usage"].as_u64().unwrap_or(0);
                let cpus = v["cpu_stats"]["online_cpus"].as_u64().unwrap_or(1).max(1);
                if system > 0 {
                    total as f64 / system as f64 * cpus as f64 * 100.0
                } else {
                    0.0
                }
            };
            let mem = v["memory_stats"]["usage"].as_u64().unwrap_or(0);
            let limit = v["memory_stats"]["limit"].as_u64().unwrap_or(0);
            let mem_perc = if limit > 0 {
                mem as f64 / limit as f64 * 100.0
            } else {
                0.0
            };
            items.push(json!({
                "Name": name,
                "CPUPerc": format!("{cpu:.2}%"),
                "MemUsage": format!("{} / {}", human_size(mem), human_size(limit)),
                "MemPerc": format!("{mem_perc:.2}%"),
            }));
        }
        Ok(items)
    }
    .await;
    list_response(result)
}

// 镜像

/// 镜像列表（含悬空镜像）。
pub async fn images() -> Response {
    let result = async {
        let d = docker()?;
        let list = call(
            CALL_TIMEOUT,
            "查询镜像列表",
            d.list_images(Some(ListImagesOptions {
                all: true,
                ..Default::default()
            })),
        )
        .await?;
        // API 不直接给「被多少容器使用」，用容器列表统计
        let containers = call(
            CALL_TIMEOUT,
            "查询容器列表",
            d.list_containers(Some(ListContainersOptions {
                all: true,
                ..Default::default()
            })),
        )
        .await?;

        // 一个镜像 ID 可以挂多个名字（`docker tag`、构建时多个 `-t`）：
        // daemon 只返回一条记录（repo_tags 里带着全部名字），若只取第一个，
        // 其余名字在面板里就凭空消失了 —— 故每个名字单独一行，与 `docker images` 观感一致。
        let mut items: Vec<Value> = Vec::new();
        for img in list.iter() {
            let short = img.id.strip_prefix("sha256:").unwrap_or(img.id.as_str());
            let in_use = containers
                .iter()
                .filter(|c| {
                    c.image_id.as_deref() == Some(img.id.as_str())
                        || c.image
                            .as_deref()
                            .map(|s| {
                                s == short
                                    || s.strip_prefix("sha256:")
                                        .unwrap_or(s)
                                        .starts_with(&short[..short.len().min(12)])
                            })
                            .unwrap_or(false)
                })
                .count();
            let size = human_size(img.size as u64);
            let created = fmt_time(img.created);
            let named: Vec<&String> = img
                .repo_tags
                .iter()
                .filter(|t| !t.is_empty() && !t.starts_with("<none>"))
                .collect();

            // 悬空镜像：没有任何名字，ID 就是它唯一的引用
            if named.is_empty() {
                items.push(json!({
                    "ID": img.id,
                    "Repository": "<none>",
                    "Tag": "<none>",
                    "Ref": img.id,
                    "SharedTags": 0,
                    "Size": size,
                    "CreatedAt": created,
                    "Containers": in_use.to_string(),
                }));
                continue;
            }

            for full in named.iter() {
                // `host:5000/nginx:latest` 这类带端口的引用从最后一个冒号切，
                // 仓库名里的冒号不能被当成 tag 分隔符
                let (repo, tag) = full
                    .rsplit_once(':')
                    .map(|(r, t)| (r.to_string(), t.to_string()))
                    .unwrap_or_else(|| ((*full).clone(), "latest".to_string()));
                items.push(json!({
                    "ID": img.id,
                    "Repository": repo,
                    "Tag": tag,
                    // 删除 / 运行都按「名字」走：同一个 ID 有多个名字时，
                    // 用 ID 删除会把其余名字一起干掉（force 下更是不留余地）
                    "Ref": *full,
                    "SharedTags": named.len(),
                    "Size": size,
                    "CreatedAt": created,
                    "Containers": in_use.to_string(),
                }));
            }
        }
        Ok(items)
    }
    .await;
    list_response(result)
}

/// 镜像动作：pull（引用）/ remove（镜像 ID 或引用）/ prune（清理悬空镜像）。
pub async fn image_action(id: &str, action: &str) -> Response {
    let result = async {
        let d = docker()?;
        match action {
            "pull" => {
                let (from_image, tag) = match id.rsplit_once(':') {
                    // 注意区分 `nginx:latest` 与 `host:5000/nginx`（后者带端口，不是 tag）
                    Some((img, t)) if !t.contains('/') => (img.to_string(), t.to_string()),
                    _ => (id.to_string(), "latest".to_string()),
                };
                let mut stream = d.create_image(
                    Some(CreateImageOptions {
                        from_image: Some(from_image),
                        tag: Some(tag),
                        ..Default::default()
                    }),
                    None,
                    None,
                );
                let mut last = String::new();
                while let Some(item) = timeout(LONG_TIMEOUT, stream.next())
                    .await
                    .map_err(|_| "拉取镜像超时".to_string())?
                {
                    match item {
                        Ok(info) => {
                            if let Some(status) = info.status {
                                last = status;
                            }
                        }
                        Err(e) => return Err(format!("拉取镜像失败: {e}")),
                    }
                }
                Ok(last)
            }
            "remove" => {
                call(
                    ACTION_TIMEOUT,
                    "删除镜像",
                    d.remove_image(
                        id,
                        Some(RemoveImageOptions {
                            force: true,
                            ..Default::default()
                        }),
                        None,
                    ),
                )
                .await?;
                Ok(String::new())
            }
            "prune" => {
                let mut filters = HashMap::new();
                filters.insert("dangling".to_string(), vec!["true".to_string()]);
                let res = call(
                    ACTION_TIMEOUT,
                    "清理悬空镜像",
                    d.prune_images(Some(PruneImagesOptions {
                        filters: Some(filters),
                    })),
                )
                .await?;
                let deleted = res.images_deleted.map(|v| v.len()).unwrap_or(0);
                Ok(format!(
                    "已清理 {deleted} 个悬空镜像，释放 {}",
                    human_size(res.space_reclaimed.unwrap_or(0) as u64)
                ))
            }
            _ => Err(format!("不支持的镜像操作: {action}")),
        }
    }
    .await;
    action_response(result)
}

// 容器快启 / 镜像详情 / 镜像构建

/// 容器名白名单：字母或数字开头，其余为字母数字与 `. _ -`，最长 63。
fn valid_container_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// 解析端口映射：`[IP:]宿主机端口:容器端口[/tcp|udp|sctp]`。
///
/// 宿主机端口允许留空（由 daemon 随机分配），与 `docker run -p` 的语义保持一致。
/// 返回 `(容器侧 "port/proto", PortBinding)`。
fn parse_port_spec(spec: &str) -> Result<(String, bollard::models::PortBinding), String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("端口映射不能为空".into());
    }
    let (body, proto) = match spec.split_once('/') {
        Some((b, p)) => {
            let p = p.to_ascii_lowercase();
            if !matches!(p.as_str(), "tcp" | "udp" | "sctp") {
                return Err(format!("不支持的端口协议: {spec}"));
            }
            (b, p)
        }
        None => (spec, "tcp".to_string()),
    };
    let parts: Vec<&str> = body.split(':').collect();
    let (ip, host, container) = match parts.as_slice() {
        // 只写容器端口时宿主机端口留空，由 daemon 随机分配（同 `docker run -p 80`）
        [c] => (None, "", *c),
        [h, c] => (None, *h, *c),
        [i, h, c] => (Some(*i), *h, *c),
        _ => {
            return Err(format!(
                "端口映射格式应为 [IP:]宿主机端口:容器端口，收到: {spec}"
            ));
        }
    };
    let container = container.trim();
    if container.is_empty() || container.parse::<u16>().is_err() {
        return Err(format!("容器端口不合法: {spec}"));
    }
    let host = host.trim();
    if !host.is_empty() && host.parse::<u16>().is_err() {
        return Err(format!("宿主机端口不合法: {spec}"));
    }
    if let Some(ip) = ip {
        let ip = ip.trim();
        if ip.is_empty() {
            return Err(format!("绑定地址不合法: {spec}"));
        }
        // 只接受点分 IPv4 / 简单 IPv6，避免塞入奇怪字符
        if !ip
            .chars()
            .all(|c| c.is_ascii_hexdigit() || matches!(c, '.' | ':'))
        {
            return Err(format!("绑定地址不合法: {spec}"));
        }
    }
    Ok((
        format!("{container}/{proto}"),
        bollard::models::PortBinding {
            host_ip: ip.map(|s| s.trim().to_string()),
            host_port: (!host.is_empty()).then(|| host.to_string()),
        },
    ))
}

/// 重启策略白名单。
fn parse_restart_policy(restart: &str) -> Result<Option<bollard::models::RestartPolicy>, String> {
    use bollard::models::{RestartPolicy, RestartPolicyNameEnum};
    let name = match restart.trim() {
        "" => return Ok(None),
        "no" => RestartPolicyNameEnum::NO,
        "always" => RestartPolicyNameEnum::ALWAYS,
        "unless-stopped" => RestartPolicyNameEnum::UNLESS_STOPPED,
        "on-failure" => RestartPolicyNameEnum::ON_FAILURE,
        other => return Err(format!("不支持的重启策略: {other}")),
    };
    Ok(Some(RestartPolicy {
        name: Some(name),
        maximum_retry_count: None,
    }))
}

/// 容器快启：等价 `docker run -d`（创建 + 启动一步到位），返回新容器 ID。
///
/// 面板「镜像」列表的启动按钮用。只接受白名单参数，参数走 Engine API 而不拼命令：
/// 端口映射解析成 `HostConfig.port_bindings`，`name` 只作为创建参数。
pub async fn container_run(image: &str, name: &str, ports: &[String], restart: &str) -> Response {
    let result = async {
        use bollard::models::{ContainerCreateBody, HostConfig, PortMap};

        let d = docker()?;
        let image = image.trim();
        if image.is_empty() {
            return Err("镜像不能为空".to_string());
        }
        let name = name.trim();
        if !name.is_empty() && !valid_container_name(name) {
            return Err("容器名不合法（字母数字开头，可含 . _ -，最长 63 字符）".to_string());
        }
        if ports.len() > 32 {
            return Err("端口映射过多（上限 32 条）".to_string());
        }

        let mut exposed_ports: Vec<String> = Vec::new();
        let mut port_bindings: PortMap = HashMap::new();
        for spec in ports {
            let (key, binding) = parse_port_spec(spec)?;
            if !exposed_ports.contains(&key) {
                exposed_ports.push(key.clone());
            }
            let entry = port_bindings.entry(key).or_insert_with(|| Some(Vec::new()));
            if let Some(list) = entry.as_mut() {
                list.push(binding);
            }
        }
        let policy = parse_restart_policy(restart)?;

        let config = ContainerCreateBody {
            image: Some(image.to_string()),
            exposed_ports: (!exposed_ports.is_empty()).then_some(exposed_ports),
            host_config: Some(HostConfig {
                port_bindings: (!port_bindings.is_empty()).then_some(port_bindings),
                restart_policy: policy,
                ..Default::default()
            }),
            ..Default::default()
        };
        let created = call(
            ACTION_TIMEOUT,
            "创建容器",
            d.create_container(
                Some(CreateContainerOptions {
                    name: (!name.is_empty()).then(|| name.to_string()),
                    ..Default::default()
                }),
                config,
            ),
        )
        .await?;
        let id = created.id;
        if id.is_empty() {
            return Err("daemon 未返回容器 ID".to_string());
        }
        call(ACTION_TIMEOUT, "启动容器", d.start_container(&id, None)).await?;

        Ok(json!({
            "id": id,
            "name": if name.is_empty() { short_id(&id) } else { name.to_string() },
            "image": image,
        }))
    }
    .await;

    match result {
        Ok(v) => Response::ok("容器已启动", Some(v)),
        Err(e) => Response::err(-1, e),
    }
}

/// 容器 ID 短形式（12 位，和 `docker ps` 的观感一致）。
fn short_id(id: &str) -> String {
    id.chars().take(12).collect()
}

/// 镜像详情：原始 inspect JSON + 构建历史 + 一份前端直接可用的摘要。
///
/// inspect 整份透传（体积大但一次拿全，前端「Inspect」页签要的就是原文），
/// 摘要字段从 JSON 里取，避免绑定 bollard 各版本的模型字段类型。
pub async fn image_inspect(id: &str) -> Response {
    let result = async {
        let d = docker()?;
        let id = id.trim();
        if id.is_empty() {
            return Err("镜像 ID 不能为空".to_string());
        }
        let insp = call(CALL_TIMEOUT, "查询镜像详情", d.inspect_image(id)).await?;
        let insp = serde_json::to_value(&insp)
            .map_err(|e| format!("序列化镜像详情失败: {e}"))?;
        let history = call(CALL_TIMEOUT, "查询镜像历史", d.image_history(id)).await?;

        let str_of = |v: &Value, key: &str| -> String {
            v.get(key)
                .and_then(|x| x.as_str())
                .unwrap_or_default()
                .to_string()
        };
        let size = insp.get("Size").and_then(|v| v.as_i64()).unwrap_or(0);
        let created = str_of(&insp, "Created");
        let config = insp.get("Config").cloned().unwrap_or(Value::Null);
        let cmd = config
            .get("Cmd")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let entrypoint = config
            .get("Entrypoint")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let layers = insp
            .get("RootFS")
            .and_then(|v| v.get("Layers"))
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);

        let history: Vec<Value> = history
            .iter()
            .map(|h| {
                json!({
                    "Id": h.id,
                    "Created": h.created,
                    "CreatedAt": fmt_time(h.created),
                    "CreatedBy": h.created_by,
                    "Tags": h.tags.join(", "),
                    "Size": h.size.max(0) as u64,
                    "SizeText": human_size(h.size.max(0) as u64),
                    "Comment": h.comment,
                })
            })
            .collect();

        Ok(json!({
            "inspect": insp,
            "history": history,
            "summary": {
                "id": str_of(&insp, "Id"),
                "tags": insp.get("RepoTags").and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>())
                    .unwrap_or_default(),
                "size": size.max(0) as u64,
                "sizeText": human_size(size.max(0) as u64),
                "created": created,
                "architecture": str_of(&insp, "Architecture"),
                "os": str_of(&insp, "Os"),
                "dockerVersion": str_of(&insp, "DockerVersion"),
                "author": str_of(&insp, "Author"),
                "comment": str_of(&insp, "Comment"),
                "cmd": cmd,
                "entrypoint": entrypoint,
                "workdir": config.get("WorkingDir").and_then(|v| v.as_str()).unwrap_or_default(),
                "env": config.get("Env").cloned().unwrap_or(Value::Array(vec![])),
                "exposedPorts": config.get("ExposedPorts").cloned().unwrap_or(Value::Object(Default::default())),
                "labels": config.get("Labels").cloned().unwrap_or(Value::Object(Default::default())),
                "layers": layers,
            }
        }))
    }
    .await;

    match result {
        Ok(v) => Response::ok("ok", Some(v)),
        Err(e) => Response::err(-1, e),
    }
}

/// build-arg 名字白名单：`[A-Za-z_][A-Za-z0-9_]*`。
fn valid_build_arg_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

/// 平台串白名单：`os/arch[/variant]`，仅允许小写字母数字与 `/ . _ -`。
fn valid_platform(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 64
        && p.contains('/')
        && p.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '/' | '.' | '_' | '-')
        })
}

fn now_stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// 用 Containerfile / Dockerfile 构建镜像（长任务，后台执行）。
///
/// 校验全部前置完成后才起进程，之后接口立即返回；输出逐行落到 `log_path`，
/// 进程退出时追加 `__ZAP_DONE__ <exit_code>`（与 `cron::run` 同一套约定），
/// 前端据此看实时日志 / 判定成败。
///
/// 为什么用 CLI 而不是 Engine API：构建要走 BuildKit，Engine API 的 build 端点
/// 需要 SDK 侧拼 tar 上下文，代价大且拿不到和 `docker build` 一致的输出流。
#[allow(clippy::too_many_arguments)]
pub async fn image_build(
    run_id: String,
    log_path: String,
    context_dir: String,
    containerfile: String,
    tags: Vec<String>,
    build_args: Vec<DockerBuildArg>,
    platform: String,
    no_cache: bool,
    pull: bool,
) -> Response {
    use std::io::Write;

    // 校验（失败直接同步返回，前端能立刻看到原因）
    let log_path = match super::cron::safe_log_path(&log_path) {
        Ok(p) => p,
        Err(e) => return Response::err(-1, e),
    };
    if tags.is_empty() {
        return err_response("至少需要一个镜像名（tag）");
    }
    if tags.len() > 8 {
        return err_response("镜像名过多（上限 8 个）");
    }
    for t in &tags {
        if !valid_image_ref(t) {
            return err_response(&format!(
                "镜像名不合法: {t}（只允许小写字母数字与 . _ - /，可带 :tag）"
            ));
        }
    }
    if !platform.trim().is_empty() && !valid_platform(platform.trim()) {
        return err_response(&format!("构建平台不合法: {platform}"));
    }
    if build_args.len() > 64 {
        return err_response("构建参数过多（上限 64 个）");
    }
    for a in &build_args {
        if !valid_build_arg_key(&a.key) {
            return err_response(&format!("构建参数名不合法: {}", a.key));
        }
        if a.value.len() > 8192 || a.value.contains('\0') {
            return err_response(&format!("构建参数值过长或含非法字符: {}", a.key));
        }
    }

    // 上下文 / Containerfile：绝对路径、无 `..`、真实存在，且 Containerfile 必须在上下文内
    let ctx = match safe_existing_dir(&context_dir) {
        Ok(p) => p,
        Err(e) => return err_response(&e),
    };
    let file = match safe_existing_file(&containerfile) {
        Ok(p) => p,
        Err(e) => return err_response(&e),
    };
    if !file.starts_with(&ctx) {
        return err_response("Containerfile 必须位于构建上下文目录内");
    }

    // `safe_log_path` 已保证父目录在 data/users 下，这里只是补建出来
    if let Some(parent) = log_path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return Response::err(-1, format!("创建日志目录失败: {e}"));
        }
        // 用户目录属主交给面板进程（面板要自己写 crontab / 云存储配置）
        if let Err(e) = super::ensure_panel_dir_for_path(parent) {
            return Response::err(-1, format!("修改日志目录属主失败: {e}"));
        }
    }

    // 组装参数（全部作为独立 argv 传递，无 shell 参与，无注入面）
    let tags: Vec<String> = tags.iter().map(|t| normalize_image_tag(t)).collect();
    // `--progress=plain` 只在 BuildKit 下有效，用环境变量表达更稳妥
    let mut args: Vec<String> = vec!["build".to_string()];
    args.push("--file".to_string());
    args.push(file.to_string_lossy().to_string());
    for t in &tags {
        args.push("--tag".to_string());
        args.push(t.clone());
    }
    for a in &build_args {
        args.push("--build-arg".to_string());
        args.push(format!("{}={}", a.key, a.value));
    }
    if !platform.trim().is_empty() {
        args.push("--platform".to_string());
        args.push(platform.trim().to_string());
    }
    if no_cache {
        args.push("--no-cache".to_string());
    }
    if pull {
        args.push("--pull".to_string());
    }
    args.push(ctx.to_string_lossy().to_string());

    // 打开日志并起进程
    let mut log = match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        Ok(f) => f,
        Err(e) => return Response::err(-1, format!("打开日志失败: {e}")),
    };
    let _ = writeln!(
        log,
        "=== [{}] {} image build {run_id} ===",
        now_stamp(),
        runtime().name()
    );
    let _ = writeln!(log, "context : {}", ctx.display());
    let _ = writeln!(log, "file    : {}", file.display());
    let _ = writeln!(log, "tags    : {}", tags.join(", "));
    if !build_args.is_empty() {
        // 只记参数名：build-arg 的值常常是密钥，不落盘（docker 自己的输出里若回显，需自行注意）
        let keys: Vec<&str> = build_args.iter().map(|a| a.key.as_str()).collect();
        let _ = writeln!(log, "args    : {}", keys.join(", "));
    }
    if !platform.trim().is_empty() {
        let _ = writeln!(log, "platform: {}", platform.trim());
    }
    let _ = writeln!(log, "cmd     : {} {}", runtime().bin(), args.join(" "));
    let _ = writeln!(log, "---");
    let _ = log.flush();
    let log_stderr = match log.try_clone() {
        Ok(f) => f,
        Err(e) => return Response::err(-1, format!("准备日志失败: {e}")),
    };

    let child = docker_cmd(args)
        .env("BUILDKIT_PROGRESS", "plain")
        .stdout(std::process::Stdio::from(log))
        .stderr(std::process::Stdio::from(log_stderr))
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            let rt = runtime().name();
            let msg = if e.kind() == std::io::ErrorKind::NotFound {
                format!("未检测到 {rt} 命令，请先在宿主机安装 {rt}")
            } else {
                format!("启动 {rt} build 失败: {e}")
            };
            append_log(&log_path, &format!("\n!!! {msg}"), Some(-1));
            return Response::err(-1, msg);
        }
    };
    let pid = child.id().unwrap_or(0);

    // 等待进程结束并落完成标记：前端 / zapd 都靠它判定状态
    let log_for_done = log_path.clone();
    tokio::spawn(async move {
        let code = match child.wait().await {
            Ok(status) => status.code().unwrap_or(-1),
            Err(_) => -1,
        };
        append_log(&log_for_done, "", Some(code));
    });

    Response::ok(
        "镜像构建已开始",
        Some(json!({
            "run_id": run_id,
            "pid": pid,
            "log": log_path.to_string_lossy(),
            "tags": tags,
        })),
    )
}

/// 统一的错误返回（构建校验阶段用，避免到处写 `Response::err`）。
fn err_response(msg: &str) -> Response {
    Response::err(-1, msg.to_string())
}

/// 追加一段文本与完成标记（`code` 为 None 时只追加文本）。
fn append_log(path: &Path, text: &str, code: Option<i32>) {
    use std::io::Write;
    let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    else {
        return;
    };
    if !text.is_empty() {
        let _ = write!(f, "{text}");
    }
    if let Some(code) = code {
        let _ = writeln!(f, "\n__ZAP_DONE__ {code}");
    }
    let _ = f.flush();
}

/// 校验绝对目录：无 `..`、存在且为目录。
fn safe_existing_dir(path: &str) -> Result<PathBuf, String> {
    let p = safe_abs_path(path)?;
    if !p.is_dir() {
        return Err(format!("路径不存在或不是目录: {}", p.display()));
    }
    Ok(p)
}

/// 校验绝对文件：无 `..`、存在且为普通文件。
fn safe_existing_file(path: &str) -> Result<PathBuf, String> {
    let p = safe_abs_path(path)?;
    if !p.is_file() {
        return Err(format!("文件不存在: {}", p.display()));
    }
    Ok(p)
}

/// 绝对路径基础校验（不解析符号链接：调用方随后会做前缀包含判断）。
fn safe_abs_path(path: &str) -> Result<PathBuf, String> {
    let path = path.trim();
    if path.is_empty() {
        return Err("路径不能为空".to_string());
    }
    let p = PathBuf::from(path);
    if !p.is_absolute() {
        return Err(format!("路径必须是绝对路径: {path}"));
    }
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!("路径不合法: {path}"));
    }
    Ok(p)
}

// 数据卷

/// 数据卷列表。
pub async fn volumes() -> Response {
    let result = async {
        let d = docker()?;
        let resp = call(
            CALL_TIMEOUT,
            "查询数据卷列表",
            d.list_volumes(Some(ListVolumesOptions::default())),
        )
        .await?;
        Ok(resp
            .volumes
            .unwrap_or_default()
            .iter()
            .map(|v| {
                json!({
                    "Name": v.name,
                    "Driver": v.driver,
                    "Mountpoint": v.mountpoint,
                    "DataDir": volume_data_dir(v),
                    "Scope": as_text(&v.scope),
                    "CreatedAt": v.created_at.as_ref().map(|t| t.to_string()).unwrap_or_default(),
                })
            })
            .collect::<Vec<Value>>())
    }
    .await;
    list_response(result)
}

/// 卷数据真正所在的宿主机目录。
///
/// bind mount 卷（`type=none` + `device=路径`）的 `Mountpoint` 仍指向 daemon 默认目录
/// `/var/lib/docker/volumes/<name>/_data`，真实数据在 `Options.device` 里；
/// 面板展示的是后者，否则用户会以为数据没落到自己的账号目录下。
fn volume_data_dir(v: &Volume) -> String {
    v.options
        .get("device")
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| v.mountpoint.clone())
}

/// 数据卷动作：create / remove / prune（清理未使用的卷）。
///
/// `owner_home` / `owner_user` 非空时，create 建的是 bind mount 卷：
/// 数据落在该账号 home 下的 `volumes/{name}`，见 [`prepare_bind_dir`]。
pub async fn volume_action(
    name: &str,
    action: &str,
    owner_home: &str,
    owner_user: &str,
) -> Response {
    let result = async {
        let d = docker()?;
        match action {
            "create" => {
                // 两个落点共用同一套卷名校验：默认目录那边 daemon 也会查，
                // 但提前挡住能给出中文提示，也避免奇怪的名字先被建出来
                validate_volume_name(name)?;
                // 指定了归属就落到用户 home（bind mount）；否则用 daemon 默认位置
                let bind = if !owner_home.is_empty() && !owner_user.is_empty() {
                    Some(prepare_bind_dir(owner_home, name, owner_user)?)
                } else {
                    None
                };
                // 同名卷已存在时 daemon 直接返回旧卷，不会把数据搬去 home：
                // 先探一次，免得提示"已创建"而数据其实还在原处（多半是系统目录）
                if let Ok(v) = call(CALL_TIMEOUT, "查询数据卷", d.inspect_volume(name)).await {
                    return Ok(format!(
                        "数据卷 {} 已存在（数据目录 {}）；要迁到账号目录请先删除该卷再重建",
                        v.name,
                        volume_data_dir(&v)
                    ));
                }
                let driver_opts = bind.as_ref().map(|dir| {
                    let mut m = HashMap::new();
                    // 三件套是 local driver 的 bind mount 约定：type=none + device=路径 + o=bind
                    m.insert("type".to_string(), "none".to_string());
                    m.insert("device".to_string(), dir.clone());
                    m.insert("o".to_string(), "bind".to_string());
                    m
                });
                let v = call(
                    ACTION_TIMEOUT,
                    "创建数据卷",
                    d.create_volume(VolumeCreateRequest {
                        name: Some(name.to_string()),
                        driver: bind.as_ref().map(|_| "local".to_string()),
                        driver_opts,
                        ..Default::default()
                    }),
                )
                .await?;
                Ok(format!(
                    "已创建数据卷 {}（数据目录 {}）",
                    v.name,
                    volume_data_dir(&v)
                ))
            }
            "remove" => {
                call(
                    ACTION_TIMEOUT,
                    "删除数据卷",
                    d.remove_volume(name, None::<RemoveVolumeOptions>),
                )
                .await?;
                Ok(String::new())
            }
            "prune" => {
                let res = call(
                    ACTION_TIMEOUT,
                    "清理未使用数据卷",
                    d.prune_volumes(None::<PruneVolumesOptions>),
                )
                .await?;
                let deleted = res.volumes_deleted.map(|v| v.len()).unwrap_or(0);
                Ok(format!(
                    "已清理 {deleted} 个数据卷，释放 {}",
                    human_size(res.space_reclaimed.unwrap_or(0) as u64)
                ))
            }
            _ => Err(format!("不支持的数据卷操作: {action}")),
        }
    }
    .await;
    action_response(result)
}

/// 卷名白名单：与 docker CLI 一致 —— 字母数字开头，其后可含 `_.-`。
///
/// 卷名会被拼进宿主机路径（bind 卷）或直接交给 daemon，所以这里连 `.` / `..`
/// 与路径分隔符一并挡掉，避免穿越。
fn validate_volume_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 255
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "非法的数据卷名: {name}（只允许字母数字开头，可含 _ . -）"
        ))
    }
}

/// 准备 bind mount 的数据目录 `{home}/volumes/{name}`，返回其绝对路径。
///
/// 多用户环境下卷数据要落在账号自己的 home 里：这样才进得了该用户的磁盘配额，
/// 也能跟着 home 一起被备份，而不是闷在 `/var/lib/docker/volumes`（只有 root 看得到）。
///
/// 拼出来的是**宿主机路径**，而卷名直接来自请求，所以这里必须自己挡住路径穿越：
/// 只接受 docker 允许的字符集（字母数字与 `_.-`），并排除 `.` / `..`。
fn prepare_bind_dir(home: &str, name: &str, owner: &str) -> Result<String, String> {
    validate_volume_name(name)?;
    let home = home.trim_end_matches('/');
    if !home.starts_with('/') || home.contains("..") {
        return Err(format!("非法的家目录: {home}"));
    }

    let root = PathBuf::from(format!("{home}/volumes"));
    if !root.exists() {
        // 首次创建时把 volumes 一并归给该账号，用户在文件管理器里才进得去
        create_owned(&root, owner)?;
    }
    let dir = root.join(name);
    create_owned(&dir, owner)?;
    Ok(dir.to_string_lossy().to_string())
}

/// 建目录并归 `owner` 所有，权限 755。
///
/// 755 + 属主本人：容器进程以 root 运行时照样能写（root 不受 DAC 限制），
/// 以镜像内普通 uid 运行时需要自行 chown —— 与 docker 原生 bind mount 的行为一致。
fn create_owned(dir: &Path, owner: &str) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("创建目录失败 {}: {e}", dir.display()))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("设置目录权限失败 {}: {e}", dir.display()))?;
    chown_to(dir, owner)
}

/// 把路径属主设成指定 Linux 账号（uid / gid 以系统记录为准）。
fn chown_to(path: &Path, owner: &str) -> Result<(), String> {
    let cname = std::ffi::CString::new(owner).map_err(|_| format!("非法的账号名: {owner}"))?;
    // SAFETY: getpwnam 返回进程持有的静态结构，这里只当场读两个整数，不保留指针
    let (uid, gid) = unsafe {
        let pw = libc::getpwnam(cname.as_ptr());
        if pw.is_null() {
            return Err(format!("系统账号不存在: {owner}"));
        }
        ((*pw).pw_uid, (*pw).pw_gid)
    };
    std::os::unix::fs::chown(path, Some(uid), Some(gid))
        .map_err(|e| format!("设置属主失败 {}: {e}", path.display()))
}

// 网络

/// 网络列表。
pub async fn networks() -> Response {
    let result = async {
        let d = docker()?;
        let list = call(
            CALL_TIMEOUT,
            "查询网络列表",
            d.list_networks(Some(ListNetworksOptions::default())),
        )
        .await?;
        Ok(list
            .iter()
            .map(|n| {
                json!({
                    "Name": n.name,
                    "ID": n.id,
                    "Driver": n.driver,
                    "Scope": n.scope,
                    "IPv6": n.enable_ipv6.unwrap_or(false),
                    "CreatedAt": n.created.as_ref().map(|t| t.to_string()).unwrap_or_default(),
                })
            })
            .collect::<Vec<Value>>())
    }
    .await;
    list_response(result)
}

/// 网络动作：create（可指定 driver）/ remove / prune。
pub async fn network_action(name: &str, action: &str, driver: Option<&str>) -> Response {
    let result = async {
        let d = docker()?;
        match action {
            "create" => {
                let res = call(
                    ACTION_TIMEOUT,
                    "创建网络",
                    d.create_network(NetworkCreateRequest {
                        name: name.to_string(),
                        driver: Some(
                            driver
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("bridge")
                                .to_string(),
                        ),
                        ..Default::default()
                    }),
                )
                .await?;
                Ok(format!("已创建网络 {}", res.id))
            }
            "remove" => {
                call(ACTION_TIMEOUT, "删除网络", d.remove_network(name)).await?;
                Ok(String::new())
            }
            "prune" => {
                let res = call(ACTION_TIMEOUT, "清理未使用网络", d.prune_networks(None)).await?;
                let deleted = res.networks_deleted.map(|v| v.len()).unwrap_or(0);
                Ok(format!("已清理 {deleted} 个网络"))
            }
            _ => Err(format!("不支持的网络操作: {action}")),
        }
    }
    .await;
    action_response(result)
}

// Compose（CLI 插件，Engine API 无对应端点）

/// 构造一个清空环境、仅带安全 PATH 的容器命令（docker 或 podman，看运行时）。
///
/// 参数写成泛型是为了让「参数需要动态拼接」的场景（如 `docker build` 的多个
/// `--tag` / `--build-arg`）能直接传 `Vec<String>`，而固定子命令仍可传字面量数组。
fn docker_cmd<I, S>(args: I) -> Command
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    bin_cmd(runtime().bin(), args)
}

/// 同上，但程序名自己给（`podman-compose` 这类不在运行时里的命令）。
fn bin_cmd<I, S>(bin: &str, args: I) -> Command
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let mut cmd = Command::new(bin);
    // 清空环境：不受调用方 `DOCKER_*` / `PATH` 影响，避免被注入额外行为
    cmd.args(args).kill_on_drop(true).env_clear().env(
        "PATH",
        "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    );
    // Podman CLI 也认 CONTAINER_HOST；普通用户操作指向自己的 rootless socket。
    if runtime() == Runtime::Podman
        && let Some(owner) = current_owner()
        && let Some(uid) = uid_of(&owner)
    {
        cmd.env(
            "CONTAINER_HOST",
            format!("unix:///run/user/{uid}/podman/podman.sock"),
        );
        cmd.env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"));
    }
    cmd
}

/// 执行 compose 子命令，返回 `(是否成功, stdout, stderr)`。
async fn run_compose(args: &[&str], dur: Duration) -> Result<(bool, String, String), String> {
    let out = timeout(dur, docker_cmd(args).output())
        .await
        .map_err(|_| "命令执行超时".to_string())?;
    let out = match out {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let bin = runtime().bin();
            return Err(format!(
                "未检测到 {bin} 命令，请先安装 {}",
                runtime().name()
            ));
        }
        Err(e) => return Err(format!("命令执行失败: {e}")),
    };
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    ))
}

fn merge_output(stdout: &str, stderr: &str) -> String {
    let stdout = stdout.trim();
    let stderr = stderr.trim();
    if stdout.is_empty() {
        stderr.to_string()
    } else if stderr.is_empty() {
        stdout.to_string()
    } else {
        format!("{stdout}\n{stderr}")
    }
}

fn compose_response(result: Result<(bool, String, String), String>) -> Response {
    match result {
        Ok((true, stdout, stderr)) => Response::ok(
            "ok",
            Some(json!({ "output": merge_output(&stdout, &stderr) })),
        ),
        Ok((false, stdout, stderr)) => {
            Response::err(-1, merge_output(&stdout, &stderr).trim().to_string())
        }
        Err(e) => Response::err(-1, e),
    }
}

/// Compose 项目列表（`docker compose ls -a` + 受管目录扫描）。
///
/// `compose ls` 只认「创建过的项目」（有过容器 / 网络），刚在面板里建好、
/// 还没 `up` 的项目不会出现 —— 所以这里再扫一遍 stacks 目录补齐，
/// 前端左侧列表才能立刻看到新建的项目。
pub async fn compose_list() -> Response {
    let (ok, stdout, stderr) = match run_compose(
        &["compose", "ls", "--all", "--format", "json"],
        CALL_TIMEOUT,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => return Response::err(-1, e),
    };
    if !ok {
        return Response::err(-1, merge_output(&stdout, &stderr).trim().to_string());
    }

    let mut items = match serde_json::from_str::<Vec<Value>>(stdout.trim()) {
        Ok(v) => v,
        Err(e) => return Response::err(-1, format!("解析 compose 列表失败: {e}")),
    };

    // 扫各区域目录补齐 `compose ls` 认不出来的项目（刚建好、还没 up 的那些）
    let mut scanned: Vec<(String, PathBuf)> = Vec::new();
    scan_project_dirs(&stacks_root(), &mut scanned, 1);
    scan_project_dirs(
        Path::new(COMPOSE_GLOBAL_ROOT),
        &mut scanned,
        COMPOSE_SUB_MAX_DEPTH,
    );
    scan_user_projects(&mut scanned);
    // 自定义子路径可能比扫描深度更深（或目录名不合规），
    // 这些项目靠注册表兜底 —— 面板建的都登记过位置
    for (name, entry) in read_registry() {
        let Some(file) = entry.get("path").and_then(Value::as_str) else {
            continue;
        };
        let path = PathBuf::from(file);
        if path.is_file() {
            scanned.push((name, path));
        }
    }
    for (name, file) in scanned {
        if items
            .iter()
            .any(|i| i.get("Name").and_then(Value::as_str) == Some(name.as_str()))
        {
            continue;
        }
        items.push(json!({
            "Name": name,
            // 还没跑过：前端把 `created` 显示成「未启动」
            "Status": "created",
            "ConfigFiles": file.to_string_lossy(),
        }));
    }

    // 标注位置与受管范围：
    // - `Location`：global（/opt/docker）/ user（用户 home）/ panel（stacks）/ external；
    // - `Managed`：配置允许面板改（认得它的位置才算）；
    // - `ManagedDir`：目录归面板管，删除项目时会被一并清理 ——
    //   用户在 home 里自己放的、面板没登记过的项目只 down，不动他的文件。
    let root = stacks_root();
    let global = Path::new(COMPOSE_GLOBAL_ROOT);
    let registry = read_registry();
    for item in items.iter_mut() {
        let file = item
            .get("ConfigFiles")
            .and_then(Value::as_str)
            .and_then(|files| files.split(',').next())
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(PathBuf::from);
        // 整个列表只读一次注册表：项目可能上百个，逐个读盘没必要
        let registered = item
            .get("Name")
            .and_then(Value::as_str)
            .and_then(|name| registry.get(name))
            .and_then(|v| v.get("path"))
            .and_then(Value::as_str);
        let location = match file.as_deref() {
            Some(f) if f.starts_with(&root) => "panel",
            Some(f) if f.starts_with(global) => "global",
            Some(f) if registered.is_some_and(|r| Path::new(r) == f) || in_user_home(f) => "user",
            _ => "external",
        };
        let managed = location != "external";
        // 用户区域里"面板建的项目"删除时一并清理；用户自己放的只 down（见 removable_dir）
        let managed_dir = location == "panel" || location == "global" || registered.is_some();
        if let Some(obj) = item.as_object_mut() {
            obj.insert("Location".to_string(), json!(location));
            obj.insert("Managed".to_string(), json!(managed));
            obj.insert("ManagedDir".to_string(), json!(managed_dir));
        }
    }

    list_response(Ok(items))
}

/// 扫描区域根目录下的项目目录（`<根>/<项目>/compose.yaml`），最深看 `depth` 层。
///
/// 项目目录默认在根下一层，但也可以是自定义子路径（`<home>/docker/<项目>`），
/// 所以要往下多看几层；命中的目录不再往里钻（项目里不该还嵌着另一个项目）。
///
/// 用户区域没有独立的根目录（每个 home 都是根），因此 `compose_list` 单独扫 `home` 集合；
/// 这里只处理 global / panel 这种「一个根下挂多个项目」的布局。
fn scan_project_dirs(root: &Path, out: &mut Vec<(String, PathBuf)>, depth: usize) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(name) = dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
            continue;
        };
        let file = dir.join("compose.yaml");
        if valid_project_name(&name) && file.is_file() {
            out.push((name, file));
            continue;
        }
        if depth > 1 {
            scan_project_dirs(&dir, out, depth - 1);
        }
    }
}

/// 扫描各用户 home 里的 compose 项目（`/home/<用户>/<项目>/compose.yaml`、
/// `/root/<项目>/…`，自定义子路径下同样找得到）。
fn scan_user_projects(out: &mut Vec<(String, PathBuf)>) {
    let mut homes: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/home") {
        for entry in entries.flatten() {
            let home = entry.path();
            if home.is_dir() {
                homes.push(home);
            }
        }
    }
    homes.push(PathBuf::from("/root"));
    for home in homes {
        scan_project_dirs(&home, out, COMPOSE_SUB_MAX_DEPTH);
    }
}

/// 自定义子路径允许的最大层数：`docker/podhello` 这样两级为止。
///
/// 项目目录本就该浅，再深既扫不到也说明放错了地方。
const COMPOSE_SUB_MAX_DEPTH: usize = 2;

/// 系统公共区域根目录（`/opt/docker/<项目>`）。
///
/// compose 项目的**默认**落脚点：放在这里的项目属于系统而非某个用户，
/// 所有管理员都能看到、能改、能删。
const COMPOSE_GLOBAL_ROOT: &str = "/opt/docker";

/// 面板私有目录（`{ZAP_PATH}/data/stacks`）。
///
/// 早期版本把新建项目一律放这里（于是 `./src` 这类相对路径全指到面板数据目录去，
/// 项目自己的源码反而挂不进来）；现在只作为兼容区域保留 ——
/// 已经在里面的项目仍在原地编辑 / 删除，新建时不再默认落这里。
fn stacks_root() -> PathBuf {
    super::zap_path().join("data/stacks")
}

/// Compose 项目名：docker 允许字母数字开头，可含 `_ . -`；另外排除 `.` / `..`。
///
/// 项目名会拼进宿主机路径，因此这里必须自己挡住路径穿越，不能只靠 docker 校验。
fn valid_project_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name != "."
        && name != ".."
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// Linux 账号名：字母 / 下划线开头，含字母数字 `_` `-`（与面板建号规则一致）。
fn valid_linux_user(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

/// Compose 项目的存放区域。
///
/// 一个项目一个目录，里面固定叫 `compose.yaml`（同目录的 `.env` / 其它 yaml
/// 由 compose 自行加载）—— 这一点三个区域一致，区别只在**目录在谁的地盘上**。
#[derive(Debug, Clone)]
enum ComposeLocation {
    /// 系统公共区域：`/opt/docker/<子路径>`，默认 `/opt/docker/<project>`
    Global { sub: Option<String> },
    /// 用户自己的区域：`<home>/<子路径>`，默认 `<home>/<project>`
    /// （子路径可以自己定，例如 `docker/podhello` → `/home/admin/docker/podhello`）
    User {
        home: String,
        owner: Option<String>,
        sub: Option<String>,
    },
    /// 面板私有目录：`{ZAP_PATH}/data/stacks/<project>`。
    ///
    /// **只用于兼容早期落在那里的项目**（照旧能编辑、能删除），
    /// 新建时不再接受这个位置：面板数据目录不是放项目文件的地方
    /// （`./src` 这类相对路径会指到面板目录里，而不是项目自己的位置）。
    Panel,
}

impl ComposeLocation {
    /// 项目目录（绝对路径）
    ///
    /// `sub` 是相对区域根的子路径（可选，默认就是项目名）：
    /// 想让项目文件待在别的位置（`/home/admin/docker/podhello`）就填它。
    fn dir(&self, project: &str) -> PathBuf {
        let sub = match self {
            ComposeLocation::Global { sub } | ComposeLocation::User { sub, .. } => sub.as_deref(),
            ComposeLocation::Panel => None,
        };
        match self {
            ComposeLocation::Global { .. } => {
                Path::new(COMPOSE_GLOBAL_ROOT).join(sub.unwrap_or(project))
            }
            ComposeLocation::User { home, .. } => Path::new(home).join(sub.unwrap_or(project)),
            ComposeLocation::Panel => stacks_root().join(project),
        }
    }

    fn file(&self, project: &str) -> PathBuf {
        self.dir(project).join("compose.yaml")
    }
}

/// 区域根之下的子路径：自定义项目目录时由前端传（如 `docker/podhello`）。
///
/// 只接受相对路径，段数有限、且不含 `.` / `..` —— 保证拼出来还在区域根内部，
/// 不会溜到 `/etc`、`/root` 这类地方去。
fn valid_sub_path(sub: &str) -> bool {
    let sub = sub.trim();
    // 绝对路径不收：默默变成 `<区域>/etc/…` 只会让人以为自己真的写了 /etc
    if sub.is_empty() || sub.len() > 200 || sub.starts_with('/') {
        return false;
    }
    let sub = sub.trim_end_matches('/');
    let parts: Vec<&str> = sub.split('/').collect();
    if parts.len() > COMPOSE_SUB_MAX_DEPTH {
        return false;
    }
    parts.iter().all(|p| {
        !p.is_empty()
            && *p != "."
            && *p != ".."
            && !p.starts_with('.')
            && p.chars().all(|c| !c.is_control() && c != '/' && c != '\\')
    })
}

/// 解析前端选定的存放位置。
///
/// 只有两个可选区域：系统公共区域（`global`）与自己的目录（`user`）；
/// 面板数据目录（`panel`）只保留给早期落在那里的项目，不能再选。
///
/// 路径不让前端传：目录由「区域 + 子路径（默认项目名）」拼出来，
/// 子路径走 `valid_sub_path`、`home` 必须是干净的绝对路径 ——
/// 否则这里就成了「往任意路径写文件」的口子。
fn parse_location(
    location: Option<&str>,
    home: Option<&str>,
    owner: Option<&str>,
    sub: Option<&str>,
) -> Result<ComposeLocation, String> {
    // 空 / 纯空白 → 用项目名（默认布局）；否则校验后收下
    let sub = match sub.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if valid_sub_path(s) => Some(s.trim_end_matches('/').to_string()),
        Some(s) => {
            return Err(format!(
                "非法的子目录: {s}（相对路径，最多 {COMPOSE_SUB_MAX_DEPTH} 层，不含 . / ..）"
            ));
        }
        None => None,
    };
    match location.unwrap_or("global") {
        "" | "global" => Ok(ComposeLocation::Global { sub }),
        "user" => {
            let Some(home) = home.map(str::trim).filter(|h| !h.is_empty()) else {
                return Err("缺少用户家目录，无法放到用户区域".to_string());
            };
            let path = Path::new(home);
            if !path.is_absolute()
                || path
                    .components()
                    .any(|c| !matches!(c, Component::RootDir | Component::Normal(_)))
            {
                return Err(format!("非法的家目录路径: {home}"));
            }
            let owner = owner
                .map(str::trim)
                .filter(|o| !o.is_empty())
                .map(str::to_string);
            if let Some(name) = owner.as_deref()
                && !valid_linux_user(name)
            {
                return Err(format!("非法的系统账号: {name}"));
            }
            Ok(ComposeLocation::User {
                home: home.trim_end_matches('/').to_string(),
                owner,
                sub,
            })
        }
        other => Err(format!("不支持的存放位置: {other}")),
    }
}

/// 解析 /etc/passwd 取 `(uid, gid)`。
fn user_ids(name: &str) -> Option<(u32, u32)> {
    let content = std::fs::read_to_string("/etc/passwd").ok()?;
    for line in content.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() >= 4 && parts[0] == name {
            return Some((parts[2].parse().ok()?, parts[3].parse().ok()?));
        }
    }
    None
}

/// 把面板新建的目录 / 文件交给用户自己。
///
/// 不 chown 的话文件是 root 属主：用户 SSH 进去改不动 compose.yaml，
/// 往项目目录里放 `src/` 也会被权限挡住 —— 而面板把项目放在用户区域，
/// 本来就是让"项目文件和人待在一起"的。
fn chown_to_user(path: &Path, owner: &str) -> Result<(), String> {
    let Some((uid, gid)) = user_ids(owner) else {
        return Err(format!("系统账号不存在: {owner}"));
    };
    std::os::unix::fs::chown(path, Some(uid), Some(gid))
        .map_err(|e| format!("设置属主失败 {}: {e}", path.display()))
}

/// 把 `root → dir` 之间新建的每一级目录都交给用户（自上而下）。
///
/// 项目落在自定义子路径（`docker/podhello`）时，中间的 `docker` 也是面板刚建的，
/// 只 chown 最里层的话用户在自己 home 里反而进不去。
fn chown_new_dirs(root: &Path, dir: &Path, owner: &str) -> Result<(), String> {
    let Ok(rel) = dir.strip_prefix(root) else {
        return Ok(());
    };
    let mut cur = root.to_path_buf();
    for part in rel.components() {
        cur = cur.join(part);
        chown_to_user(&cur, owner)?;
    }
    Ok(())
}

// 项目位置注册表

/// 面板创建过的项目 → 落盘位置（`{ "项目": { "path": …, "location": … } }`）。
///
/// `compose ls` 只认「创建过的项目」，而用户区域的项目（`<home>/<项目>`）
/// 又不在任何约定目录里 —— 两者叠起来，「刚在面板里建好、还没 up」的项目
/// 就会定位不到自己的配置文件。这里把位置记下来作为第一手依据。
///
/// 它只是线索不是真相：文件不在时会被忽略（用户手工删掉目录也不会卡住面板）。
fn registry_path() -> PathBuf {
    super::zap_path().join("data/compose-projects.json")
}

fn read_registry() -> serde_json::Map<String, Value> {
    std::fs::read_to_string(registry_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn registry_project_path(project: &str) -> Option<String> {
    read_registry()
        .get(project)
        .and_then(|v| v.get("path"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// 登记项目位置（写盘失败只忽略：它不影响本次保存，下次靠约定目录也能扫到）
fn registry_set(project: &str, file: &Path, location: &str) {
    let mut reg = read_registry();
    reg.insert(
        project.to_string(),
        json!({ "path": file.to_string_lossy(), "location": location }),
    );
    registry_write(reg);
}

fn registry_remove(project: &str) {
    let mut reg = read_registry();
    if reg.remove(project).is_some() {
        registry_write(reg);
    }
}

fn registry_write(reg: serde_json::Map<String, Value>) {
    let path = registry_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // 先写临时文件再 rename：面板重启 / 并发保存时不会读到写了一半的 JSON
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, Value::Object(reg).to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

// 位置判定

/// 配置文件是否落在某个用户 home 之下（`/home/<用户>/…`、`/root/…`，任意深度）。
///
/// 项目目录可以由用户自定义子路径（`<home>/docker/<项目>`），
/// 所以只要是 home 里的就算用户区域 —— 深度不再作数。
fn in_user_home(file: &Path) -> bool {
    let comps: Vec<Component<'_>> = file.components().collect();
    // 至少 `/home/<用户>/<文件>` 这么深才算 home 里的东西
    if comps.len() < 4 {
        return false;
    }
    match (comps.first(), comps.get(1)) {
        (Some(Component::RootDir), Some(Component::Normal(top))) => {
            // 管理员的家目录可能是 /root（不在 /home 下面）
            let top = top.to_string_lossy();
            top == "home" || top == "root"
        }
        _ => false,
    }
}

/// 面板认得这个配置文件吗（认得才允许改、允许作为受管项目处理）。
///
/// 认得 = 面板登记过，或位于 `/opt/docker`、stacks、某个用户 home 之下。
/// 其余（`/srv`、`/data` 这类地方散放的 compose 文件）算外部项目，只读配置。
fn is_managed_file(project: &str, file: &Path) -> bool {
    registry_project_path(project).is_some_and(|p| Path::new(&p) == file)
        || file.starts_with(stacks_root())
        || file.starts_with(COMPOSE_GLOBAL_ROOT)
        || in_user_home(file)
}

/// 约定位置上的候选配置文件（按优先级）。
///
/// 服务「面板刚建好、还没 `up`」的项目：这类项目 `compose ls` 里查不到，
/// 只能按约定路径找。用户区域靠扫各 home 的一层子目录（`/home/<用户>/<项目>`）。
fn candidate_files(project: &str) -> Vec<PathBuf> {
    let mut out = vec![
        ComposeLocation::Global { sub: None }.file(project),
        ComposeLocation::Panel.file(project),
        Path::new("/root").join(project).join("compose.yaml"),
    ];
    if let Ok(entries) = std::fs::read_dir("/home") {
        for entry in entries.flatten() {
            let home = entry.path();
            if home.is_dir() {
                out.push(home.join(project).join("compose.yaml"));
            }
        }
    }
    out
}

/// 面板已认得的项目文件（保存时就地覆盖用；`project` 名非法时 `None`）。
fn existing_managed_file(project: &str) -> Option<PathBuf> {
    if !valid_project_name(project) {
        return None;
    }
    if let Some(f) = registry_project_path(project) {
        let p = PathBuf::from(f);
        if p.is_file() {
            return Some(p);
        }
    }
    candidate_files(project)
        .into_iter()
        .find(|f| f.is_file() && is_managed_file(project, f))
}

/// 查项目对应的 compose 配置文件路径。
///
/// 定位顺序：面板登记的位置 → `compose ls` 反查 → 约定目录扫描。
/// **不接受前端传入任意路径**：否则就成了「指定任意文件启动容器」的提权口子。
async fn compose_config_file(project: &str) -> Result<String, String> {
    if !valid_project_name(project) {
        return Err(format!("非法的项目名: {project}"));
    }

    // 1) 面板登记过的位置最准（用户区域尤其需要：它不在任何约定目录里）
    if let Some(f) = registry_project_path(project)
        && Path::new(&f).is_file()
    {
        return Ok(f);
    }

    // 2) 跑过的项目：`compose ls` 里带着配置文件路径
    let (ok, stdout, stderr) = run_compose(
        &["compose", "ls", "--all", "--format", "json"],
        CALL_TIMEOUT,
    )
    .await?;
    if !ok {
        return Err(merge_output(&stdout, &stderr).trim().to_string());
    }
    let items: Vec<Value> =
        serde_json::from_str(stdout.trim()).map_err(|e| format!("解析 compose 列表失败: {e}"))?;

    for item in items {
        if item.get("Name").and_then(|v| v.as_str()) != Some(project) {
            continue;
        }
        // ConfigFiles 可能含多个文件（`-f a -f b`），取第一个即可，
        // compose 会自行加载同一目录剩余文件。
        if let Some(files) = item.get("ConfigFiles").and_then(|v| v.as_str())
            && let Some(first) = files
                .split(',')
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            return Ok(first.to_string());
        }
        return Err(format!("项目 {project} 未登记配置文件"));
    }

    // 3) 还没 up 过的项目：按约定目录兜底
    if let Some(f) = candidate_files(project).into_iter().find(|f| f.is_file()) {
        return Ok(f.to_string_lossy().to_string());
    }
    Err(format!("未找到 Compose 项目 {project}"))
}

/// Compose 动作：up / down / start / stop / restart / pull / build / update / rebuild。
pub async fn compose_action(project: &str, action: &str) -> Response {
    // update 是组合动作：先拉最新镜像，成功后再强制重建容器 ——
    // 拉取失败就别用旧镜像重建一遍，那样只是白重启一次。
    if action == "update" {
        let pulled = run_compose_action(project, &["pull"], COMPOSE_TIMEOUT).await;
        if pulled.code != 0 {
            return pulled;
        }
        return run_compose_action(project, &["up", "-d", "--force-recreate"], COMPOSE_TIMEOUT)
            .await;
    }

    // rebuild 同理：先**无缓存**重打镜像，成功后再强制重建容器。
    // 构建失败就停手 —— 否则服务被停掉了，起的还是旧镜像，中间那段就是白宕机。
    if action == "rebuild" {
        let built = run_compose_action(project, &["build", "--no-cache"], COMPOSE_TIMEOUT).await;
        if built.code != 0 {
            return built;
        }
        return run_compose_action(project, &["up", "-d", "--force-recreate"], COMPOSE_TIMEOUT)
            .await;
    }

    let (tail, dur): (&[&str], Duration) = match action {
        "up" => (&["up", "-d"], COMPOSE_TIMEOUT),
        "down" => (&["down"], ACTION_TIMEOUT),
        "start" => (&["start"], ACTION_TIMEOUT),
        "stop" => (&["stop"], ACTION_TIMEOUT),
        "restart" => (&["restart"], ACTION_TIMEOUT),
        "pull" => (&["pull"], COMPOSE_TIMEOUT),
        // 构建只造镜像、不动正在跑的容器，服务不受影响
        "build" => (&["build"], COMPOSE_TIMEOUT),
        _ => return Response::err(-1, format!("不支持的 Compose 操作: {action}")),
    };

    run_compose_action(project, tail, dur).await
}

/// 定位项目文件并执行一条 compose 子命令。
///
/// 工作目录取配置文件所在目录：`build` / `env_file` / 相对 bind mount 才能命中。
async fn run_compose_action(project: &str, tail: &[&str], dur: Duration) -> Response {
    let (file, dir) = match compose_target(project).await {
        Ok(v) => v,
        Err(e) => return Response::err(-1, e),
    };

    let mut args = vec![
        "compose",
        "-f",
        file.as_str(),
        "--project-directory",
        dir.as_str(),
    ];
    args.extend_from_slice(tail);
    compose_response(run_compose(&args, dur).await)
}

/// 项目配置文件路径 + 工作目录（配置文件所在目录）。
async fn compose_target(project: &str) -> Result<(String, String), String> {
    let file = compose_config_file(project).await?;
    let dir = match Path::new(&file).parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_string_lossy().to_string(),
        _ => "/".to_string(),
    };
    Ok((file, dir))
}

/// 读取项目配置文件内容（面板的 yaml 预览 / 编辑）。
pub async fn compose_file(project: &str) -> Response {
    let (file, _) = match compose_target(project).await {
        Ok(v) => v,
        Err(e) => return Response::err(-1, e),
    };
    match std::fs::read_to_string(&file) {
        Ok(content) => {
            // 受管 = 面板认得这个位置；外部项目的配置只给看，不归我们改
            let managed = is_managed_file(project, Path::new(&file));
            let location = location_of(project, Path::new(&file));
            Response::ok(
                "ok",
                Some(json!({
                    "path": file,
                    "content": content,
                    "managed": managed,
                    "location": location,
                })),
            )
        }
        Err(e) => Response::err(-1, format!("读取配置文件失败 {file}: {e}")),
    }
}

/// 配置文件落在哪个区域（列表 / 详情里的位置标签用它）。
fn location_of(project: &str, file: &Path) -> &'static str {
    if file.starts_with(stacks_root()) {
        "panel"
    } else if file.starts_with(COMPOSE_GLOBAL_ROOT) {
        "global"
    } else if registry_project_path(project).is_some_and(|p| Path::new(&p) == file)
        || in_user_home(file)
    {
        "user"
    } else {
        "external"
    }
}

/// 单份 compose 文件的大小上限：配置文件不该这么大，这里挡的是误传与刷盘。
const COMPOSE_FILE_LIMIT: usize = 512 * 1024;

/// 新建 / 覆盖 Compose 项目的 compose.yaml。
///
/// - 项目已存在（面板认得它的位置）：**就地覆盖**，不按 `location` 搬家 ——
///   否则编辑一个 `/opt/docker` 里的项目会顺手把它搬到别处，相对路径全废；
/// - 新建：按 `location` 落在 global（`/opt/docker`，默认）/ user（`<home>`），
///   目录名默认就是项目名，`sub` 可指定区域根之下的子路径（`docker/podhello`）。
pub fn compose_save(
    project: &str,
    content: &str,
    location: Option<&str>,
    home: Option<&str>,
    owner: Option<&str>,
    sub: Option<&str>,
) -> Response {
    if !valid_project_name(project) {
        return Response::err(
            -1,
            format!("非法的项目名: {project}（字母数字开头，可含 _ . -，最长 63 字符）"),
        );
    }
    if content.trim().is_empty() {
        return Response::err(-1, "Compose 内容不能为空".to_string());
    }
    if content.len() > COMPOSE_FILE_LIMIT {
        return Response::err(
            -1,
            format!("Compose 内容过大（上限 {} KiB）", COMPOSE_FILE_LIMIT / 1024),
        );
    }

    // 已有项目就地覆盖：位置以磁盘上的实际位置为准（`loc` 只在新建时有值）
    let existing = existing_managed_file(project);
    let (file, loc) = match existing {
        Some(file) => (file, None),
        None => match parse_location(location, home, owner, sub) {
            Ok(l) => (l.file(project), Some(l)),
            Err(e) => return Response::err(-1, e),
        },
    };
    let Some(dir) = file.parent() else {
        return Response::err(-1, "无法定位项目目录".to_string());
    };
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Response::err(-1, format!("创建项目目录失败 {}: {e}", dir.display()));
    }
    if let Err(e) = std::fs::write(&file, content) {
        return Response::err(-1, format!("写入配置文件失败 {}: {e}", file.display()));
    }

    // 用户区域：把目录与文件交给本人（root 属主的文件用户改不动、也放不进 src/）
    if let Some(ComposeLocation::User {
        owner: Some(owner),
        home,
        ..
    }) = &loc
    {
        // 子路径下中间目录也是刚建的（`docker/podhello` 里的 `docker`），
        // 一并交给用户，否则他连自己的项目目录都进不去
        if let Err(e) = chown_new_dirs(Path::new(home), dir, owner) {
            return Response::err(-1, e);
        }
        if let Err(e) = chown_to_user(&file, owner) {
            return Response::err(-1, e);
        }
    }

    registry_set(project, &file, location_of(project, &file));
    Response::ok(
        "ok",
        Some(json!({
            "project": project,
            "path": file.to_string_lossy(),
            "location": location_of(project, &file),
        })),
    )
}

/// 删除项目：`down` 之后清理面板拥有的项目目录。
///
/// 外部项目（用户在 home 里自己放的、面板没登记过的）只 down，不动他的文件 ——
/// 那些文件是用户自己的，面板不该替他做主。
pub async fn compose_remove(project: &str) -> Response {
    // 先定位再 down：`down` 之后项目会从 `compose ls` 里消失，那时就找不到目录了
    let dir = removable_dir(project).await;
    let resp = run_compose_action(project, &["down"], COMPOSE_TIMEOUT).await;
    // 只有 down 成功才清目录：down 失败往往意味着还有容器在跑（或 compose 插件不可用），
    // 这时候把配置文件删掉，用户想收拾现场反而没抓手了。
    if resp.code == 0 {
        if let Some(dir) = dir {
            let _ = std::fs::remove_dir_all(dir);
        }
        registry_remove(project);
    }
    resp
}

/// 删除项目时该清理哪个目录：
/// - 面板登记过的（含用户区域里面板建的项目）→ 清理；
/// - `/opt/docker`、stacks 下的 → 清理（这两处是面板领地）；
/// - 用户在 home 里自己放的、面板没登记过 → `None`（只 down 不删文件）。
async fn removable_dir(project: &str) -> Option<PathBuf> {
    let file = compose_config_file(project).await.ok()?;
    let file = PathBuf::from(file);
    let dir = file.parent()?.to_path_buf();
    // 登记路径要与实际路径一致才算「面板建的项目」：用户把目录搬走后，
    // 面板不该按旧线索去删他新位置上的目录
    let registered = registry_project_path(project);
    let managed = registered.as_deref().is_some_and(|r| Path::new(r) == file)
        || dir.starts_with(stacks_root())
        || dir.starts_with(COMPOSE_GLOBAL_ROOT);
    managed.then_some(dir)
}

/// 项目日志尾部（`docker compose logs --tail N`），一次性拉取。
pub async fn compose_logs(project: &str, tail: u32) -> Response {
    let tail = tail.clamp(1, 5000).to_string();
    let (file, dir) = match compose_target(project).await {
        Ok(v) => v,
        Err(e) => return Response::err(-1, e),
    };

    let args = [
        "compose",
        "-f",
        file.as_str(),
        "--project-directory",
        dir.as_str(),
        "logs",
        "--tail",
        tail.as_str(),
        // 面板里按等宽正文展示，彩色转义只会变成乱码
        "--no-color",
    ];
    compose_response(run_compose(&args, CALL_TIMEOUT).await)
}

/// 为普通用户准备独立的 Podman rootless 命名空间。
/// 目录按用户 home / uid 隔离；system service 优先交给 user systemd，失败则后台兜底。
pub async fn container_user_namespace_ensure(user: &str) -> Response {
    let user = user.trim();
    if user.is_empty()
        || user.len() > 32
        || !user
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
    {
        return Response::err(-1, "非法的用户名".to_string());
    }
    let user = user.to_string();
    let result = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let run = |cmd: &str| -> Result<String, String> {
            match super::root_cmd("bash").arg("-lc").arg(cmd).output() {
                Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
                Ok(o) => Err(format!(
                    "{cmd} 失败: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                )),
                Err(e) => Err(format!("执行 {cmd} 失败: {e}")),
            }
        };
        let uid = run(&format!("id -u '{user}'"))?;
        let home = run(&format!("getent passwd '{user}' | cut -d: -f6"))?;
        if uid.is_empty() || home.is_empty() || !home.starts_with('/') {
            return Err(format!("无法解析用户 {user} 的 uid / home"));
        }
        let runtime = format!("/run/user/{uid}");
        let containers_dir = format!("{home}/.config/containers");
        let storage_dir = format!("{home}/.local/share/containers/storage");
        let sock = format!("{runtime}/podman/podman.sock");

        std::fs::create_dir_all(&containers_dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&storage_dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(format!("{runtime}/podman")).map_err(|e| e.to_string())?;
        std::fs::write(
            format!("{containers_dir}/containers.conf"),
            "[containers]\ncgroup_manager = \"systemd\"\nnetns = \"private\"\n",
        )
        .map_err(|e| e.to_string())?;
        std::fs::write(
            format!("{containers_dir}/storage.conf"),
            format!(
                "[storage]\ndriver = \"overlay\"\ngraphroot = \"{storage_dir}\"\nrunroot = \"{runtime}/containers\"\n"
            ),
        )
        .map_err(|e| e.to_string())?;
        let _ = run(&format!(
            "chown -R '{user}:{user}' '{home}/.config/containers' '{home}/.local/share/containers' '{runtime}'"
        ));

        let _ = run(&format!("loginctl enable-linger '{user}'"));
        let user_systemctl = format!(
            "runuser -u '{user}' -- env XDG_RUNTIME_DIR='{runtime}' \
             DBUS_SESSION_BUS_ADDRESS='unix:path={runtime}/bus' \
             systemctl --user enable --now podman.socket"
        );
        if run(&user_systemctl).is_err() {
            // 无 user systemd（容器 / 精简系统）时直接后台起兼容服务。
            let fallback = format!(
                "setsid runuser -u '{user}' -- env XDG_RUNTIME_DIR='{runtime}' \
                 podman system service --time=0 'unix://{sock}' \
                 >/tmp/zap-podman-{user}.log 2>&1 < /dev/null &"
            );
            let _ = run(&fallback);
        }
        Ok(json!({
            "user": user,
            "uid": uid,
            "home": home,
            "socket": sock,
            "rootless": true,
        }))
    })
    .await;
    match result {
        Ok(Ok(data)) => Response::ok("用户级 Podman 命名空间已就绪".to_string(), Some(data)),
        Ok(Err(e)) => Response::err(-1, e),
        Err(e) => Response::err(-1, format!("准备命名空间失败: {e}")),
    }
}

/// Docker → Podman 迁移（镜像 / 数据卷）。执行时显式使用两端 CLI，不受当前运行时影响。
pub async fn container_migrate(kind: &str, names: &[String], run_id: &str) -> Response {
    let kind = kind.trim().to_ascii_lowercase();
    if kind != "images" && kind != "volumes" {
        return Response::err(-1, "迁移类型只支持 images / volumes".to_string());
    }
    if names.is_empty() || names.len() > 50 {
        return Response::err(-1, "请提供 1–50 个待迁移对象".to_string());
    }
    let safe_id: String = run_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(48)
        .collect();
    if safe_id.is_empty() {
        return Response::err(-1, "非法的迁移任务号".to_string());
    }
    let valid = names.iter().all(|n| {
        if kind == "volumes" {
            !n.is_empty()
                && n.len() <= 128
                && n.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        } else {
            !n.is_empty()
                && n.len() <= 200
                && n.chars().all(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':' | '@')
                })
        }
    });
    if !valid {
        return Response::err(-1, format!("存在非法的{}名称", kind));
    }

    let kind_owned = kind.clone();
    let names_owned = names.to_vec();
    let result = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let tmp = std::path::PathBuf::from(format!("/tmp/zap-migrate-{safe_id}"));
        std::fs::create_dir_all(&tmp).map_err(|e| format!("创建迁移临时目录失败: {e}"))?;
        let run = |cmd: &str| -> Result<(), String> {
            match super::root_cmd("bash").arg("-lc").arg(cmd).output() {
                Ok(o) if o.status.success() => Ok(()),
                Ok(o) => Err(format!(
                    "{} 失败: {}",
                    cmd,
                    String::from_utf8_lossy(&o.stderr).trim()
                )),
                Err(e) => Err(format!("执行 {cmd} 失败: {e}")),
            }
        };

        let mut migrated = Vec::new();
        for (i, name) in names_owned.iter().enumerate() {
            let tar = tmp.join(format!("{kind_owned}-{i}.tar"));
            let tar_s = tar.to_string_lossy();
            if kind_owned == "images" {
                run(&format!("docker image save '{name}' -o '{tar_s}'"))?;
                run(&format!("podman image load -i '{tar_s}'"))?;
            } else {
                // 卷通过 busybox 临时容器中转：docker 导出 → podman 导入。
                run(&format!(
                    "docker run --rm -v '{name}:/data' -v '{}:/backup' docker.io/library/busybox:latest tar cf '/backup/{}.tar' -C /data .",
                    tmp.display(),
                    i
                ))?;
                run(&format!("podman volume create '{name}' >/dev/null 2>&1 || true"))?;
                run(&format!(
                    "podman run --rm -v '{name}:/data' -v '{}:/backup' docker.io/library/busybox:latest tar xf '/backup/{}.tar' -C /data",
                    tmp.display(),
                    i
                ))?;
            }
            migrated.push(name.clone());
        }
        let _ = std::fs::remove_dir_all(&tmp);
        Ok(json!({
            "kind": kind_owned,
            "count": migrated.len(),
            "migrated": migrated,
        }))
    })
    .await;

    match result {
        Ok(Ok(data)) => Response::ok("迁移完成".to_string(), Some(data)),
        Ok(Err(e)) => Response::err(-1, e),
        Err(e) => Response::err(-1, format!("迁移任务异常: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ComposeLocation, compose_project, in_user_home, installed_from, normalize_socket,
        parse_location, parse_port_spec, prepare_bind_dir, valid_build_arg_key,
        valid_container_name, valid_platform, valid_project_name, validate_volume_name,
    };
    use std::collections::HashMap;
    use std::path::Path;

    #[test]
    fn compose_project_accepts_docker_and_podman_labels() {
        let mut labels = HashMap::new();
        labels.insert(
            "io.podman.compose.project".to_string(),
            "podhome".to_string(),
        );
        assert_eq!(compose_project(&Some(labels)), "podhome");

        let mut labels = HashMap::new();
        labels.insert(
            "com.docker.compose.project".to_string(),
            "dockhome".to_string(),
        );
        labels.insert(
            "io.podman.compose.project".to_string(),
            "podhome".to_string(),
        );
        assert_eq!(compose_project(&Some(labels)), "dockhome");
        assert_eq!(compose_project(&None), "");
    }

    #[test]
    fn socket_normalizes_docker_host_form() {
        assert_eq!(
            normalize_socket(" unix:///run/podman/podman.sock "),
            "/run/podman/podman.sock"
        );
        assert_eq!(
            normalize_socket("/run/user/1000/podman/podman.sock"),
            "/run/user/1000/podman/podman.sock"
        );
    }

    /// 存放位置只认白名单值，目录由「区域 + 子路径（+ 家目录）」拼出来：
    /// 家目录必须是干净的绝对路径，子路径不能逃出区域根 ——
    /// 否则就成了「往任意路径写文件」的口子。
    #[test]
    fn location_parses_only_clean_paths() {
        assert!(matches!(
            parse_location(None, None, None, None),
            Ok(ComposeLocation::Global { sub: None })
        ));
        assert!(matches!(
            parse_location(Some("user"), Some("/home/admin"), Some("admin"), None),
            Ok(ComposeLocation::User { .. })
        ));

        // 面板数据目录不再作为存放位置：那里不是放项目文件的地方
        assert!(parse_location(Some("panel"), None, None, None).is_err());
        assert!(parse_location(Some("user"), None, None, None).is_err());
        assert!(parse_location(Some("user"), Some("relative/home"), None, None).is_err());
        assert!(parse_location(Some("user"), Some("/home/../etc"), None, None).is_err());
        assert!(parse_location(Some("user"), Some("/home/admin"), Some("../root"), None).is_err());
        assert!(parse_location(Some("elsewhere"), None, None, None).is_err());
    }

    /// 自定义子路径：项目目录不必贴着 home 根（`docker/podhello` 也行），
    /// 但绝对路径、`..`、隐藏目录这些一律不收。
    #[test]
    fn sub_path_stays_inside_the_area() {
        let dir = |sub: Option<&str>| match parse_location(
            Some("user"),
            Some("/home/admin"),
            Some("admin"),
            sub,
        ) {
            Ok(loc) => loc.dir("podhello").to_string_lossy().to_string(),
            Err(e) => e,
        };
        assert_eq!(dir(None), "/home/admin/podhello");
        assert_eq!(dir(Some("")), "/home/admin/podhello");
        assert_eq!(dir(Some("docker/podhello")), "/home/admin/docker/podhello");

        assert!(parse_location(Some("user"), Some("/home/admin"), None, Some("/etc")).is_err());
        assert!(parse_location(Some("user"), Some("/home/admin"), None, Some("../etc")).is_err());
        assert!(
            parse_location(Some("user"), Some("/home/admin"), None, Some("a/../../etc")).is_err()
        );
        assert!(parse_location(Some("user"), Some("/home/admin"), None, Some(".ssh/key")).is_err());
        assert!(parse_location(Some("user"), Some("/home/admin"), None, Some("a/b/c/d")).is_err());
    }

    /// 用户区域判定：`/home/<用户>/…`、`/root/…` 之下都算（自定义子路径可以更深）
    #[test]
    fn user_home_layout_is_recognised() {
        assert!(in_user_home(Path::new("/home/admin/podhello/compose.yaml")));
        assert!(in_user_home(Path::new("/root/podhello/compose.yaml")));
        assert!(in_user_home(Path::new(
            "/home/admin/docker/podhello/compose.yaml"
        )));

        assert!(!in_user_home(Path::new(
            "/opt/docker/podhello/compose.yaml"
        )));
        assert!(!in_user_home(Path::new("/srv/podhello/compose.yaml")));
        assert!(!in_user_home(Path::new("/home/admin")));
    }

    /// 项目名会拼进宿主机路径（`stacks/<name>/compose.yaml`）：
    /// 路径穿越必须在入口挡住，而不是指望 docker 自己报错。
    #[test]
    fn project_name_guards_traversal() {
        assert!(valid_project_name("nginx"));
        assert!(valid_project_name("my-app_1.2"));
        assert!(valid_project_name("9front"));

        assert!(!valid_project_name(""));
        assert!(!valid_project_name("."));
        assert!(!valid_project_name(".."));
        assert!(!valid_project_name("../etc"));
        assert!(!valid_project_name("a/b"));
        assert!(!valid_project_name("-lead"));
        assert!(!valid_project_name("has space"));
        assert!(!valid_project_name(&"a".repeat(64)));
    }

    /// 装了但 daemon 没启动（socket 不存在）仍必须算「已安装」：
    /// 否则面板侧栏的容器入口会消失，用户会以为 Docker 没了而重装一遍。
    #[test]
    fn installed_even_without_socket() {
        // CLI 在 / 单元已注册 / 包还登记着，任一命中即可，socket 缺席无所谓
        assert!(installed_from(true, false, false, false));
        assert!(installed_from(false, false, true, false));
        assert!(installed_from(false, false, false, true));
    }

    /// daemon 正在跑（socket 在）当然算装过——正常路径不能倒退。
    #[test]
    fn socket_alone_means_installed() {
        assert!(installed_from(false, true, false, false));
    }

    /// 四档全不命中才是「没装」。
    #[test]
    fn nothing_means_not_installed() {
        assert!(!installed_from(false, false, false, false));
    }

    /// 卷名会被拼进宿主机路径，穿越必须挡住（这些用例都在建目录之前就返回，不碰文件系统）
    #[test]
    fn bind_dir_rejects_unsafe_names() {
        for name in ["../evil", "a/b", "", ".", "..", "a..b", "/abs", "a b"] {
            assert!(
                prepare_bind_dir("/home/u", name, "u").is_err(),
                "应拒绝卷名 {name:?}"
            );
        }
    }

    #[test]
    fn bind_dir_rejects_unsafe_home() {
        for home in ["home/u", "", "/home/../etc", "relative"] {
            assert!(
                prepare_bind_dir(home, "data", "u").is_err(),
                "应拒绝家目录 {home:?}"
            );
        }
    }

    /// 容器名会被 daemon 用作路径与 DNS 名，字符集要收紧
    #[test]
    fn container_name_whitelist() {
        for name in [
            "",
            ".bad",
            "_bad",
            "/bad",
            "bad name",
            "bad/ok",
            &"x".repeat(64),
        ] {
            assert!(!valid_container_name(name), "应拒绝容器名 {name:?}");
        }
        for name in ["nginx", "my_app", "my.app", "a-b-1", &"x".repeat(63)] {
            assert!(valid_container_name(name), "应接受容器名 {name:?}");
        }
    }

    /// 端口映射语法：`[IP:]宿主机端口:容器端口[/协议]`
    #[test]
    fn port_spec_parsing() {
        let (key, binding) = parse_port_spec("8080:80").unwrap();
        assert_eq!(key, "80/tcp");
        assert_eq!(binding.host_port.as_deref(), Some("8080"));
        assert_eq!(binding.host_ip, None);

        // 只写容器端口：交给 daemon 随机分配宿主机端口
        let (key, binding) = parse_port_spec("80").unwrap();
        assert_eq!(key, "80/tcp");
        assert_eq!(binding.host_port, None);

        let (key, binding) = parse_port_spec("127.0.0.1:5353:53/udp").unwrap();
        assert_eq!(key, "53/udp");
        assert_eq!(binding.host_ip.as_deref(), Some("127.0.0.1"));

        // 宿主机端口留空（含 `80` 与 `:80` 两种写法）都表示「随机分配」，不是错误
        assert!(parse_port_spec(":80").is_ok());

        for bad in [
            "",
            "   ",
            "abc:80",
            "8080:abc",
            "1:2:3:4",
            "80/http",
            "1:2/99999",
        ] {
            assert!(parse_port_spec(bad).is_err(), "应拒绝端口映射 {bad:?}");
        }
    }

    /// 卷名会拼进宿主机路径，字符集与 docker CLI 保持一致
    #[test]
    fn volume_name_whitelist() {
        for name in ["", ".", "..", "a/b", "../etc", "-x", "_x", &"x".repeat(256)] {
            assert!(validate_volume_name(name).is_err(), "应拒绝卷名 {name:?}");
        }
        for name in ["data", "my_data", "my.data", "v-1", "A1"] {
            assert!(validate_volume_name(name).is_ok(), "应接受卷名 {name:?}");
        }
    }

    #[test]
    fn platform_and_arg_whitelist() {
        assert!(valid_platform("linux/amd64"));
        assert!(valid_platform("linux/arm64/v8"));
        for bad in ["linux", "linux/amd64;rm -rf /", "", &"x".repeat(65)] {
            assert!(!valid_platform(bad), "应拒绝平台 {bad:?}");
        }

        assert!(valid_build_arg_key("VERSION"));
        assert!(valid_build_arg_key("_v1"));
        for bad in ["", "1abc", "a-b", "a b", "A$B"] {
            assert!(!valid_build_arg_key(bad), "应拒绝参数名 {bad:?}");
        }
    }
}
