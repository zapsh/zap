// SPDX-License-Identifier: AGPL-3.0-only
//! 应用商店 **catalog** 发布物：把「git 仓库里的一堆目录」变成「可校验、可签名、可离线分发」的索引。
//!
//! 本模块**只做数据模型与纯计算**（摘要 / 校验 / 验签 / 渲染 JSON），不碰文件系统：
//! 产出端在 `zapctl catalog`，消费端在 zapd（列商店）与 zapexec（装包前校验），三处共用同一份
//! 定义，避免「发布方和校验方各写一套规则」导致摘要对不上。
//!
//! 为什么要在 git 之外加一层索引（现状痛点，按严重度）：
//! - 商店脚本以 **root** 执行，而全链路没有任何完整性校验（无 sha256、无签名）：
//!   上游仓库被入侵、一次误 push、或传输被中间人，直接等于全网面板 root RCE。
//! - 版本粒度错位：`repos.yaml` 记的是整仓 commit，包自身没有版本，单包回滚只能整仓回退。
//! - 运行时同步强依赖宿主 `git` 与到 GitHub 的网络；而二进制包早有 `ZAP_PKG_MIRROR`
//!   三源（国内 / Cloudflare / `file://` 离线目录）方案，元数据却没有对应通道。
//! - 体量本不是问题：内置源工作树只有 616 KB（21 包 / 71 文件），光 `.git` 就占 2.2 MB。
//!
//! 三条关键约定：
//! 1. **不可变单元 = 包目录**（`<category>/<name>/**`）。`app.yaml` 的 `version` 是数组，
//!    多版本共用同一份脚本树（php 的 install.sh 自己按 `$VERSION` 分支），因此按包打包，
//!    不按 `pkg@version` 拆——那样会把一份脚本切成 N 份互相矛盾的碎片。
//! 2. **摘要与打包方式无关**：`digest` 由逐文件 sha256 推导，`mode` 只保留可执行位
//!    （644 / 755）。同一份内容在 git 工作树、tar.gz 与内存里算出的摘要一致，
//!    所以可以先拿它校验现有 git 源（不改分发方式就有篡改检测），再平滑切到 blob。
//! 3. **`index.json` 是唯一的签名对象**：blob 通过索引内的 `blob_sha256` 传递信任，
//!    验签成本 O(1)，不必逐文件签。

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// 索引 schema 版本。面板只接受等于本常量的索引：老面板吃到新格式应当明确拒绝，
/// 而不是静默按自己的理解渲染出一份错的商店。
pub const SCHEMA: u32 = 1;
/// 索引文件名（catalog 目录根下）。
pub const INDEX_FILE: &str = "index.json";
/// 分离签名文件名（内容 = 对 [`INDEX_FILE`] 原始字节的 Ed25519 签名，hex 文本）。
pub const SIG_FILE: &str = "index.json.sig";
/// 公钥集文件名（第三方源自签时随目录发布；内置源用编译期 pin 的发布公钥）。
pub const KEYS_FILE: &str = "keys.json";
/// blob 目录名。
pub const BLOB_DIR: &str = "blobs";

/// 商店包分类，与面板扫盘约定（zapd 的 `scan_source_dir`）保持一致。
/// 新增分类只改这一处，扫盘与打包不会再各写一份而漂移。
pub const CATEGORIES: [&str; 7] = [
    "infra",
    "application",
    "webapps",
    "database",
    "library",
    "plugins",
    "tools",
];

/// 包内单个文件。路径相对包目录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    /// 内容 sha256（64 位小写 hex）
    pub sha256: String,
    pub size: u64,
    /// 归一化权限（见 [`exec_mode`]）。git 只跟踪可执行位，归一化后工作树与 tar 摘要才一致。
    pub mode: u32,
}

/// 一个包（= 一棵不可变的目录树）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Package {
    /// `<category>/<name>`，与面板既有 `pkg_path` 完全同义
    pub pkg_path: String,
    pub category: String,
    pub title: String,
    pub description: String,
    /// `app.yaml` 的 `version` 展开后的全部可安装版本（首个为默认）
    pub versions: Vec<String>,
    /// `app.yaml` 原文转 JSON：商店列表与安装表单不必下载 blob 即可渲染，
    /// 「按需拉包」只落在真正的脚本上。
    pub app_yaml: Value,
    /// 内容摘要（由 `files` 推导，见 [`tree_digest`]）
    pub digest: String,
    /// blob 相对路径（[`blob_object`]）
    pub blob: String,
    pub blob_sha256: String,
    pub blob_size: u64,
    /// 逐文件清单：既是 blob 的内容凭据，也是校验 git 工作树的依据
    pub files: Vec<FileEntry>,
    /// 最低面板版本：包结构有不兼容变更时据此提示「请先升级面板」，而不是装到一半失败
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_zap: Option<String>,
    /// 包内容最后更新时间（包内文件 mtime 最大值；无则 0）
    #[serde(default)]
    pub updated_at: i64,
}

/// catalog 索引（签名对象）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Index {
    pub schema: u32,
    /// 源 id（沿用 `repos.yaml` 的 `id` 语义；catalog 形态下不再有 git 含义）
    pub repo: String,
    pub generated_at: i64,
    /// 产出工具与版本（排障用：这份索引是哪个 zapctl 建的）
    pub generator: String,
    pub packages: Vec<Package>,
}

/// 公钥集里的一条。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyEntry {
    pub id: String,
    /// 目前只有 `ed25519`
    pub algo: String,
    /// 原始 32 字节公钥，hex 小写
    pub public: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeysFile {
    pub keys: Vec<KeyEntry>,
}

/// 内容 sha256（小写 hex）。
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

/// 权限归一化：只认「有没有可执行位」。
///
/// git 索引里只有 x 位、tar 里是完整 mode，若不归一化，同一份内容在
/// 作者工作树 / CI 克隆 / tar 包三处会算出三个摘要。
pub fn exec_mode(mode: u32) -> u32 {
    if mode & 0o111 != 0 { 755 } else { 644 }
}

/// 把索引里给人看的 644/755 换成真正的 POSIX 权限位（0o644/0o755）。
///
/// 索引存十进制 644 是为了肉眼可读；写 tar / chmod 时必须用位值，
/// 否则 755 会被当成 0o1363，解出来属主连读权限都没有。
pub fn mode_bits(display: u32) -> u32 {
    let (mut acc, mut m) = (0u32, display);
    // 个位是 others、十位 group、百位 owner：低位要先取、移位递增
    for shift in [0, 3, 6] {
        acc |= (m % 10) << shift;
        m /= 10;
    }
    acc
}

/// 逐文件摘要推导树摘要，形如 `sha256:<hex>`。
///
/// 与输入顺序无关（内部按 path 排序）、与 tar 的 uid/mtime 等元数据无关。
pub fn tree_digest(files: &[FileEntry]) -> String {
    let mut ordered: Vec<&FileEntry> = files.iter().collect();
    ordered.sort_by(|a, b| a.path.cmp(&b.path));
    let mut buf = Vec::new();
    for f in ordered {
        buf.extend_from_slice(f.path.as_bytes());
        buf.push(b'\t');
        buf.extend_from_slice(f.sha256.as_bytes());
        buf.push(b'\t');
        buf.extend_from_slice(f.mode.to_string().as_bytes());
        buf.push(b'\n');
    }
    format!("sha256:{}", sha256_hex(&buf))
}

/// blob 落盘相对路径，按摘要前两字符分片（单目录堆上万文件会拖慢目录操作）。
pub fn blob_object(digest: &str) -> String {
    let h = digest.strip_prefix("sha256:").unwrap_or(digest);
    let shard = h.get(..2).unwrap_or("00");
    format!("{BLOB_DIR}/{shard}/{h}.tar.gz")
}

/// 相对路径安全性：拒绝绝对路径、空段、`.` / `..`、反斜杠与 NUL。
///
/// 索引里的路径最终会被解包到磁盘上，这里是唯一一道闸。
pub fn is_safe_rel(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.contains('\\')
        && !rel.contains('\0')
        && rel
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
}

/// 64 位小写 hex（sha256 文本形态）。大写也是合法 hex，但会让「同一摘要两种写法」
/// 变成两种摘要，因此这里强制小写。
pub fn is_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// 整棵商店树的内容摘要：对每个普通文件记「相对路径 + 权限位 + sha256」，排序后归约。
///
/// 与打包形态无关：同一份内容在 git 工作树、GitHub tarball、镜像自打包、手工上传里
/// 算出的摘要一致（实测 codeload / api tarball / archive 三种字节不同、摘要相同），
/// 因此它是跨下载通道的唯一校验锚——字节 sha256 只能绑死单一 URL 形态，做不了这件事。
///
/// 本模块其余部分不碰文件系统；这里破例是因为「算整树摘要」在 zapexec（换入前校验）、
/// zapctl（CI 产出 digest）两处都要用，各写一份必然漂移。
pub fn store_digest(root: &Path) -> Result<String, String> {
    let mut lines: Vec<String> = Vec::new();
    collect_digest_lines(root, root, &mut lines)?;
    lines.sort();
    let mut buf = String::new();
    for line in &lines {
        buf.push_str(line);
        buf.push('\n');
    }
    Ok(sha256_hex(buf.as_bytes()))
}

fn collect_digest_lines(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("读取目录失败 {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("遍历目录失败 {}: {e}", dir.display()))?;
        let path = entry.path();
        let ft = entry
            .file_type()
            .map_err(|e| format!("读取文件类型失败 {}: {e}", path.display()))?;
        if ft.is_dir() {
            collect_digest_lines(base, &path, out)?;
        } else if ft.is_file() {
            let rel = path
                .strip_prefix(base)
                .map_err(|e| format!("路径越界 {}: {e}", path.display()))?
                .to_string_lossy()
                .replace('\\', "/");
            if !is_safe_rel(&rel) {
                return Err(format!("商店树含非法路径: {rel}"));
            }
            let data = std::fs::read(&path)
                .map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?;
            let mode = std::fs::metadata(&path)
                .map_err(|e| format!("读取元数据失败 {}: {e}", path.display()))?
                .permissions()
                .mode();
            out.push(format!("{rel}\t{}\t{}", sha256_hex(&data), exec_mode(mode)));
        } else {
            // 符号链接 / 设备文件等一律拒绝：商店脚本以 root 执行，树里不该有这类东西
            return Err(format!(
                "商店树含不支持的文件类型（符号链接等）: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

/// 商店树里的包数量：`<category>/<name>/app.yaml` 存在即计一个包（不解析内容，
/// 解析校验在换入前单独做，这里只用于状态展示）。
pub fn store_package_count(root: &Path) -> usize {
    let mut n = 0;
    let Ok(cats) = std::fs::read_dir(root) else {
        return 0;
    };
    for cat in cats.flatten() {
        if !cat.path().is_dir() {
            continue;
        }
        let Ok(pkgs) = std::fs::read_dir(cat.path()) else {
            continue;
        };
        for pkg in pkgs.flatten() {
            if pkg.path().join("app.yaml").is_file() {
                n += 1;
            }
        }
    }
    n
}

impl Index {
    /// 签名字节（唯一权威写法）：落盘必须逐字节等于本返回值——不加尾换行、不经过
    /// 任何格式化工具，否则验签必失败。写索引与签名方都走这里。
    pub fn canonical(&self) -> Vec<u8> {
        // serde_json 对结构体按字段声明顺序输出，pretty 只影响缩进，结果稳定
        serde_json::to_vec_pretty(self).unwrap_or_default()
    }

    pub fn parse(bytes: &[u8]) -> Result<Index, String> {
        serde_json::from_slice(bytes).map_err(|e| format!("解析 index.json 失败: {e}"))
    }

    /// 首个问题（要全量列表时用 [`problems`]）。
    pub fn validate(&self) -> Result<(), String> {
        let p = self.problems();
        match p.is_empty() {
            true => Ok(()),
            false => Err(p[0].clone()),
        }
    }

    /// 自洽性检查：schema、路径安全、摘要一致、blob 路径一致、无重复包。
    ///
    /// 只查「索引自身是否自相矛盾」；blob 是否真存在、内容是否真一致由消费端做
    /// （zap-proto 不碰文件系统，才能被三端共用并单测）。
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.schema != SCHEMA {
            out.push(format!(
                "索引 schema={} 与本面板支持的 schema={SCHEMA} 不匹配，请升级面板",
                self.schema
            ));
        }
        if self.repo.is_empty() || !is_safe_rel(&self.repo) {
            out.push(format!("源 id 非法: {:?}", self.repo));
        }
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for p in &self.packages {
            if !seen.insert(p.pkg_path.as_str()) {
                out.push(format!("重复的包: {}", p.pkg_path));
            }
            out.extend(p.problems());
        }
        if self.packages.is_empty() {
            out.push("索引里没有任何包（源目录为空？）".into());
        }
        out
    }

    pub fn find(&self, pkg_path: &str) -> Option<&Package> {
        self.packages.iter().find(|p| p.pkg_path == pkg_path)
    }
}

impl Package {
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut parts = self.pkg_path.splitn(2, '/');
        let cat = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        if parts.next().is_some() || name.is_empty() || !CATEGORIES.contains(&cat) {
            out.push(format!(
                "包路径非法（应为 <category>/<name>）: {}",
                self.pkg_path
            ));
        }
        if self.files.is_empty() {
            out.push(format!("{}: 文件清单为空", self.pkg_path));
        }
        if self.digest != tree_digest(&self.files) {
            out.push(format!("{}: digest 与文件清单不一致", self.pkg_path));
        }
        if self.blob != blob_object(&self.digest) {
            out.push(format!(
                "{}: blob 路径 {} 与摘要推导出的路径不符",
                self.pkg_path, self.blob
            ));
        }
        if !is_hex64(&self.blob_sha256) {
            out.push(format!("{}: blob_sha256 不是 64 位小写 hex", self.pkg_path));
        }
        if self.blob_size == 0 {
            out.push(format!("{}: blob_size 为 0", self.pkg_path));
        }
        let mut paths: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for f in &self.files {
            if !is_safe_rel(&f.path) {
                out.push(format!("{}: 文件路径不安全: {:?}", self.pkg_path, f.path));
            }
            if !paths.insert(f.path.as_str()) {
                out.push(format!("{}: 重复文件路径 {}", self.pkg_path, f.path));
            }
            if !is_hex64(&f.sha256) {
                out.push(format!(
                    "{}: {} 的 sha256 不是 64 位小写 hex",
                    self.pkg_path, f.path
                ));
            }
            if f.mode != exec_mode(f.mode) {
                out.push(format!(
                    "{}: {} 的 mode 未归一化（应为 644/755）",
                    self.pkg_path, f.path
                ));
            }
        }
        if !self.files.iter().any(|f| f.path == "app.yaml") {
            out.push(format!("{}: 缺少 app.yaml", self.pkg_path));
        }
        out
    }

    pub fn file(&self, rel: &str) -> Option<&FileEntry> {
        self.files.iter().find(|f| f.path == rel)
    }

    /// 脚本文件名（`scripts.<key>` 可覆盖缺省名，兼容 `{file: x.sh}` 写法），
    /// 与 zapexec 的 `script_file` 约定一致。
    pub fn script_name(&self, key: &str) -> Option<String> {
        let s = self.app_yaml.get("scripts")?.get(key)?;
        let name = match s {
            Value::String(name) => name.clone(),
            Value::Object(m) => m.get("file").and_then(|v| v.as_str()).map(str::to_string)?,
            _ => return None,
        };
        (!name.is_empty()).then_some(name)
    }

    pub fn has_script(&self, key: &str) -> bool {
        let fallback = match key {
            "install" => "install.sh",
            "uninstall" => "uninstall.sh",
            "upgrade" => "upgrade.sh",
            _ => return false,
        };
        let name = self
            .script_name(key)
            .unwrap_or_else(|| fallback.to_string());
        self.file(&name).is_some()
    }

    /// 渲染成商店列表用的 JSON，字段与 zapd 现有 `scan_source_dir` 输出对齐，
    /// 这样切到 catalog 时前端与接口契约不变。
    pub fn store_json(&self, repo_id: &str) -> Value {
        let y = &self.app_yaml;
        let name = y
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| {
                self.pkg_path
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_string()
            });
        let deps: Vec<String> = y
            .get("deps")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(scalar_to_string).collect())
            .unwrap_or_default();
        let dependencies = match y.get("dependencies") {
            Some(v) if !v.is_null() => v.clone(),
            _ => Value::Array(deps.iter().cloned().map(Value::String).collect()),
        };
        let pick =
            |key: &str| -> String { y.get(key).and_then(scalar_to_string).unwrap_or_default() };
        let roles = match y.get("roles") {
            Some(Value::String(s)) => vec![s.trim().to_string()],
            Some(Value::Array(a)) => a.iter().filter_map(scalar_to_string).collect(),
            _ => Vec::new(),
        };
        serde_json::json!({
            "pkg_path": self.pkg_path,
            "has_upgrade": self.has_script("upgrade"),
            "category": y.get("category").and_then(|v| v.as_str()).unwrap_or(&self.category),
            "name": name,
            "title": self.title,
            "description": self.description,
            "version": self.versions.first().cloned().unwrap_or_default(),
            "versions": self.versions,
            "version_meta": y.get("version_meta").cloned().unwrap_or(Value::Null),
            "deps": deps,
            "dependencies": dependencies,
            "actions": y.get("actions").cloned().unwrap_or_else(|| Value::Object(Default::default())),
            "options": y.get("options").cloned().unwrap_or(Value::Null),
            "allow_multiple_instances": boolish(y.get("allow_multiple_instances")),
            "default_port": y.get("default_port").cloned().unwrap_or(Value::Null),
            "scripts": y.get("scripts").cloned().unwrap_or(Value::Null),
            "roles": roles,
            "run_as": pick("run_as"),
            "scope": pick("scope"),
            "provision": y.get("provision").cloned().unwrap_or(Value::Null),
            "source": "catalog",
            "repo_id": repo_id,
            "digest": self.digest,
            "blob": self.blob,
            "min_zap": self.min_zap,
        })
    }
}

/// JSON 标量统一转字符串（版本号在 YAML 里可能是 number / bool）。
pub fn scalar_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// 兼容 `yes` / `true` / `1` 的布尔写法（app.yaml 常写作 `'yes'`）。
pub fn boolish(v: Option<&Value>) -> bool {
    let Some(v) = v else {
        return false;
    };
    match v {
        Value::Bool(b) => *b,
        Value::String(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "yes" | "true" | "1" | "on" | "y"
        ),
        Value::Number(n) => n.as_i64().map(|i| i != 0).unwrap_or(false),
        _ => false,
    }
}

/// `app.yaml` 的 version 展开成「全部可安装版本」（首个为默认）。
///
/// 与 zapd 侧 `versions_from_yaml` 同规则：数组取全部；单值取自身；
/// 映射认 `all` + `default`（少见的显式写法），default 排到最前。
pub fn versions_of(y: &Value) -> Vec<String> {
    match y.get("version") {
        Some(Value::Array(a)) => a.iter().filter_map(scalar_to_string).collect(),
        Some(Value::Object(m)) => {
            let mut all: Vec<String> = m
                .get("all")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(scalar_to_string).collect())
                .unwrap_or_default();
            if let Some(d) = m.get("default").and_then(scalar_to_string) {
                if let Some(pos) = all.iter().position(|v| *v == d) {
                    all.remove(pos);
                }
                all.insert(0, d);
            }
            all
        }
        Some(v) => scalar_to_string(v).into_iter().collect(),
        None => Vec::new(),
    }
}

/// 用公钥集验证分离签名（hex），返回命中的公钥 id。
///
/// 与 `zapd::zap::release_key` 同一套 Ed25519 约定：目录签名密钥即发行包签名密钥，
/// 不新增一次密钥仪式，也不引入第二个信任根。
pub fn verify_signature(msg: &[u8], sig_hex: &str, keys: &[KeyEntry]) -> Result<String, String> {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};

    let sig_bytes = hex::decode(sig_hex.trim()).map_err(|e| format!("签名 hex 解码失败: {e}"))?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|e| format!("签名长度非法: {e}"))?;
    let mut errs = Vec::new();
    for k in keys {
        if k.algo != "ed25519" {
            errs.push(format!("密钥 {} 算法不支持: {}", k.id, k.algo));
            continue;
        }
        let Ok(raw) = hex::decode(k.public.trim()) else {
            errs.push(format!("密钥 {} 公钥非法 hex", k.id));
            continue;
        };
        let Ok(bytes) = <[u8; 32]>::try_from(raw) else {
            errs.push(format!("密钥 {} 公钥不是 32 字节", k.id));
            continue;
        };
        match VerifyingKey::from_bytes(&bytes).map(|vk| vk.verify(msg, &sig)) {
            Ok(Ok(())) => return Ok(k.id.clone()),
            Ok(Err(e)) => errs.push(format!("密钥 {} 验签未通过: {e}", k.id)),
            Err(e) => errs.push(format!("密钥 {} 公钥非法: {e}", k.id)),
        }
    }
    Err(format!(
        "签名校验失败（候选公钥 {} 个）：{}",
        keys.len(),
        errs.join("；")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn f(path: &str, content: &str, mode: u32) -> FileEntry {
        let data = content.as_bytes();
        FileEntry {
            path: path.into(),
            sha256: sha256_hex(data),
            size: data.len() as u64,
            mode: exec_mode(mode),
        }
    }

    fn pkg(files: Vec<FileEntry>) -> Package {
        let digest = tree_digest(&files);
        let blob = blob_object(&digest);
        Package {
            pkg_path: "application/demo".into(),
            category: "application".into(),
            title: "Demo".into(),
            description: "d".into(),
            versions: vec!["1.0".into()],
            app_yaml: json!({"name": "demo", "version": ["1.0"], "scripts": {"upgrade": "up.sh"}}),
            blob_sha256: sha256_hex(b"blob"),
            blob_size: 4,
            blob,
            digest,
            files,
            min_zap: None,
            updated_at: 0,
        }
    }

    fn index(packages: Vec<Package>) -> Index {
        Index {
            schema: SCHEMA,
            repo: "appstore".into(),
            generated_at: 1,
            generator: "test".into(),
            packages,
        }
    }

    /// 重算摘要与 blob 路径（模拟篡改后攻击者试图自洽，或作者改动后重建）
    fn reseat(mut p: Package) -> Package {
        p.digest = tree_digest(&p.files);
        p.blob = blob_object(&p.digest);
        p
    }

    #[test]
    fn digest_ignores_order_and_only_tracks_exec_bit() {
        // 展示值（索引里的 644/755）与真实权限位必须能互相换算，否则 tar 头是坏的
        assert_eq!(mode_bits(644), 0o644);
        assert_eq!(mode_bits(755), 0o755);
        assert_eq!(mode_bits(exec_mode(0o600)), 0o644);
        assert_eq!(mode_bits(exec_mode(0o700)), 0o755);

        let a = pkg(vec![
            f("app.yaml", "name: demo", 0o644),
            f("install.sh", "echo 1", 0o755),
        ]);
        let b = pkg(vec![
            f("install.sh", "echo 1", 0o700),
            f("app.yaml", "name: demo", 0o600),
        ]);
        // 顺序不同、具体权限不同（0700 vs 0755）→ 摘要一致
        assert_eq!(a.digest, b.digest, "{} vs {}", a.digest, b.digest);

        // 内容改一个字节 → 摘要必须变
        let c = pkg(vec![
            f("app.yaml", "name: demo", 0o644),
            f("install.sh", "echo 2", 0o755),
        ]);
        assert_ne!(a.digest, c.digest);
        // 多塞一个文件（哪怕是空的）也算不同内容 —— 这是「装后门」的最小改动
        let d = pkg(vec![
            f("app.yaml", "name: demo", 0o644),
            f("install.sh", "echo 1", 0o755),
            f("evil.sh", "", 0o644),
        ]);
        assert_ne!(a.digest, d.digest);
    }

    #[test]
    fn blob_object_is_sharded_and_stable() {
        let digest = "sha256:9f2c1a000000000000000000000000000000000000000000000000000000abcd";
        assert_eq!(
            blob_object(digest),
            "blobs/9f/9f2c1a000000000000000000000000000000000000000000000000000000abcd.tar.gz"
        );
        // 传裸 hex 也应得到同一路径（容忍调用方省掉前缀）
        assert_eq!(blob_object(&digest[7..]), blob_object(digest));
    }

    #[test]
    fn validate_catches_self_contradictions() {
        let good = pkg(vec![
            f("app.yaml", "name: demo", 0o644),
            f("install.sh", "echo", 0o755),
        ]);
        assert_eq!(
            good.problems(),
            Vec::<String>::new(),
            "{:?}",
            good.problems()
        );

        // 1) 文件被改过但 digest 没重算
        let mut tampered = good.clone();
        tampered.files.push(f("evil.sh", "rm -rf /", 0o755));
        assert!(
            tampered
                .problems()
                .iter()
                .any(|e| e.contains("digest 与文件清单不一致")),
            "{:?}",
            tampered.problems()
        );

        // 2) 路径穿越（攻击者连 digest 一起重算，想蒙混过关）
        let escape = reseat(pkg(vec![
            f("app.yaml", "name: demo", 0o644),
            f("../escape.sh", "x", 0o755),
        ]));
        assert!(
            escape.problems().iter().any(|e| e.contains("路径不安全")),
            "{:?}",
            escape.problems()
        );

        // 3) 未知分类
        let mut weird = pkg(vec![f("app.yaml", "name: demo", 0o644)]);
        weird.pkg_path = "malware/demo".into();
        weird.category = "malware".into();
        weird = reseat(weird);
        assert!(
            weird.problems().iter().any(|e| e.contains("包路径非法")),
            "{:?}",
            weird.problems()
        );

        // 4) 缺 app.yaml
        let no_yaml = reseat(pkg(vec![f("install.sh", "x", 0o755)]));
        assert!(
            no_yaml
                .problems()
                .iter()
                .any(|e| e.contains("缺少 app.yaml")),
            "{:?}",
            no_yaml.problems()
        );

        // 5) mode 未归一化（手写的 0o600 会让工作树与 tar 摘要对不上）
        let mut raw_mode = good.clone();
        raw_mode.files[0].mode = 0o600;
        raw_mode = reseat(raw_mode);
        assert!(
            raw_mode
                .problems()
                .iter()
                .any(|e| e.contains("mode 未归一化")),
            "{:?}",
            raw_mode.problems()
        );

        // 6) 顶层：schema 不匹配 / 重复包 / 空索引
        let mut bad_schema = index(vec![good.clone()]);
        bad_schema.schema = SCHEMA + 1;
        assert!(bad_schema.validate().unwrap_err().contains("schema"));
        let dup = index(vec![good.clone(), good]);
        assert!(dup.problems().iter().any(|e| e.contains("重复的包")));
        assert!(index(vec![]).validate().is_err());
    }

    #[test]
    fn canonical_is_byte_stable_and_round_trips() {
        let idx = index(vec![pkg(vec![
            f("app.yaml", "name: demo", 0o644),
            f("install.sh", "echo", 0o755),
        ])]);
        let bytes = idx.canonical();
        // 签名对象就是落盘字节：解析后再 canonical 必须逐字节相同，否则验签会飘
        let again = Index::parse(&bytes).unwrap();
        assert_eq!(bytes, again.canonical());
        assert_eq!(again.validate(), Ok(()));
        // pretty（带缩进），便于人工 diff 两份索引
        assert!(bytes.windows(2).any(|w| w == b"\n "));
    }

    #[test]
    fn store_json_matches_panel_scan_shape() {
        let p = pkg(vec![
            f("app.yaml", "x", 0o644),
            f("install.sh", "x", 0o755),
            f("uninstall.sh", "x", 0o755),
            f("up.sh", "x", 0o755),
        ]);
        let v = p.store_json("appstore");
        for key in [
            "pkg_path",
            "has_upgrade",
            "category",
            "name",
            "title",
            "description",
            "version",
            "versions",
            "version_meta",
            "deps",
            "dependencies",
            "actions",
            "options",
            "allow_multiple_instances",
            "default_port",
            "scripts",
            "roles",
            "run_as",
            "scope",
            "provision",
            "source",
            "repo_id",
            "digest",
            "blob",
            "min_zap",
        ] {
            assert!(v.get(key).is_some(), "store_json 缺字段 {key}");
        }
        assert_eq!(v["source"], "catalog");
        assert_eq!(v["repo_id"], "appstore");
        assert_eq!(v["name"], "demo");
        // scripts.upgrade 覆盖了缺省文件名 → has_upgrade 认 up.sh
        assert_eq!(v["has_upgrade"], true);

        // 没有 upgrade 脚本时不得谎报可升级（前端据此决定走 uninstall→install 兜底）
        let no_up = pkg(vec![f("app.yaml", "x", 0o644), f("install.sh", "x", 0o755)]);
        let v = no_up.store_json("appstore");
        assert_eq!(v["has_upgrade"], false);
        assert_eq!(v["versions"], json!(["1.0"]));
        assert_eq!(v["version"], "1.0");
        // app.yaml 里没写 dependencies 时，deps 数组要展开成列表（沿用扫盘行为）
        assert_eq!(v["dependencies"], json!([]));
    }

    #[test]
    fn versions_and_boolish_handle_yaml_quirks() {
        assert_eq!(
            versions_of(&json!({"version": ["8.4", "8.3"]})),
            ["8.4", "8.3"]
        );
        // 版本号写成裸数字时也要得到字符串（前端按字符串比版本）
        assert_eq!(
            versions_of(&json!({"version": [8.4, "8.3"]})),
            ["8.4", "8.3"]
        );
        assert_eq!(versions_of(&json!({"version": "1.2.3"})), ["1.2.3"]);
        assert_eq!(versions_of(&json!({})), Vec::<String>::new());
        assert_eq!(
            versions_of(&json!({"version": {"default": "9.0", "all": ["8.0", "9.0"]}})),
            ["9.0", "8.0"]
        );
        assert!(boolish(Some(&json!("yes"))));
        assert!(boolish(Some(&json!(1))));
        assert!(!boolish(Some(&json!("no"))));
        assert!(!boolish(None));
    }

    #[test]
    fn rel_and_hex_guards() {
        for bad in ["", "/abs", "a/../b", "..", "./a", "a//b", "a\\b", "a\0b"] {
            assert!(!is_safe_rel(bad), "{bad} 应被拒绝");
        }
        for ok in [
            "app.yaml",
            "a/b.sh",
            "mysql-8.4.service",
            "tpl/nginx.conf.tpl",
        ] {
            assert!(is_safe_rel(ok), "{ok} 应被放行");
        }
        assert!(is_hex64(&sha256_hex(b"x")));
        assert!(!is_hex64(&sha256_hex(b"x").to_uppercase()));
        assert!(!is_hex64("00"));
    }

    #[test]
    fn signature_roundtrip_and_rejects_tamper() {
        use ed25519_dalek::{Signer, SigningKey};

        // 测试自包含：临时密钥，不绑定生产私钥，轮换密钥时不必改这里
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let pk = sk.verifying_key().to_bytes();
        let keys = vec![KeyEntry {
            id: "test".into(),
            algo: "ed25519".into(),
            public: hex::encode(pk),
            name: "单测用".into(),
        }];
        let idx = index(vec![pkg(vec![f("app.yaml", "x", 0o644)])]);
        let msg = idx.canonical();
        let sig = hex::encode(sk.sign(&msg).to_bytes());

        assert_eq!(verify_signature(&msg, &sig, &keys).unwrap(), "test");
        // 字节改了（哪怕只是多个空格）→ 验签必须失败，而不是靠内容校验兜底
        let mut other = idx.clone();
        other.generated_at += 1;
        assert!(verify_signature(&other.canonical(), &sig, &keys).is_err());
        // 空公钥集 / 非 hex 签名都要报错，不能 panic
        assert!(verify_signature(&msg, &sig, &[]).is_err());
        assert!(verify_signature(&msg, "zz", &keys).is_err());
        assert!(verify_signature(&msg, &sig[..8], &keys).is_err());
    }
}
