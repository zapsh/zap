// SPDX-License-Identifier: AGPL-3.0-only
//! 内置 Git 功能（由 `plugins/git` 插件原生化）。
//!
//! 为什么内置：插件界面跑在 sandbox iframe 里（postMessage 桥 + 注入 UIKit），
//! 复杂交互（变更列表勾选、diff 着色、分支管理）能力受限；原生 verb + 面板页面
//! 没有这层天花板。插件版继续保留，第三方仍可安装，两者并存。
//!
//! 安全模型（与插件 scope:user 同一约定）：
//! - **执行身份**：`linux_user` 为 Some 时降权到该账号（setsid + 资源笼子 +
//!   drop_privileges，见 `run_git`），None = root（管理员无 Linux 账号的场景）。
//!   身份由 zapd 按登录态填充，前端无法指定 —— git 以仓库属主账号运行，
//!   避免 root 操作污染用户仓库的文件属主。
//! - **cwd**：必须是已存在的绝对路径（canonicalize 消解符号链接）。
//! - **参数注入**：所有 git 参数经 `Command::args` 直传（无 shell）；
//!   路径 / ref 参数拒绝前导 `-`（选项注入）与 `..`（越界）；
//!   clone url 走协议白名单（`ext::` / `file://` 等一律拒绝）。
//! - **网络操作**（fetch/pull/push/clone）套 `timeout` 防卡死，
//!   `GIT_TERMINAL_PROMPT=0` 禁止交互式认证挂起。
//! - **输出上限**：diff / log 截断到 [`MAX_OUTPUT`]，防内存打爆与前端卡死。

use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::{Value, json};

use zap_proto::Response;

/// diff / 命令输出上限（字节）。
const MAX_OUTPUT: usize = 2 * 1024 * 1024;
/// 网络操作超时（秒）。
const NET_TIMEOUT: u32 = 120;
/// clone 超时（秒）：仓库可能很大，放宽。
const CLONE_TIMEOUT: u32 = 600;

// ── 参数校验 ──────────────────────────────────────────────

/// 校验仓库目录：绝对路径、存在、是目录；返回 canonicalize 后的路径。
fn check_cwd(cwd: &str) -> Result<PathBuf, String> {
    let p = Path::new(cwd);
    if !p.is_absolute() {
        return Err("仓库路径必须是绝对路径".into());
    }
    let c = p
        .canonicalize()
        .map_err(|_| format!("仓库路径不存在: {cwd}"))?;
    if !c.is_dir() {
        return Err(format!("仓库路径不是目录: {cwd}"));
    }
    Ok(c)
}

/// 路径类参数白名单：拒绝前导 `-`（选项注入）与 `..`（越界）。
fn check_path_arg(s: &str) -> Result<(), String> {
    if s.is_empty() || s.len() > 4096 {
        return Err("路径不能为空或过长".into());
    }
    if s.starts_with('-') {
        return Err("路径不能以 - 开头".into());
    }
    if s.contains("..") {
        return Err("路径不能包含 ..".into());
    }
    Ok(())
}

/// ref 类参数（分支 / 提交号）白名单：字母数字与 `._/-`，
/// 拒绝前导 `-`、`..`、`@`（upstream 语法）、空格与反斜杠。
fn check_ref(s: &str, what: &str) -> Result<(), String> {
    if s.is_empty() || s.len() > 200 {
        return Err(format!("{what}不能为空或过长"));
    }
    if s.starts_with('-') || s.starts_with('/') {
        return Err(format!("{what}不能以 - 或 / 开头"));
    }
    if s.contains("..") || s.contains('@') || s.contains('\\') || s.contains(' ') {
        return Err(format!("{what}包含非法字符"));
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
    {
        return Err(format!("{what}包含非法字符"));
    }
    Ok(())
}

/// clone url 协议白名单：https / http / ssh / git，或 scp 风格 `user@host:path`。
/// 拒绝 `ext::`（远程命令执行）、`file://`（读任意本地目录）与前导 `-`。
fn check_url(url: &str) -> Result<(), String> {
    if url.is_empty() || url.len() > 2048 || url.starts_with('-') || url.contains("..") {
        return Err("仓库地址不合法".into());
    }
    let scheme_ok = ["https://", "http://", "ssh://", "git://"]
        .iter()
        .any(|s| url.starts_with(s));
    // scp 风格：user@host:path（host 段限白名单字符；path 不以 / 开头，防本地绝对路径）
    let scp_ok = match url.split_once(':') {
        Some((userhost, path)) => {
            !path.is_empty()
                && !path.starts_with('/')
                && userhost.contains('@')
                && userhost
                    .chars()
                    .all(|c| c == '@' || c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        }
        None => false,
    };
    if scheme_ok || scp_ok {
        Ok(())
    } else {
        Err("仅支持 https / ssh / git 或 git@host:path 形式的仓库地址".into())
    }
}

/// 截断到上限，返回 (文本, 是否截断)。
fn cap(s: String, n: usize) -> (String, bool) {
    if s.len() <= n {
        return (s, false);
    }
    (
        s.chars().take(n).collect::<String>() + "\n…（输出过长已截断）",
        true,
    )
}

// ── 执行基础 ──────────────────────────────────────────────

/// 跑一条 git 命令，返回 (成功, stdout, stderr)。
///
/// 降权路径与 `plugin.rs run_capture` 同一约定：`user_cmd` 构造降权环境，
/// `pre_exec` 里 setsid → 关继承 fd → 清附加组 + setgid/setuid → 进资源笼子；
/// 任一步失败宁可 spawn 失败，也不让命令以 zapexec（root）身份跑。
fn run_git(
    cwd: &Path,
    user: Option<&str>,
    args: &[&str],
    timeout_secs: Option<u32>,
) -> Result<(bool, String, String), String> {
    run_git_ssh(cwd, user, args, timeout_secs, None)
}

/// 同 [`run_git`]，额外注入 `GIT_SSH_COMMAND`（网络操作绑定指定 SSH 私钥）。
fn run_git_ssh(
    cwd: &Path,
    user: Option<&str>,
    args: &[&str],
    timeout_secs: Option<u32>,
    ssh_command: Option<&str>,
) -> Result<(bool, String, String), String> {
    use std::os::unix::process::CommandExt;
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let arg_list: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (program, full): (&str, Vec<String>) = match timeout_secs {
        Some(t) => (
            "timeout",
            std::iter::once(t.to_string())
                .chain(std::iter::once("git".to_string()))
                .chain(arg_list)
                .collect(),
        ),
        None => ("git", arg_list),
    };
    let mut cmd = match user {
        Some(u) => {
            let (mut c, acc) = super::user_cmd(program, u)?;
            let (uid, gid) = (acc.uid, acc.gid);
            let res = std::sync::Arc::new(super::resource::TaskResource::prepare(&format!(
                "zapgit-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            )));
            let _ = unsafe {
                c.pre_exec(move || {
                    libc::setsid();
                    super::cloexec_inherited_fds();
                    super::drop_privileges(uid, gid)?;
                    res.enter();
                    Ok(())
                })
            };
            c
        }
        None => super::root_cmd(program),
    };
    if let Some(s) = ssh_command {
        cmd.env("GIT_SSH_COMMAND", s);
    }
    let o: Output = cmd
        .args(&full)
        .current_dir(cwd)
        // 网络操作禁止交互式认证提示（会永远挂住）；LC_ALL=C 统一输出格式
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("执行 git 失败: {e}"))?;
    Ok((
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).to_string(),
        String::from_utf8_lossy(&o.stderr).to_string(),
    ))
}

/// git 失败时统一转错误消息（stderr 优先，去尾空白）。
fn git_err(action: &str, stderr: &str, stdout: &str) -> String {
    let detail = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    let (detail, _) = cap(detail.to_string(), 8192);
    format!("{action}失败: {detail}")
}

// ── SSH 密钥（搭配个人中心「SSH 密钥」：私钥在 <home>/.ssh/zap_<name>）──

/// 远程名白名单：字母数字开头，仅 `[A-Za-z0-9_.-]`，≤64；
/// `key` / `sign` 是 config 子键保留名，禁止用作远程名。
fn check_remote_name(s: &str) -> Result<(), String> {
    if s.is_empty()
        || s.len() > 64
        || !s.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    {
        return Err("远程名称不合法（仅限字母数字与 _.-，字母数字开头）".into());
    }
    if matches!(s, "key" | "sign") {
        return Err("该远程名为系统保留，请换一个".into());
    }
    Ok(())
}

/// SSH 密钥名白名单（与 ssh_user_keys 同规则）：字母数字开头，仅 `[A-Za-z0-9_-]`，≤64。
fn check_key_name(s: &str) -> Result<(), String> {
    if s.is_empty()
        || s.len() > 64
        || !s.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        return Err("SSH 密钥名不合法".into());
    }
    Ok(())
}

/// 执行账号家目录：Some(u) 查 passwd；None = root（管理员无 Linux 账号）。
fn home_of(user: Option<&str>) -> Result<PathBuf, String> {
    match user {
        Some(u) => Ok(super::linux_account(u)?.home),
        None => Ok(PathBuf::from("/root")),
    }
}

/// 密钥名 → GIT_SSH_COMMAND。私钥必须已存在（路径单引号包裹防家目录含空格）。
/// BatchMode：认证失败立即报错不挂起；accept-new：首连自动记录主机指纹，
/// 指纹变更仍拒绝（防中间人）。
fn ssh_command_from_home(home: &Path, key: &str) -> Result<String, String> {
    check_key_name(key)?;
    let path = home.join(".ssh").join(format!("zap_{key}"));
    if !path.exists() {
        return Err(format!(
            "SSH 私钥不存在: zap_{key}（请先在 个人中心 → SSH 密钥 中生成或导入）"
        ));
    }
    let quoted = path.display().to_string().replace('\'', "'\\''");
    Ok(format!(
        "ssh -i '{quoted}' -o IdentitiesOnly=yes -o BatchMode=yes -o StrictHostKeyChecking=accept-new"
    ))
}

/// 密钥规格 → GIT_SSH_COMMAND：空 / "default" = 不注入（走 ssh 默认身份与配置）。
fn ssh_command_for(user: Option<&str>, key: Option<&str>) -> Result<Option<String>, String> {
    match key
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "default")
    {
        None => Ok(None),
        Some(k) => Ok(Some(ssh_command_from_home(&home_of(user)?, k)?)),
    }
}

/// 签名用公钥路径：具名密钥 → `zap_<name>.pub`；"default" → 依次探测
/// `id_ed25519.pub / id_ecdsa.pub / id_rsa.pub`。
fn sign_pub_path(user: Option<&str>, key: &str) -> Result<PathBuf, String> {
    let ssh = home_of(user)?.join(".ssh");
    if key == "default" {
        for n in ["id_ed25519.pub", "id_ecdsa.pub", "id_rsa.pub"] {
            let p = ssh.join(n);
            if p.exists() {
                return Ok(p);
            }
        }
        return Err("~/.ssh 下未找到默认 SSH 公钥（id_ed25519/id_ecdsa/id_rsa）".into());
    }
    check_key_name(key)?;
    let p = ssh.join(format!("zap_{key}.pub"));
    if !p.exists() {
        return Err(format!(
            "SSH 公钥不存在: zap_{key}.pub（请先在 个人中心 → SSH 密钥 中生成或导入）"
        ));
    }
    Ok(p)
}

/// 读仓库本地 `zap.ssh.*` 配置：(每远程密钥表, 仓库默认密钥, 签名密钥名)。
/// 存本地 config 而非 .gitmodules/DB：绑定随仓库目录走、不会被提交推送。
fn ssh_config(
    cwd: &Path,
    user: Option<&str>,
) -> (std::collections::HashMap<String, String>, String, String) {
    let mut per = std::collections::HashMap::new();
    let (mut def, mut sign) = (String::new(), String::new());
    if let Ok((true, o, _)) = run_git(cwd, user, &["config", "--get-regexp", r"^zap\.ssh\."], None)
    {
        for line in o.lines() {
            let Some((k, v)) = line.split_once(' ') else {
                continue;
            };
            match k.strip_prefix("zap.ssh.").unwrap_or_default() {
                "key" => def = v.trim().to_string(),
                "sign" => sign = v.trim().to_string(),
                r if !r.is_empty() => {
                    per.insert(r.to_string(), v.trim().to_string());
                }
                _ => {}
            }
        }
    }
    (per, def, sign)
}

/// 读单个 config 项（scope = "--local" / "--global"）；未设置或读取失败返回空串。
fn cfg_get(cwd: &Path, user: Option<&str>, scope: &str, key: &str) -> String {
    run_git(cwd, user, &["config", scope, "--get", key], None)
        .map(|(ok, o, _)| {
            if ok {
                o.lines().next().unwrap_or_default().trim().to_string()
            } else {
                String::new()
            }
        })
        .unwrap_or_default()
}

/// 仓库是否开启 SSH 提交签名（commit.gpgsign=true 且记录了签名密钥名）。
fn sign_enabled(cwd: &Path, user: Option<&str>, sign_key: &str) -> bool {
    !sign_key.is_empty()
        && run_git(cwd, user, &["config", "--get", "commit.gpgsign"], None)
            .map(|(ok, o, _)| ok && o.trim() == "true")
            .unwrap_or(false)
}

/// 当前分支上游所在远程名（"origin/main" → "origin"）；无上游为 None。
fn upstream_remote(cwd: &Path, user: Option<&str>) -> Option<String> {
    run_git(cwd, user, &["rev-parse", "--abbrev-ref", "@{u}"], None)
        .ok()
        .filter(|(ok, _, _)| *ok)
        .and_then(|(_, o, _)| o.trim().split('/').next().map(|s| s.to_string()))
        .filter(|s| !s.is_empty())
}

/// `git remote -v` → (name, fetch_url) 列表。
fn remote_entries(cwd: &Path, user: Option<&str>) -> Result<Vec<(String, String)>, String> {
    let (ok, out, err) = run_git(cwd, user, &["remote", "-v"], None)?;
    if !ok {
        return Err(git_err("读取远程", &err, &out));
    }
    let mut v = Vec::new();
    for line in out.lines() {
        let mut it = line.split_whitespace();
        let (Some(name), Some(url), Some(dir)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        if dir == "(fetch)" {
            v.push((name.to_string(), url.to_string()));
        }
    }
    Ok(v)
}

/// 写 / 清（key 空）一条 `zap.ssh.<name|key>` 配置；具名密钥先校验存在性。
fn set_key_config(
    cwd: &Path,
    user: Option<&str>,
    remote: Option<&str>,
    key: &str,
) -> Result<(), String> {
    if let Some(r) = remote {
        check_remote_name(r)?;
    }
    let cfg = match remote {
        Some(r) => format!("zap.ssh.{r}"),
        None => "zap.ssh.key".to_string(),
    };
    if key.is_empty() {
        // 未设置时 --unset 退出码非 0，视为已清除
        let _ = run_git(cwd, user, &["config", "--unset", &cfg], None);
        return Ok(());
    }
    if key != "default" {
        ssh_command_for(user, Some(key))?;
    }
    let (ok, out, err) = run_git(cwd, user, &["config", &cfg, key], None)?;
    if !ok {
        return Err(git_err("保存密钥绑定", &err, &out));
    }
    Ok(())
}

// ── 各操作（同步实现，外层 blocking() 包 spawn_blocking）──

/// 仓库概览：根目录 / 当前分支 / 上游 / ahead-behind / remote / 变更数 / HEAD。
fn op_repo(cwd: &Path, user: Option<&str>) -> Result<(String, Value), String> {
    let (ok, root_out, err) = run_git(cwd, user, &["rev-parse", "--show-toplevel"], None)?;
    if !ok {
        return Err(git_err("打开仓库", &err, &root_out));
    }
    let root = root_out.trim().to_string();

    let branch = run_git(cwd, user, &["branch", "--show-current"], None)
        .map(|(_, o, _)| o.trim().to_string())
        .unwrap_or_default();
    let upstream = run_git(cwd, user, &["rev-parse", "--abbrev-ref", "@{u}"], None)
        .map(|(ok, o, _)| {
            if ok {
                o.trim().to_string()
            } else {
                String::new()
            }
        })
        .unwrap_or_default();
    // ahead/behind：HEAD 与上游的双向差集计数（无上游时静默归零）
    let (mut ahead, mut behind) = (0u32, 0u32);
    if !upstream.is_empty()
        && let Ok((true, o, _)) = run_git(
            cwd,
            user,
            &["rev-list", "--left-right", "--count", "HEAD...@{u}"],
            None,
        )
    {
        let mut it = o.trim().split('\t');
        ahead = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        behind = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    }
    // 远程列表附带 SSH 密钥绑定（zap.ssh.* 本地 config）
    let (key_per, default_key, sign_key) = ssh_config(cwd, user);
    let remotes: Vec<Value> = remote_entries(cwd, user)?
        .into_iter()
        .map(|(name, url)| {
            json!({
                "name": name,
                "url": url,
                "ssh_key": key_per.get(&name).cloned().unwrap_or_default(),
            })
        })
        .collect();
    let sign = json!({ "enabled": sign_enabled(cwd, user, &sign_key), "key": sign_key });
    // 提交身份：本地（仓库级）与全局两套，前端设置页据此展示「用全局 / 用本地」
    let identity = json!({
        "local": {
            "name": cfg_get(cwd, user, "--local", "user.name"),
            "email": cfg_get(cwd, user, "--local", "user.email"),
        },
        "global": {
            "name": cfg_get(cwd, user, "--global", "user.name"),
            "email": cfg_get(cwd, user, "--global", "user.email"),
        },
    });
    let dirty = run_git(cwd, user, &["status", "--porcelain"], None)
        .map(|(_, o, _)| o.lines().filter(|l| !l.trim().is_empty()).count() as u32)
        .unwrap_or(0);
    let head = run_git(
        cwd,
        user,
        &["log", "-1", "--pretty=format:%h%x1f%s%x1f%an%x1f%at"],
        None,
    )
    .ok()
    .filter(|(ok, _, _)| *ok)
    .map(|(_, o, _)| {
        let f: Vec<&str> = o.trim().split('\x1f').collect();
        json!({
            "hash": f.first().copied().unwrap_or(""),
            "subject": f.get(1).copied().unwrap_or(""),
            "author": f.get(2).copied().unwrap_or(""),
            "ts": f.get(3).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0),
        })
    })
    .unwrap_or(Value::Null);

    Ok((
        "ok".into(),
        json!({
            "root": root,
            "branch": branch,
            "upstream": upstream,
            "ahead": ahead,
            "behind": behind,
            "remotes": remotes,
            "default_key": default_key,
            "sign": sign,
            "identity": identity,
            "dirty": dirty,
            "head": head,
        }),
    ))
}

/// 工作区状态：porcelain 逐行解析（quotepath=false，中文 / 特殊文件名原样输出）。
/// 子模块（gitlink）条目保持可见并额外标记：
/// `submodule`=是否 gitlink；`subDirtyOnly`=仅内部改动（指针未变，父仓库无可提交内容）。
fn op_status(cwd: &Path, user: Option<&str>) -> Result<(String, Value), String> {
    let (ok, out, err) = run_git(
        cwd,
        user,
        &["-c", "core.quotepath=false", "status", "--porcelain"],
        None,
    )?;
    if !ok {
        return Err(git_err("读取状态", &err, &out));
    }
    let mut items: Vec<(char, char, String)> = Vec::new();
    for line in out.lines() {
        let chars: Vec<char> = line.chars().collect();
        if chars.len() < 4 {
            continue;
        }
        let (x, y) = (chars[0], chars[1]);
        let mut p: String = chars[3..].iter().collect();
        // 重命名 / 复制行是 "R  old -> new"，展示以新路径为准
        if (x == 'R' || x == 'C')
            && let Some((_old, new)) = p.split_once(" -> ")
        {
            p = new.to_string();
        }
        items.push((x, y, p));
    }

    // gitlink（mode 160000）识别：porcelain 行无法区分普通文件与子模块，需查索引。
    // pathspec 加 ":/" 前缀保证 cwd 位于子目录时仍按仓库根解析（porcelain 路径恒为根相对）。
    let cand: Vec<String> = items
        .iter()
        .filter(|(x, y, _)| !(*x == '?' && *y == '?'))
        .map(|(_, _, p)| format!(":/{p}"))
        .take(1000)
        .collect();
    let mut gitlinks = std::collections::HashSet::new();
    if !cand.is_empty() {
        let mut args: Vec<&str> = vec!["-c", "core.quotepath=false", "ls-files", "-s", "--"];
        args.extend(cand.iter().map(|s| s.as_str()));
        if let Ok((true, o, _)) = run_git(cwd, user, &args, None) {
            for l in o.lines() {
                if let Some((meta, path)) = l.split_once('\t')
                    && meta.starts_with("160000 ")
                {
                    gitlinks.insert(path.to_string());
                }
            }
        }
    }
    // 仅内部脏 vs 指针变化：diff 默认会把内部脏子模块标为 -dirty，
    // 必须加 --ignore-submodules=dirty 才只列出 gitlink SHA 真正变化的路径
    let dirty_cand: Vec<String> = items
        .iter()
        .filter(|(x, _, p)| *x == ' ' && gitlinks.contains(p))
        .map(|(_, _, p)| format!(":/{p}"))
        .collect();
    let mut moved = std::collections::HashSet::new();
    if !dirty_cand.is_empty() {
        let mut args: Vec<&str> = vec![
            "-c",
            "core.quotepath=false",
            "diff",
            "--name-only",
            "--ignore-submodules=dirty",
            "--",
        ];
        args.extend(dirty_cand.iter().map(|s| s.as_str()));
        if let Ok((true, o, _)) = run_git(cwd, user, &args, None) {
            moved = o.lines().map(|s| s.to_string()).collect();
        }
    }

    let mut out_items = Vec::new();
    for (x, y, p) in &items {
        let is_sub = gitlinks.contains(p);
        let dirty_only = is_sub && *x == ' ' && *y == 'M' && !moved.contains(p);
        out_items.push(json!({
            "path": p,
            "index": x.to_string(),
            "worktree": y.to_string(),
            "untracked": *x == '?' && *y == '?',
            "submodule": is_sub,
            "subDirtyOnly": dirty_only,
        }));
    }
    Ok(("ok".into(), json!({ "items": out_items })))
}

/// 提交历史（%x1e 分记录、%x1f 分字段，避免 subject 里的分隔符歧义）。
fn op_log(
    cwd: &Path,
    user: Option<&str>,
    branch: Option<&str>,
    limit: u32,
    offset: u32,
) -> Result<(String, Value), String> {
    if let Some(b) = branch {
        check_ref(b, "分支名")?;
    }
    let limit = limit.clamp(1, 200);
    let n = limit.to_string();
    let skip = offset.to_string();
    let mut args: Vec<&str> = vec![
        "-c",
        "core.quotepath=false",
        "log",
        "--pretty=format:%H%x1f%h%x1f%an%x1f%ae%x1f%at%x1f%s%x1e",
        "-n",
        &n,
        "--skip",
        &skip,
    ];
    if let Some(b) = branch {
        args.push(b);
    }
    let (ok, out, err) = run_git(cwd, user, &args, None)?;
    // 空仓库（还没有提交）时 git log 报错，按空历史处理
    if !ok {
        if err.contains("does not have any commits") || err.contains("bad default revision") {
            return Ok(("ok".into(), json!({ "items": [] })));
        }
        return Err(git_err("读取历史", &err, &out));
    }
    let mut items = Vec::new();
    for rec in out.split('\x1e') {
        let f: Vec<&str> = rec.trim_start_matches('\n').split('\x1f').collect();
        if f.len() < 6 || f[0].is_empty() {
            continue;
        }
        items.push(json!({
            "hash": f[0],
            "short": f[1],
            "author": f[2],
            "email": f[3],
            "ts": f[4].parse::<i64>().unwrap_or(0),
            "subject": f[5],
        }));
    }
    Ok(("ok".into(), json!({ "items": items })))
}

/// diff：工作区（缺省）/ 暂存区（staged）/ 指定提交（commit）/ 限定单文件（path）。
fn op_diff(
    cwd: &Path,
    user: Option<&str>,
    path: Option<&str>,
    commit: Option<&str>,
    staged: bool,
) -> Result<(String, Value), String> {
    let (ok, out, err) = if let Some(c) = commit {
        check_ref(c, "提交号")?;
        run_git(
            cwd,
            user,
            &[
                "-c",
                "core.quotepath=false",
                "show",
                "--no-color",
                "--format=commit %h %s (%an, %ci)",
                c,
            ],
            None,
        )?
    } else {
        let mut args: Vec<&str> = vec!["-c", "core.quotepath=false", "diff", "--no-color"];
        if staged {
            args.push("--cached");
        }
        if let Some(p) = path {
            check_path_arg(p)?;
            args.push("--");
            args.push(p);
        }
        run_git(cwd, user, &args, None)?
    };
    if !ok {
        return Err(git_err("读取 diff", &err, &out));
    }
    let (text, truncated) = cap(out, MAX_OUTPUT);
    Ok(("ok".into(), json!({ "diff": text, "truncated": truncated })))
}

/// 暂存操作：add / unstage / restore（paths 空 = 全部；restore 会丢弃工作区修改）。
fn op_stage(
    cwd: &Path,
    user: Option<&str>,
    op: &str,
    paths: &[String],
) -> Result<(String, Value), String> {
    for p in paths {
        check_path_arg(p)?;
    }
    let mut args: Vec<&str> = match op {
        "add" => vec!["add", "-A"],
        "unstage" => vec!["restore", "--staged"],
        "restore" => vec!["restore"],
        _ => return Err(format!("不支持的暂存操作: {op}")),
    };
    let path_refs: Vec<&str> = paths.iter().map(|s| s.as_str()).collect();
    if path_refs.is_empty() {
        args.push(".");
    } else {
        args.push("--");
        args.extend(path_refs);
    }
    let (ok, out, err) = run_git(cwd, user, &args, None)?;
    if !ok {
        return Err(git_err("暂存操作", &err, &out));
    }
    // 显式路径 add 后仍无任何内容进入暂存区：典型场景是子模块仅内部改动（gitlink 未变），
    // git add 会静默成功但什么都不暂存，需给出可操作提示而非假装成功
    if op == "add" && !paths.is_empty() {
        let mut ck: Vec<&str> = vec!["diff", "--cached", "--name-only", "--"];
        ck.extend(paths.iter().map(|s| s.as_str()));
        let staged_any = run_git(cwd, user, &ck, None)
            .map(|(o2, o, _)| !o2 || !o.trim().is_empty())
            .unwrap_or(true);
        if !staged_any {
            return Ok((
                "未暂存任何更改：所选内容对父仓库没有可提交的变更。\
                 若为子模块且仅内部有改动（指针未变），需先进入子模块目录提交其内部改动，\
                 再回父仓库暂存并提交指针更新。"
                    .into(),
                json!({ "ok": true, "nothingStaged": true }),
            ));
        }
    }
    let label = match op {
        "add" => "已暂存",
        "unstage" => "已取消暂存",
        _ => "已还原工作区",
    };
    Ok((label.into(), json!({ "ok": true })))
}

/// 提交暂存区，返回新提交 hash；amend=true 时改写最近一次提交（git commit --amend）。
fn op_commit(
    cwd: &Path,
    user: Option<&str>,
    message: &str,
    amend: bool,
) -> Result<(String, Value), String> {
    let msg = message.trim();
    if msg.is_empty() || msg.len() > 4096 {
        return Err("提交信息不能为空且不超过 4096 字符".into());
    }
    let args: Vec<&str> = if amend {
        vec!["commit", "--amend", "-m", msg]
    } else {
        vec!["commit", "-m", msg]
    };
    let (ok, out, err) = run_git(cwd, user, &args, None)?;
    if !ok {
        // 无暂存内容时 git 的原文（含子模块仅内部脏的场景）对面板用户不可读，转成可操作提示
        if format!("{err}\n{out}").contains("no changes added to commit") {
            return Err(
                "提交失败：没有已暂存的更改。请先在「变更」中勾选文件并暂存；\
                        若改动只在子模块内部（指针未变），需先进入子模块目录提交其内部改动，\
                        再回父仓库提交指针更新。"
                    .into(),
            );
        }
        return Err(git_err("提交", &err, &out));
    }
    let hash = run_git(cwd, user, &["rev-parse", "HEAD"], None)
        .map(|(_, o, _)| o.trim().to_string())
        .unwrap_or_default();
    Ok((
        out.lines().next().unwrap_or("已提交").trim().to_string(),
        json!({ "hash": hash }),
    ))
}

/// 分支清单：for-each-ref 一次拿全（本地 + 远程跟踪），附当前分支。
fn op_branches(cwd: &Path, user: Option<&str>) -> Result<(String, Value), String> {
    let (ok, out, err) = run_git(
        cwd,
        user,
        &[
            "for-each-ref",
            "refs/heads",
            "refs/remotes",
            "--format=%(refname)%1f%(objectname:short)%1f%(upstream:short)%1f%(HEAD)%1f%(committerdate:unix)%1f%(contents:subject)",
        ],
        None,
    )?;
    if !ok {
        return Err(git_err("读取分支", &err, &out));
    }
    let current = run_git(cwd, user, &["branch", "--show-current"], None)
        .map(|(_, o, _)| o.trim().to_string())
        .unwrap_or_default();
    let (mut local, mut remote) = (Vec::new(), Vec::new());
    for line in out.lines() {
        let f: Vec<&str> = line.split('\x1f').collect();
        if f.len() < 6 {
            continue;
        }
        let full = f[0];
        // 跳过 origin/HEAD 这类符号引用
        if full.ends_with("/HEAD") {
            continue;
        }
        let (name, is_local) = if let Some(n) = full.strip_prefix("refs/heads/") {
            (n, true)
        } else if let Some(n) = full.strip_prefix("refs/remotes/") {
            (n, false)
        } else {
            continue;
        };
        let item = json!({
            "name": name,
            "hash": f[1],
            "upstream": f[2],
            "head": f[3] == "*",
            "ts": f[4].parse::<i64>().unwrap_or(0),
            "subject": f[5],
        });
        if is_local {
            local.push(item);
        } else {
            remote.push(item);
        }
    }
    Ok((
        "ok".into(),
        json!({ "current": current, "local": local, "remote": remote }),
    ))
}

/// 分支操作：checkout / create / delete / rename。
fn op_branch(
    cwd: &Path,
    user: Option<&str>,
    op: &str,
    name: &str,
    new_name: Option<&str>,
    force: bool,
) -> Result<(String, Value), String> {
    check_ref(name, "分支名")?;
    let args: Vec<&str> = match op {
        // checkout 依赖 git 自身 DWIM：本地没有但远程有同名分支时自动建跟踪分支
        "checkout" => vec!["checkout", name],
        "create" => vec!["checkout", "-b", name],
        "delete" => {
            if force {
                vec!["branch", "-D", name]
            } else {
                vec!["branch", "-d", name]
            }
        }
        "rename" => {
            let nn = new_name.ok_or("重命名需要新分支名")?;
            check_ref(nn, "新分支名")?;
            vec!["branch", "-m", name, nn]
        }
        _ => return Err(format!("不支持的分支操作: {op}")),
    };
    let (ok, out, err) = run_git(cwd, user, &args, None)?;
    if !ok {
        return Err(git_err("分支操作", &err, &out));
    }
    let label = match op {
        "checkout" => format!("已切换到 {name}"),
        "create" => format!("已创建并切换到 {name}"),
        "delete" => format!("已删除分支 {name}"),
        _ => format!("已重命名为 {}", new_name.unwrap_or("")),
    };
    let combined = if out.trim().is_empty() {
        err.trim().to_string()
    } else {
        out.trim().to_string()
    };
    Ok((label, json!({ "ok": true, "output": combined })))
}

/// 远端同步：fetch / pull / push（网络操作，套 timeout）。
///
/// pull 策略由 `pull_mode` 指定：ff-only（缺省，不自动生成 merge 提交，冲突时把决定权
/// 交还用户）/ rebase / merge；push 的 force 用 `--force-with-lease`（远程被别人推过就拒绝，比 -f 安全）。
/// SSH 密钥解析优先级：显式 `ssh_key` 参数 > 目标远程绑定（zap.ssh.<remote>）>
/// 仓库默认（zap.ssh.key）；push 的目标远程可经 `remote` 指定（缺省 origin），
/// pull 取当前分支上游所在远程，fetch --all 用仓库默认。
#[allow(clippy::too_many_arguments)] // 同步需携带分支/强制/远程/密钥/策略，参数固定
fn op_sync(
    cwd: &Path,
    user: Option<&str>,
    op: &str,
    branch: Option<&str>,
    force: bool,
    remote: Option<&str>,
    ssh_key: Option<&str>,
    pull_mode: Option<&str>,
) -> Result<(String, Value), String> {
    if let Some(b) = branch {
        check_ref(b, "分支名")?;
    }
    if let Some(r) = remote {
        check_remote_name(r)?;
    }
    // pull 策略白名单校验（缺省 ff-only），非法值在触碰网络前拒绝
    let pull_mode = match pull_mode.map(str::trim).filter(|s| !s.is_empty()) {
        Some(m) if matches!(m, "ff-only" | "rebase" | "merge") => m,
        Some(m) => return Err(format!("不支持的 pull 策略: {m}")),
        None => "ff-only",
    };
    // 密钥归属远程：push 用显式 remote（带 branch 未指定 remote 时兼容旧行为取 origin）；
    // pull 与裸 push 尽力解析当前分支上游所在远程；fetch --all 只用仓库默认
    let key_remote: Option<String> = match op {
        "push" => match (remote, branch) {
            (Some(r), _) => Some(r.to_string()),
            (None, Some(_)) => Some("origin".to_string()),
            (None, None) => upstream_remote(cwd, user),
        },
        "pull" => upstream_remote(cwd, user),
        _ => None,
    };
    let (per, def, _) = ssh_config(cwd, user);
    let key_spec = match ssh_key.map(str::trim).filter(|s| !s.is_empty()) {
        Some(k) => Some(k.to_string()),
        None => key_remote
            .as_deref()
            .and_then(|r| per.get(r).cloned())
            .filter(|s| !s.is_empty())
            .or_else(|| (!def.is_empty()).then_some(def.clone())),
    };
    let sshc = ssh_command_for(user, key_spec.as_deref())?;
    let args: Vec<&str> = match op {
        "fetch" => vec!["fetch", "--all", "--prune"],
        "pull" => match pull_mode {
            "rebase" => vec!["pull", "--rebase"],
            "merge" => vec!["pull", "--no-rebase"],
            _ => vec!["pull", "--ff-only"],
        },
        "push" => {
            // 显式目标：push <remote> [branch]；remote 与 branch 都未指定则裸 push
            // （遵循 push.default 与上游配置，保持旧行为）
            let r = remote.unwrap_or("origin");
            match branch {
                Some(b) if force => vec!["push", "--force-with-lease", r, b],
                Some(b) => vec!["push", r, b],
                None if force && remote.is_some() => vec!["push", "--force-with-lease", r],
                None if force => vec!["push", "--force-with-lease"],
                None if remote.is_some() => vec!["push", r],
                None => vec!["push"],
            }
        }
        _ => return Err(format!("不支持的同步操作: {op}")),
    };
    let (ok, out, err) = run_git_ssh(cwd, user, &args, Some(NET_TIMEOUT), sshc.as_deref())?;
    // git 的进度信息走 stderr，成功时也要带给用户看
    let mut combined = out.trim().to_string();
    if !err.trim().is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(err.trim());
    }
    let (combined, _) = cap(combined, 64 * 1024);
    if !ok {
        return Err(git_err(&format!("git {op}"), &err, &out));
    }
    let msg = match op {
        "fetch" => "fetch 完成",
        "pull" => "pull 完成",
        _ => "push 完成",
    };
    Ok((msg.into(), json!({ "ok": true, "output": combined })))
}

/// stash：list / save / pop / apply / drop。
fn op_stash(
    cwd: &Path,
    user: Option<&str>,
    op: &str,
    index: Option<u32>,
    message: Option<&str>,
) -> Result<(String, Value), String> {
    if op == "list" {
        let (ok, out, err) = run_git(
            cwd,
            user,
            &["stash", "list", "--pretty=format:%gd%x1f%gs%x1f%ci%x1e"],
            None,
        )?;
        if !ok {
            return Err(git_err("读取 stash", &err, &out));
        }
        let mut items = Vec::new();
        for rec in out.split('\x1e') {
            let f: Vec<&str> = rec.trim_start_matches('\n').split('\x1f').collect();
            if f.len() < 3 || f[0].is_empty() {
                continue;
            }
            items.push(json!({ "ref": f[0], "desc": f[1], "date": f[2] }));
        }
        return Ok(("ok".into(), json!({ "items": items })));
    }
    let args: Vec<String> = match op {
        "save" => {
            let mut v = vec!["stash".to_string(), "push".to_string()];
            if let Some(m) = message.filter(|m| !m.trim().is_empty()) {
                if m.len() > 1024 {
                    return Err("stash 备注过长".into());
                }
                v.push("-m".to_string());
                v.push(m.to_string());
            }
            v
        }
        "pop" | "apply" | "drop" => {
            let i = index.ok_or("需要 stash 序号")?;
            vec!["stash".into(), op.into(), format!("stash@{{{i}}}")]
        }
        _ => return Err(format!("不支持的 stash 操作: {op}")),
    };
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let (ok, out, err) = run_git(cwd, user, &arg_refs, None)?;
    if !ok {
        return Err(git_err("stash 操作", &err, &out));
    }
    let summary = if out.trim().is_empty() {
        err.trim()
    } else {
        out.trim()
    }
    .lines()
    .next()
    .unwrap_or("ok")
    .to_string();
    Ok((summary.clone(), json!({ "ok": true, "output": summary })))
}

/// 建仓：init（cwd 即仓库目录）/ clone（在 cwd 下克隆 url）。
fn op_setup(
    cwd: &Path,
    user: Option<&str>,
    op: &str,
    url: Option<&str>,
    ssh_key: Option<&str>,
) -> Result<(String, Value), String> {
    let (ok, out, err, msg) = match op {
        "init" => {
            let (ok, out, err) = run_git(cwd, user, &["init"], None)?;
            (ok, out, err, "仓库已初始化".to_string())
        }
        "clone" => {
            let u = url.ok_or("clone 需要仓库地址")?;
            check_url(u)?;
            // ssh:// / git@host:… 形式的地址必须走 SSH，显式密钥经 GIT_SSH_COMMAND 注入
            let sshc = ssh_command_for(user, ssh_key)?;
            let (ok, out, err) = run_git_ssh(
                cwd,
                user,
                &["clone", u],
                Some(CLONE_TIMEOUT),
                sshc.as_deref(),
            )?;
            (ok, out, err, "克隆完成".to_string())
        }
        _ => return Err(format!("不支持的建仓操作: {op}")),
    };
    if !ok {
        return Err(git_err(op, &err, &out));
    }
    // clone 的目标目录名由 git 从 url 推导，前端克隆后重新打开仓库即可
    let root = if op == "init" {
        cwd.display().to_string()
    } else {
        String::new()
    };
    Ok((msg, json!({ "ok": true, "root": root })))
}

/// 远程与 SSH 密钥管理：list / add / set_url / remove / set_key / set_sign / set_identity。
///
/// 密钥绑定存仓库本地 config `zap.ssh.*`（不进版本库、不出仓库目录）：
/// `zap.ssh.key`=仓库默认密钥，`zap.ssh.<remote>`=单远程绑定，`zap.ssh.sign`=签名密钥。
#[allow(clippy::too_many_arguments)] // 远程/密钥/身份各操作字段固定，拆结构体收益低
fn op_remote(
    cwd: &Path,
    user: Option<&str>,
    op: &str,
    name: Option<&str>,
    url: Option<&str>,
    ssh_key: Option<&str>,
    email: Option<&str>,
    local: bool,
) -> Result<(String, Value), String> {
    match op {
        "list" => {
            let (per, def, sign_key) = ssh_config(cwd, user);
            let remotes: Vec<Value> = remote_entries(cwd, user)?
                .into_iter()
                .map(|(n, u)| {
                    json!({ "name": n, "url": u, "ssh_key": per.get(&n).cloned().unwrap_or_default() })
                })
                .collect();
            Ok((
                "ok".into(),
                json!({
                    "remotes": remotes,
                    "default_key": def,
                    "sign": { "enabled": sign_enabled(cwd, user, &sign_key), "key": sign_key },
                }),
            ))
        }
        "add" => {
            let n = name.ok_or("需要远程名称")?;
            check_remote_name(n)?;
            let u = url.ok_or("需要远程 URL")?;
            check_url(u)?;
            let (ok, out, err) = run_git(cwd, user, &["remote", "add", n, u], None)?;
            if !ok {
                return Err(git_err("添加远程", &err, &out));
            }
            if let Some(k) = ssh_key.map(str::trim).filter(|s| !s.is_empty()) {
                set_key_config(cwd, user, Some(n), k)?;
            }
            Ok((format!("已添加远程 {n}"), json!({ "ok": true })))
        }
        "set_url" => {
            let n = name.ok_or("需要远程名称")?;
            check_remote_name(n)?;
            let u = url.ok_or("需要远程 URL")?;
            check_url(u)?;
            let (ok, out, err) = run_git(cwd, user, &["remote", "set-url", n, u], None)?;
            if !ok {
                return Err(git_err("修改远程 URL", &err, &out));
            }
            Ok((format!("已更新远程 {n} 的 URL"), json!({ "ok": true })))
        }
        "remove" => {
            let n = name.ok_or("需要远程名称")?;
            check_remote_name(n)?;
            let (ok, out, err) = run_git(cwd, user, &["remote", "remove", n], None)?;
            if !ok {
                return Err(git_err("删除远程", &err, &out));
            }
            let _ = set_key_config(cwd, user, Some(n), "");
            Ok((format!("已删除远程 {n}"), json!({ "ok": true })))
        }
        // name 空 = 仓库默认密钥；ssh_key 空 = 清除绑定
        "set_key" => {
            let key = ssh_key.unwrap_or("").trim();
            let r = name.map(str::trim).filter(|s| !s.is_empty());
            set_key_config(cwd, user, r, key)?;
            let label = match (r, key.is_empty()) {
                (_, true) => "已清除密钥绑定".to_string(),
                (Some(n), false) => format!("远程 {n} 已绑定密钥 {key}"),
                (None, false) => format!("仓库默认密钥已设为 {key}"),
            };
            Ok((label, json!({ "ok": true })))
        }
        // ssh_key 空 = 关闭提交签名；否则以该 SSH 密钥签名提交（gpg.format=ssh）
        "set_sign" => {
            let key = ssh_key.unwrap_or("").trim();
            if key.is_empty() {
                let (ok, out, err) =
                    run_git(cwd, user, &["config", "commit.gpgsign", "false"], None)?;
                if !ok {
                    return Err(git_err("关闭提交签名", &err, &out));
                }
                let _ = run_git(cwd, user, &["config", "--unset", "zap.ssh.sign"], None);
                return Ok(("已关闭提交签名".into(), json!({ "ok": true })));
            }
            let pubp = sign_pub_path(user, key)?.display().to_string();
            for (k, v) in [
                ("gpg.format", "ssh"),
                ("commit.gpgsign", "true"),
                ("user.signingkey", pubp.as_str()),
                ("zap.ssh.sign", key),
            ] {
                let (ok, out, err) = run_git(cwd, user, &["config", k, v], None)?;
                if !ok {
                    return Err(git_err("配置提交签名", &err, &out));
                }
            }
            Ok((
                format!("已启用 SSH 密钥 {key} 签名提交"),
                json!({ "ok": true }),
            ))
        }
        // 提交身份：local=true 写仓库本地 user.name/user.email；false 清除本地配置回退全局
        "set_identity" => {
            if !local {
                for k in ["user.name", "user.email"] {
                    // 未设置时 --unset 退出码非 0，视为已清除
                    let _ = run_git(cwd, user, &["config", "--local", "--unset", k], None);
                }
                return Ok(("已改用全局 Git 配置".into(), json!({ "ok": true })));
            }
            let n = name.map(str::trim).unwrap_or_default();
            let e = email.map(str::trim).unwrap_or_default();
            if n.is_empty() || e.is_empty() {
                return Err("使用本地配置时名称与邮箱均需填写".into());
            }
            if !e.contains('@') || e.contains(' ') {
                return Err(format!("邮箱格式不正确: {e}"));
            }
            for (k, v) in [("user.name", n), ("user.email", e)] {
                let (ok, out, err) = run_git(cwd, user, &["config", "--local", k, v], None)?;
                if !ok {
                    return Err(git_err("设置提交身份", &err, &out));
                }
            }
            Ok((
                format!("本仓库提交身份已设为 {n} <{e}>"),
                json!({ "ok": true }),
            ))
        }
        _ => Err(format!("不支持的远程操作: {op}")),
    }
}

// ── 异步入口（spawn_blocking + cwd 校验 + Response 包装）──

async fn blocking<F>(cwd: String, user: Option<String>, f: F) -> Response
where
    F: FnOnce(&Path, Option<&str>) -> Result<(String, Value), String> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        match check_cwd(&cwd).and_then(|c| f(&c, user.as_deref())) {
            Ok((msg, data)) => Response::ok(msg, Some(data)),
            Err(e) => Response::err(-1, e),
        }
    })
    .await
    .unwrap_or_else(|e| Response::err(-1, format!("任务执行失败: {e}")))
}

pub async fn repo(cwd: String, user: Option<String>) -> Response {
    blocking(cwd, user, op_repo).await
}
pub async fn status(cwd: String, user: Option<String>) -> Response {
    blocking(cwd, user, op_status).await
}
pub async fn log(
    cwd: String,
    user: Option<String>,
    branch: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Response {
    blocking(cwd, user, move |c, u| {
        op_log(
            c,
            u,
            branch.as_deref(),
            limit.unwrap_or(50),
            offset.unwrap_or(0),
        )
    })
    .await
}
pub async fn diff(
    cwd: String,
    user: Option<String>,
    path: Option<String>,
    commit: Option<String>,
    staged: bool,
) -> Response {
    blocking(cwd, user, move |c, u| {
        op_diff(c, u, path.as_deref(), commit.as_deref(), staged)
    })
    .await
}
pub async fn stage(cwd: String, user: Option<String>, op: String, paths: Vec<String>) -> Response {
    blocking(cwd, user, move |c, u| op_stage(c, u, &op, &paths)).await
}
pub async fn commit(cwd: String, user: Option<String>, message: String, amend: bool) -> Response {
    blocking(cwd, user, move |c, u| op_commit(c, u, &message, amend)).await
}
pub async fn branches(cwd: String, user: Option<String>) -> Response {
    blocking(cwd, user, op_branches).await
}
pub async fn branch(
    cwd: String,
    user: Option<String>,
    op: String,
    name: String,
    new_name: Option<String>,
    force: bool,
) -> Response {
    blocking(cwd, user, move |c, u| {
        op_branch(c, u, &op, &name, new_name.as_deref(), force)
    })
    .await
}
#[allow(clippy::too_many_arguments)] // 与 op_sync 参数一一对应
pub async fn sync(
    cwd: String,
    user: Option<String>,
    op: String,
    branch: Option<String>,
    force: bool,
    remote: Option<String>,
    ssh_key: Option<String>,
    pull_mode: Option<String>,
) -> Response {
    blocking(cwd, user, move |c, u| {
        op_sync(
            c,
            u,
            &op,
            branch.as_deref(),
            force,
            remote.as_deref(),
            ssh_key.as_deref(),
            pull_mode.as_deref(),
        )
    })
    .await
}
pub async fn stash(
    cwd: String,
    user: Option<String>,
    op: String,
    index: Option<u32>,
    message: Option<String>,
) -> Response {
    blocking(cwd, user, move |c, u| {
        op_stash(c, u, &op, index, message.as_deref())
    })
    .await
}
pub async fn setup(
    cwd: String,
    user: Option<String>,
    op: String,
    url: Option<String>,
    ssh_key: Option<String>,
) -> Response {
    blocking(cwd, user, move |c, u| {
        op_setup(c, u, &op, url.as_deref(), ssh_key.as_deref())
    })
    .await
}
#[allow(clippy::too_many_arguments)] // 与 op_remote 字段一一对应
pub async fn remote(
    cwd: String,
    user: Option<String>,
    op: String,
    name: Option<String>,
    url: Option<String>,
    ssh_key: Option<String>,
    email: Option<String>,
    local: bool,
) -> Response {
    blocking(cwd, user, move |c, u| {
        op_remote(
            c,
            u,
            &op,
            name.as_deref(),
            url.as_deref(),
            ssh_key.as_deref(),
            email.as_deref(),
            local,
        )
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 参数校验：注入向量一律拒绝，合法形态放行。
    #[test]
    fn git_arg_validation() {
        // ref：选项注入 / 越界 / upstream 语法 / 空白
        assert!(check_ref("-x", "分支名").is_err());
        assert!(check_ref("a..b", "分支名").is_err());
        assert!(check_ref("a@{u}", "分支名").is_err());
        assert!(check_ref("a b", "分支名").is_err());
        assert!(check_ref("/x", "分支名").is_err());
        assert!(check_ref("feature/foo-1.2_x", "分支名").is_ok());
        assert!(check_ref("0a1b2c3", "提交号").is_ok());
        // path：选项注入 / 越界
        assert!(check_path_arg("--exec=rm").is_err());
        assert!(check_path_arg("../../etc/passwd").is_err());
        assert!(check_path_arg("src/中文 文件.txt").is_ok());
        // url：ext:: 与 file:// 是经典注入 / 越权向量，一律拒绝
        assert!(check_url("ext::sh -c whoami").is_err());
        assert!(check_url("file:///etc").is_err());
        assert!(check_url("--upload-pack=touch /tmp/pwn").is_err());
        assert!(check_url("https://example.com/u/r.git").is_ok());
        assert!(check_url("ssh://git@example.com/u/r.git").is_ok());
        assert!(check_url("git@example.com:u/r.git").is_ok());
        // cwd：相对路径拒绝
        assert!(check_cwd("relative/path").is_err());
        assert!(check_cwd("/definitely/not/exists/zap").is_err());
        // pull 策略：白名单外取值在触碰网络前拒绝
        assert!(
            op_sync(
                Path::new("/tmp"),
                None,
                "pull",
                None,
                false,
                None,
                None,
                Some("bogus")
            )
            .is_err()
        );
    }

    /// 端到端（user=None，不降权、以当前用户直跑 git）：
    /// init → 写文件 → status 未跟踪 → add → commit → log / repo / branches /
    /// 修改 → diff / stash save-list-pop 全链路。
    #[test]
    fn git_ops_end_to_end() {
        if run_git(Path::new("/tmp"), None, &["--version"], None).is_err() {
            eprintln!("git 不可用，跳过 e2e");
            return;
        }
        let dir = std::env::temp_dir().join(format!("zap-git-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.canonicalize().unwrap();

        let (ok, _, err) = run_git(&root, None, &["init"], None).unwrap();
        assert!(ok, "git init 失败: {err}");
        for (k, v) in [("user.email", "t@example.com"), ("user.name", "T")] {
            run_git(&root, None, &["config", k, v], None).unwrap();
        }

        // 未跟踪文件 → status
        std::fs::write(root.join("a.txt"), "hello").unwrap();
        let (_, st) = op_status(&root, None).unwrap();
        let items = st["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["path"], json!("a.txt"));
        assert_eq!(items[0]["untracked"], json!(true));

        // add + commit
        let (_, _) = op_stage(&root, None, "add", &[]).unwrap();
        let (_, cm) = op_commit(&root, None, "first", false).unwrap();
        assert_eq!(cm["hash"].as_str().unwrap().len(), 40);
        // 提交后 dirty 归零
        let (_, rp) = op_repo(&root, None).unwrap();
        assert_eq!(rp["dirty"], json!(0));
        assert_eq!(rp["head"]["subject"], json!("first"));

        // log
        let (_, lg) = op_log(&root, None, None, 10, 0).unwrap();
        assert_eq!(lg["items"].as_array().unwrap().len(), 1);
        assert_eq!(lg["items"][0]["subject"], json!("first"));

        // 分支：create 后 current 切换
        let (_, _) = op_branch(&root, None, "create", "dev", None, false).unwrap();
        let (_, br) = op_branches(&root, None).unwrap();
        assert_eq!(br["current"], json!("dev"));
        assert_eq!(br["local"].as_array().unwrap().len(), 2);

        // 修改 → worktree M + diff 内容
        std::fs::write(root.join("a.txt"), "hello2").unwrap();
        let (_, st2) = op_status(&root, None).unwrap();
        assert_eq!(st2["items"][0]["worktree"], json!("M"));
        let (_, df) = op_diff(&root, None, Some("a.txt"), None, false).unwrap();
        assert!(df["diff"].as_str().unwrap().contains("hello2"));

        // stash save → list → pop 恢复
        let (_, _) = op_stash(&root, None, "save", None, Some("wip")).unwrap();
        let (_, sl) = op_stash(&root, None, "list", None, None).unwrap();
        assert_eq!(sl["items"].as_array().unwrap().len(), 1);
        let (_, _) = op_stash(&root, None, "pop", Some(0), None).unwrap();
        let (_, st3) = op_status(&root, None).unwrap();
        assert_eq!(st3["items"].as_array().unwrap().len(), 1);

        // amend：暂存后并入上一次提交，提交数不变且 hash 改变
        let (_, _) = op_stage(&root, None, "add", &[]).unwrap();
        let (_, cm2) = op_commit(&root, None, "first-amended", true).unwrap();
        assert_ne!(cm2["hash"], cm["hash"]);
        let (_, lg2) = op_log(&root, None, None, 10, 0).unwrap();
        assert_eq!(lg2["items"].as_array().unwrap().len(), 1);
        assert_eq!(lg2["items"][0]["subject"], json!("first-amended"));
        let (_, st4) = op_status(&root, None).unwrap();
        assert!(st4["items"].as_array().unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// porcelain 重命名行取新路径；非仓库目录 op_repo 报错而非 panic。
    #[test]
    fn git_edge_cases() {
        if run_git(Path::new("/tmp"), None, &["--version"], None).is_err() {
            eprintln!("git 不可用，跳过");
            return;
        }
        let dir = std::env::temp_dir().join(format!("zap-git-edge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        run_git(&root, None, &["init"], None).unwrap();
        for (k, v) in [("user.email", "t@example.com"), ("user.name", "T")] {
            run_git(&root, None, &["config", k, v], None).unwrap();
        }
        std::fs::write(root.join("old.txt"), "content-content-content").unwrap();
        op_stage(&root, None, "add", &[]).unwrap();
        op_commit(&root, None, "base", false).unwrap();
        run_git(&root, None, &["mv", "old.txt", "new.txt"], None).unwrap();
        let (_, st) = op_status(&root, None).unwrap();
        assert_eq!(st["items"][0]["path"], json!("new.txt"));

        // 非仓库目录：明确报错
        let plain = std::env::temp_dir().join(format!("zap-git-plain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&plain);
        std::fs::create_dir_all(&plain).unwrap();
        let plain = plain.canonicalize().unwrap();
        assert!(op_repo(&plain, None).is_err());
        let _ = std::fs::remove_dir_all(&plain);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 子模块条目始终可见：仅内部脏标记 subDirtyOnly、暂存/提交给可读提示；指针变化后可正常提交。
    #[test]
    fn git_submodule_status_flags() {
        if run_git(Path::new("/tmp"), None, &["--version"], None).is_err() {
            eprintln!("git 不可用，跳过");
            return;
        }
        let base = std::env::temp_dir().join(format!("zap-git-sub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        // 子仓库必须是父仓库的子目录（嵌入仓库 → gitlink）
        std::fs::create_dir_all(base.join("root/sub")).unwrap();
        let sub = base.join("root/sub").canonicalize().unwrap();
        run_git(&sub, None, &["init"], None).unwrap();
        for (k, v) in [("user.email", "t@example.com"), ("user.name", "T")] {
            run_git(&sub, None, &["config", k, v], None).unwrap();
        }
        std::fs::write(sub.join("a.txt"), "one").unwrap();
        op_stage(&sub, None, "add", &[]).unwrap();
        op_commit(&sub, None, "sub base", false).unwrap();

        let root = base.join("root").canonicalize().unwrap();
        run_git(&root, None, &["init"], None).unwrap();
        for (k, v) in [("user.email", "t@example.com"), ("user.name", "T")] {
            run_git(&root, None, &["config", k, v], None).unwrap();
        }
        // 含 .git 的目录需显式路径才记为 gitlink（160000）；`add -A .` 会跳过嵌入仓库
        op_stage(&root, None, "add", &["sub".to_string()]).unwrap();
        op_commit(&root, None, "root base", false).unwrap();

        // 子模块内部脏（修改 + 未跟踪）而 gitlink 未变 → 仍可见，标记 subDirtyOnly
        std::fs::write(sub.join("a.txt"), "two").unwrap();
        std::fs::write(sub.join("b.txt"), "untracked").unwrap();
        let (_, st) = op_status(&root, None).unwrap();
        assert_eq!(st["items"].as_array().unwrap().len(), 1);
        assert_eq!(st["items"][0]["path"], json!("sub"));
        assert_eq!(st["items"][0]["submodule"], json!(true));
        assert_eq!(st["items"][0]["subDirtyOnly"], json!(true));

        // 暂存仅内部脏的子模块：git add 静默无效果 → 返回 nothingStaged 提示
        let (label, d) = op_stage(&root, None, "add", &["sub".to_string()]).unwrap();
        assert_eq!(d["nothingStaged"], json!(true));
        assert!(label.contains("子模块"), "label={label}");

        // 无暂存内容：提交报可读错误并提及子模块
        let err = op_commit(&root, None, "nothing", false).unwrap_err();
        assert!(err.contains("子模块"), "err={err}");

        // 子模块内新提交使 gitlink 变化 → subDirtyOnly 变 false，可暂存并提交
        op_stage(&sub, None, "add", &[]).unwrap();
        op_commit(&sub, None, "sub more", false).unwrap();
        let (_, st2) = op_status(&root, None).unwrap();
        assert_eq!(st2["items"][0]["path"], json!("sub"));
        assert_eq!(st2["items"][0]["submodule"], json!(true));
        assert_eq!(st2["items"][0]["subDirtyOnly"], json!(false));
        let (_, d2) = op_stage(&root, None, "add", &["sub".to_string()]).unwrap();
        assert!(d2.get("nothingStaged").is_none());
        op_commit(&root, None, "bump sub", false).unwrap();
        let (_, st3) = op_status(&root, None).unwrap();
        assert!(st3["items"].as_array().unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    /// SSH 密钥 → GIT_SSH_COMMAND 组装：名称白名单、私钥存在性、特殊值放行。
    #[test]
    fn git_ssh_command_from_home_rules() {
        let base = std::env::temp_dir().join(format!("zap-git-ssh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join(".ssh")).unwrap();
        std::fs::write(base.join(".ssh/zap_mykey"), "fake-private").unwrap();

        // 已存在的具名密钥 → 注入 -i 与防挂起/防中间人参数
        let c = ssh_command_from_home(&base, "mykey").unwrap();
        assert!(c.starts_with("ssh -i '"), "{c}");
        assert!(c.contains("zap_mykey") && c.contains("IdentitiesOnly=yes"));
        assert!(c.contains("BatchMode=yes") && c.contains("StrictHostKeyChecking=accept-new"));

        // 不存在的密钥 → 可读报错；非法名称 → 拒绝
        assert!(
            ssh_command_from_home(&base, "nosuch")
                .unwrap_err()
                .contains("不存在")
        );
        assert!(ssh_command_from_home(&base, "a b").is_err());
        assert!(ssh_command_from_home(&base, "-rf").is_err());
        assert!(ssh_command_from_home(&base, &"k".repeat(65)).is_err());

        // 空 / default → 不注入（走 ssh 默认身份）
        assert!(ssh_command_for(None, None).unwrap().is_none());
        assert!(ssh_command_for(None, Some("")).unwrap().is_none());
        assert!(ssh_command_for(None, Some(" default ")).unwrap().is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 远程 CRUD + zap.ssh.* 密钥绑定 + 签名开关 + 提交身份，全部落在仓库本地 config。
    #[test]
    fn git_remote_crud_keys_sign() {
        if run_git(Path::new("/tmp"), None, &["--version"], None).is_err() {
            eprintln!("git 不可用，跳过");
            return;
        }
        let base = std::env::temp_dir().join(format!("zap-git-remote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        run_git(&base, None, &["init"], None).unwrap();
        for (k, v) in [("user.email", "t@example.com"), ("user.name", "T")] {
            run_git(&base, None, &["config", k, v], None).unwrap();
        }

        // 初始：无远程、无绑定
        let (_, d) = op_remote(&base, None, "list", None, None, None, None, false).unwrap();
        assert!(d["remotes"].as_array().unwrap().is_empty());
        assert_eq!(d["default_key"], json!(""));

        // 非法名称 / URL 拒绝；保留名拒绝
        assert!(
            op_remote(
                &base,
                None,
                "add",
                Some("-bad"),
                Some("https://x/y.git"),
                None,
                None,
                false
            )
            .is_err()
        );
        assert!(
            op_remote(
                &base,
                None,
                "add",
                Some("key"),
                Some("https://x/y.git"),
                None,
                None,
                false
            )
            .is_err()
        );
        assert!(
            op_remote(
                &base,
                None,
                "add",
                Some("r1"),
                Some("file:///etc"),
                None,
                None,
                false
            )
            .is_err()
        );
        assert!(
            op_remote(
                &base,
                None,
                "add",
                Some("r1"),
                Some("ssh://git@h/../../x"),
                None,
                None,
                false
            )
            .is_err()
        );

        // 添加（scp 风格地址）+ 单远程绑定不存在的密钥 → 报错且不写 config
        op_remote(
            &base,
            None,
            "add",
            Some("origin"),
            Some("git@github.com:u/r.git"),
            None,
            None,
            false,
        )
        .unwrap();
        assert!(
            op_remote(
                &base,
                None,
                "set_key",
                Some("origin"),
                None,
                Some("nosuch"),
                None,
                false
            )
            .unwrap_err()
            .contains("不存在")
        );

        // default 绑定 → list 与 repo 均可见；随后清除
        op_remote(
            &base,
            None,
            "set_key",
            Some("origin"),
            None,
            Some("default"),
            None,
            false,
        )
        .unwrap();
        let (_, d) = op_remote(&base, None, "list", None, None, None, None, false).unwrap();
        assert_eq!(d["remotes"][0]["name"], json!("origin"));
        assert_eq!(d["remotes"][0]["ssh_key"], json!("default"));
        op_remote(
            &base,
            None,
            "set_key",
            Some("origin"),
            None,
            Some(""),
            None,
            false,
        )
        .unwrap();
        let (_, d) = op_remote(&base, None, "list", None, None, None, None, false).unwrap();
        assert_eq!(d["remotes"][0]["ssh_key"], json!(""));

        // 仓库默认密钥 + op_repo 透出
        op_remote(
            &base,
            None,
            "set_key",
            None,
            None,
            Some("default"),
            None,
            false,
        )
        .unwrap();
        let (_, rp) = op_repo(&base, None).unwrap();
        assert_eq!(rp["default_key"], json!("default"));
        assert_eq!(rp["sign"]["enabled"], json!(false));

        // set_url / remove
        op_remote(
            &base,
            None,
            "set_url",
            Some("origin"),
            Some("https://h/u/r.git"),
            None,
            None,
            false,
        )
        .unwrap();
        let (_, d) = op_remote(&base, None, "list", None, None, None, None, false).unwrap();
        assert_eq!(d["remotes"][0]["url"], json!("https://h/u/r.git"));
        op_remote(
            &base,
            None,
            "remove",
            Some("origin"),
            None,
            None,
            None,
            false,
        )
        .unwrap();
        let (_, d) = op_remote(&base, None, "list", None, None, None, None, false).unwrap();
        assert!(d["remotes"].as_array().unwrap().is_empty());

        // 签名：密钥公钥缺失 → 报错；关闭 → gpgsign=false
        assert!(
            op_remote(
                &base,
                None,
                "set_sign",
                None,
                None,
                Some("nosuch"),
                None,
                false
            )
            .is_err()
        );
        let (label, _) =
            op_remote(&base, None, "set_sign", None, None, Some(""), None, false).unwrap();
        assert!(label.contains("关闭"));
        let (ok, v, _) =
            run_git(&base, None, &["config", "--get", "commit.gpgsign"], None).unwrap();
        assert!(ok && v.trim() == "false");

        // 提交身份：写本地 → op_repo identity.local 可见；缺字段 / 邮箱非法 → 报错
        let (label, _) = op_remote(
            &base,
            None,
            "set_identity",
            Some("Zap"),
            None,
            None,
            Some("zap@example.com"),
            true,
        )
        .unwrap();
        assert!(label.contains("Zap"));
        let (_, rp) = op_repo(&base, None).unwrap();
        assert_eq!(rp["identity"]["local"]["name"], json!("Zap"));
        assert_eq!(rp["identity"]["local"]["email"], json!("zap@example.com"));
        assert!(
            op_remote(
                &base,
                None,
                "set_identity",
                Some("Zap"),
                None,
                None,
                None,
                true
            )
            .is_err()
        );
        assert!(
            op_remote(
                &base,
                None,
                "set_identity",
                Some("Zap"),
                None,
                None,
                Some("bad-email"),
                true,
            )
            .is_err()
        );

        // 回退全局：本地配置被清除，全局不受影响
        let (label, _) =
            op_remote(&base, None, "set_identity", None, None, None, None, false).unwrap();
        assert!(label.contains("全局"));
        let (_, rp) = op_repo(&base, None).unwrap();
        assert_eq!(rp["identity"]["local"]["name"], json!(""));
        assert_eq!(rp["identity"]["local"]["email"], json!(""));

        let _ = std::fs::remove_dir_all(&base);
    }
}
