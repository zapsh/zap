#!/usr/bin/env bash
# ZAP release tool
#
# Examples:
#   ./release.sh 1.5.0 // bump on a new branch (default, open PR to merge)
#   ./release.sh --bump        // 不手写版本号：读 Cargo.toml 自动 +patch（1.7.10 -> 1.7.11）
#   ./release.sh --bump minor  // 自动 +minor -> 1.8.0；--bump major -> 2.0.0；--bump=patch 同 --bump
#   ./release.sh --start docs/foo  // 从最新 main 拉开发分支（纯 git，不碰版本号）
#   ./release.sh --finish ["msg"]  // 开发完：未提交改动（含新增文件）以 msg 自动提交，推送并用 gh 开 PR
#   ./release.sh --land            // PR 合并后：切回 main 同步，清理已合并分支
#   ./release.sh 1.5.0 --no-branch // bump on current branch (no new branch, no tag)
#   ./release.sh --tag           // 免写版本号：读 Cargo.toml 当前版本打 tag；该版本已打过 tag 则自动 +patch
#   ./release.sh 1.5.0 --tag    // 打 tag 后再跑 --sync
#   ./release.sh 1.5.0 --sync  // mirror GitHub Release assets to COS + Cloudflare, publish latest.txt + install scripts
#   ./release.sh 1.5.0 --sync-tag     // sync latest.txt only, no re-upload of assets
#
# Usage:
#   ./release.sh [<version>|--bump [major|minor|patch]] [--no-branch] [--tag] [--no-latest] [--sync] [--sync-tag]
#   ./release.sh --start <branch> | --finish | --land
#   <version>   semver, e.g. 1.5.1  (no leading v; the pushed tag is v<version>)
#     可省略：自动读根 Cargo.toml 的 [workspace.package].version。
#     典型场景：版本已由 PR 合入 main，直接 ./release.sh --tag / --sync / --sync-tag。
#     --tag 时若 v<当前版本> 已打过 tag，自动 +patch 发下一版（--sync/--sync-tag 只读不增）。
#
#   --bump[=level]  自动递增 [workspace.package].version，level 默认 patch。
#     版本号不用手抄，也不会漏改；与显式 <version>/省略版本号三选一，且不适用于 --sync/--sync-tag。
#
#   Default (contributor PR flow):
#     bump version -> create branch bump-version-v<ver> -> commit -> push branch
#     -> auto-open PR (title "release: v<ver>") when gh is available, else open it manually
#     (no tag; merge the PR, then run --tag on main)
#   --no-branch (repo owner):
#     bump version -> commit -> push current branch (no new branch, no tag)
#   --tag (repo owner, release):
#     bump version -> commit -> push current branch -> tag v<ver> -> push tag.
#     GitHub Actions builds & 发布 GitHub Release；镜像请随后另跑 --sync。
#   --sync (完整镜像，打 tag 后跑):
#     download GitHub Release v<ver> -> 上传包体/校验/签名到 COS(mirrors.zap.cn)
#     与 Cloudflare(mirrors.zap.sh, --aws)，并发布 latest.txt + 安装脚本。
#   --sync-tag (仅同步版本标签，打 tag 或包体已在镜像后跑):
#     只把 latest.txt 更新为 v<ver>（COS + Cloudflare），不重新下载/上传包体、
#     校验/签名/安装脚本。包体已在镜像、只想把 mirror 版本号推进到新值时用。
#   --no-latest  (deprecated, no-op) --sync / --sync-tag 总会发布 latest.txt。
#
# Env:
#   RELEASE_BRANCH  base branch to bump from / tag on (default: main)
#   BUMP_BRANCH     branch name for the default PR flow (default: bump-version-v<ver>)
#   COS_ID/COS_KEY  zaposs 凭证（COS）；AWS_* 为 Cloudflare R2(--aws)。放 ~/.bashrc。
#
#
#
# __END_USAGE__
if [ -z "${BASH_VERSION:-}" ]; then
    exec bash "$0" "$@"
fi
set -euo pipefail

RED='\033[0;31m'; GREEN='\033[0;32m'; YELLOW='\033[1;33m'; BLUE='\033[0;34m'; NC='\033[0m'
info() { printf "${BLUE}[*]${NC} %s\n" "$*"; }
ok()   { printf "${GREEN}[✓]${NC} %s\n" "$*"; }
warn() { printf "${YELLOW}[!]${NC} %s\n" "$*"; }
die()  { printf "${RED}[✗]${NC} %s\n" "$*" >&2; exit 1; }

# ── version helpers ────────────────────────────────────────
# 版本唯一来源是根 Cargo.toml 的 [workspace.package].version，各成员都是
# version.workspace = true，所以只读/只写这一处。
get_cargo_version() {
    [ -f Cargo.toml ] || return 1
    awk '
        /^\[workspace\.package\]/ { in_wp=1; next }
        in_wp && /^\[/            { in_wp=0 }
        in_wp && /^version[[:space:]]*=/ {
            gsub(/^[^"]*"|".*$/, ""); print; exit
        }
    ' Cargo.toml
}

# bump_semver <current X.Y.Z> <major|minor|patch>
bump_semver() {
    local cur="$1" level="$2" major minor patch
    case "$cur" in
        [0-9]*.[0-9]*.[0-9]*) ;;
        *) die "Cargo.toml 当前版本不是 X.Y.Z，无法自动 bump：'$cur'" ;;
    esac
    IFS=. read -r major minor patch <<<"$cur"
    # 尾部可能带 pre-release 后缀（1.8.0-rc1），自动 bump 不支持，避免算出无意义版本
    case "$patch" in
        *[!0-9]*) die "当前版本 '$cur' 含后缀，自动 bump 只支持纯 X.Y.Z，请显式传版本号" ;;
    esac
    case "$level" in
        major) echo "$((major + 1)).0.0" ;;
        minor) echo "$major.$((minor + 1)).0" ;;
        *)     echo "$major.$minor.$((patch + 1))" ;;
    esac
}

RELEASE_BRANCH="${RELEASE_BRANCH:-main}"
NO_BRANCH=0
WITH_TAG=0
NO_LATEST=0
SYNC=0
SYNC_TAG=0
BUMP_LEVEL=""
VERSION=""
CURRENT=""
DEV_ACTION=""
BRANCH_NAME=""
FINISH_MSG=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --start)
            DEV_ACTION="start"
            case "${2:-}" in
                ""|-*) die "--start 需要分支名，例：./release.sh --start docs/foo" ;;
                *) BRANCH_NAME="$2"; shift 2 ;;
            esac ;;
        --finish)
            # 可选携带提交信息：./release.sh --finish "feat: xxx"（工作区有改动时用它提交）
            DEV_ACTION="finish"
            case "${2:-}" in
                ""|-*) shift ;;
                *)     FINISH_MSG="$2"; shift 2 ;;
            esac ;;
        --land)   DEV_ACTION="land"; shift ;;
        --no-branch) NO_BRANCH=1; shift ;;
        --tag)       WITH_TAG=1; NO_BRANCH=1; shift ;;
        --no-latest) NO_LATEST=1; shift ;;
        --sync)      SYNC=1; shift ;;
        --sync-tag)  SYNC_TAG=1; shift ;;
        --bump)
            # 允许 --bump（默认 patch）/ --bump minor / --bump major
            case "${2:-}" in
                major|minor|patch) BUMP_LEVEL="$2"; shift 2 ;;
                *)                 BUMP_LEVEL="patch"; shift ;;
            esac ;;
        --bump=*)
            BUMP_LEVEL="${1#--bump=}"
            case "$BUMP_LEVEL" in
                major|minor|patch) shift ;;
                *) die "--bump 只接受 major|minor|patch（收到 '${BUMP_LEVEL}'）" ;;
            esac ;;
        -h|--help)
            sed -n '/^# Usage:/,/^# __END_USAGE__/p' "$0" | sed 's/^#* *//' | sed '/^__END_USAGE__/d'
            exit 0 ;;
        -*) die "unknown option: $1" ;;
        *)
            [ -z "$VERSION" ] || die "version already given: $VERSION"
            VERSION="$1"; shift ;;
    esac
done

# ── 开发分支工作流（--start / --finish / --land）────────────
# 纯 git 分支操作，不改版本号、不打 tag，与发布流程互斥。
if [ -n "$DEV_ACTION" ]; then
    git rev-parse --git-dir >/dev/null 2>&1 || die "不在 git 仓库内"
    case "$DEV_ACTION" in
        start)
            git check-ref-format "refs/heads/$BRANCH_NAME" \
                || die "非法分支名：'$BRANCH_NAME'（不能含 : ^ ~ ? * [ \\ 空格，不能以 .lock 结尾；建议 feat/xxx 风格）"
            git show-ref --verify --quiet "refs/heads/$BRANCH_NAME" \
                && die "分支已存在：$BRANCH_NAME（git checkout $BRANCH_NAME 直接切过去即可）"
            if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
                info "工作区不干净，未提交改动将随切换带到新分支"
            fi
            git checkout "$RELEASE_BRANCH" || die "切到 $RELEASE_BRANCH 失败"
            git pull --ff-only origin "$RELEASE_BRANCH" \
                || die "$RELEASE_BRANCH 无法快进；本地若有未推送提交，先走 --finish 开 PR"
            git checkout -b "$BRANCH_NAME" || die "创建分支失败：$BRANCH_NAME"
            ok "已创建并切换到 $BRANCH_NAME（基于最新 $RELEASE_BRANCH）"
            ;;
        finish)
            cur=$(git rev-parse --abbrev-ref HEAD)
            [ "$cur" != "$RELEASE_BRANCH" ] || die "--finish 应在开发分支上执行（当前在 $RELEASE_BRANCH）"
            # 新文件（新模块 / 新配置）默认一并提交。以前只 git add -u 会漏掉新文件，
            # PR 合并后 main 引用了不存在的模块，直接编译失败。
            untracked=$(git ls-files --others --exclude-standard)
            if [ -n "$untracked" ]; then
                git add -A
                info "已将新增文件一并提交：$(printf '%s' "$untracked" | head -3 | tr '\n' ' ')"
            fi
            # 已跟踪文件的未提交改动：自动带上（消息来自参数；缺失且有终端则交互询问）
            if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
                if [ -z "$FINISH_MSG" ] && [ -t 0 ]; then
                    printf '未提交改动的提交信息（回车放弃）: '
                    IFS= read -r FINISH_MSG || true
                fi
                [ -n "$FINISH_MSG" ] \
                    || die "有未提交改动，请带提交信息：./release.sh --finish \"feat: xxx\""
                git add -u
                git commit -q -m "$FINISH_MSG"
                ok "已提交：$FINISH_MSG"
            elif [ -n "$FINISH_MSG" ]; then
                warn "工作区干净，--finish 携带的提交信息用不上，忽略"
            fi
            ahead=$(git rev-list --count "origin/$RELEASE_BRANCH..$cur" 2>/dev/null || echo 0)
            [ "$ahead" -gt 0 ] \
                || die "当前分支相对 $RELEASE_BRANCH 没有提交（改动也未提交），无内容可推/可开 PR"
            git push -u origin "$cur" || die "push 失败"
            if command -v gh >/dev/null 2>&1 \
                && PR_URL=$(gh pr create --base "$RELEASE_BRANCH" --head "$cur" --fill 2>/dev/null); then
                ok "PR 已创建：$PR_URL"
            else
                ok "已推送 $cur，请手动开 PR 进 $RELEASE_BRANCH"
            fi
            info "PR 合并后回本分支目录跑 ./release.sh --land 收尾"
            ;;
        land)
            cur=$(git rev-parse --abbrev-ref HEAD)
            [ "$cur" != "$RELEASE_BRANCH" ] || die "--land 应在已合并的开发分支上执行（当前在 $RELEASE_BRANCH）"
            git checkout "$RELEASE_BRANCH" || die "切到 $RELEASE_BRANCH 失败"
            git pull --ff-only origin "$RELEASE_BRANCH" \
                || die "$RELEASE_BRANCH 与远端分叉；squash 合并过的分支别再 merge，把未合并的提交 cherry-pick 过来即可"
            # squash 合并后 -d 会误判"未合并"，用 gh 查 PR 状态兜底
            merged=""
            if command -v gh >/dev/null 2>&1; then
                merged=$(gh pr list --head "$cur" --state merged --json number -q '.[0].number' 2>/dev/null || true)
            fi
            if git branch -d "$cur" 2>/dev/null; then
                ok "本地分支已删除：$cur"
            elif [ -n "$merged" ]; then
                git branch -D "$cur" && ok "PR #$merged 已合并，本地分支已删除：$cur"
            else
                warn "分支 $cur 有未合并提交，保留（PR 还没合？）"
            fi
            if [ -n "$merged" ] && git ls-remote --exit-code --heads origin "$cur" >/dev/null 2>&1; then
                git push origin --delete "$cur" >/dev/null 2>&1 \
                    && ok "远端分支已删除：$cur" || warn "远端分支 $cur 删除失败（可能已被自动删除）"
            fi
            ok "$RELEASE_BRANCH 已同步最新，可 ./release.sh --start <branch> 开新任务"
            ;;
    esac
    exit 0
fi

# 常见误用：./release.sh minor --bump（level 被当成了版本号）
case "$VERSION" in
    major|minor|patch)
        die "看起来想用 --bump：正确写法是 ./release.sh --bump $VERSION" ;;
esac

# --bump：版本号从 Cargo.toml 当前值自动递增，不用手抄也不会抄错
if [ -n "$BUMP_LEVEL" ]; then
    [ -z "$VERSION" ] || die "--bump 与显式版本号二选一（已给 $VERSION）"
    if [ "$SYNC" -eq 1 ] || [ "$SYNC_TAG" -eq 1 ]; then
        die "--bump 是打版本，不能与 --sync/--sync-tag（镜像同步）同用"
    fi
    CURRENT=$(get_cargo_version) \
        || die "读不到 Cargo.toml，请在仓库根目录运行"
    [ -n "$CURRENT" ] \
        || die "读不到 [workspace.package].version（检查根 Cargo.toml）"
    VERSION=$(bump_semver "$CURRENT" "$BUMP_LEVEL")
    info "自动 bump（$BUMP_LEVEL）：$CURRENT -> $VERSION"
fi

# 既没给版本号也没 --bump：直接读 Cargo.toml 当前版本（PR 已合入 bump 后
# 在 main 上 ./release.sh --tag / --sync / --sync-tag 免抄版本号）
if [ -z "$VERSION" ]; then
    CURRENT=$(get_cargo_version) \
        || die "读不到 Cargo.toml，省略版本号时请在仓库根目录运行（或显式传版本号）"
    [ -n "$CURRENT" ] \
        || die "读不到 [workspace.package].version（检查根 Cargo.toml）"
    VERSION="$CURRENT"
    # --tag 发布场景：tag v<当前版本> 已存在说明该版本发布过了，自动 +patch 发下一版；
    # --sync/--sync-tag 是镜像既有版本，永远只读不增
    if [ "$WITH_TAG" -eq 1 ] \
        && git rev-parse -q --verify "refs/tags/v$VERSION" >/dev/null 2>&1; then
        VERSION=$(bump_semver "$CURRENT" patch)
        info "Cargo.toml 当前版本 $CURRENT 已打过 tag，自动 bump patch：$CURRENT -> $VERSION"
    else
        info "未指定版本号，读取 Cargo.toml 当前版本：$VERSION"
    fi
fi

# --sync is standalone: it only mirrors GitHub Release assets, no bump/tag/commit
if [ "$SYNC" -eq 1 ] && [ "$WITH_TAG" -eq 1 ]; then
    die "--sync is standalone and cannot be combined with --tag"
fi
if [ "$SYNC_TAG" -eq 1 ] && [ "$WITH_TAG" -eq 1 ]; then
    die "--sync-tag is standalone and cannot be combined with --tag"
fi
if [ "$SYNC" -eq 1 ] && [ "$SYNC_TAG" -eq 1 ]; then
    die "--sync and --sync-tag are mutually exclusive"
fi

# semver X.Y.Z
case "$VERSION" in
    [0-9]*.[0-9]*.[0-9]*) ;;
    *) die "invalid version: $VERSION (expect X.Y.Z, e.g. 1.5.0)" ;;
esac

# ── git sanity (skipped in --sync mode) ──────────────────────
if [ "$SYNC" -ne 1 ] && [ "$SYNC_TAG" -ne 1 ]; then
git rev-parse --is-inside-work-tree >/dev/null 2>&1 || die "not in a git repo"
CUR_BRANCH=$(git rev-parse --abbrev-ref HEAD)
[ "$CUR_BRANCH" = "$RELEASE_BRANCH" ] \
    || die "must be on branch '$RELEASE_BRANCH' (current: $CUR_BRANCH); set RELEASE_BRANCH=... to override"
git diff HEAD --quiet \
    || die "working tree has tracked changes; commit or stash first"
if [ "$WITH_TAG" -eq 1 ] && git rev-parse "v$VERSION" >/dev/null 2>&1; then
    die "tag v$VERSION already exists"
fi
git fetch -q origin "$RELEASE_BRANCH" 2>/dev/null || true
LOCAL=$(git rev-parse HEAD)
REMOTE=$(git rev-parse "origin/$RELEASE_BRANCH" 2>/dev/null || true)
[ "$LOCAL" = "$REMOTE" ] \
    || die "local $RELEASE_BRANCH is not in sync with origin/$RELEASE_BRANCH; pull first"
fi

# ── zaposs (only needed for --tag latest.txt) ───────────────
ensure_zaposs() {
    if ! command -v zaposs >/dev/null 2>&1; then
        info "zaposs not found, installing from mirror..."
        if command -v wget >/dev/null 2>&1; then
            wget -qO- https://mirrors.zap.cn/zaposs/zaposs-linux-amd64 -O /usr/bin/zaposs \
                || wget -qO- https://mirrors.zap.sh/zaposs/zaposs-linux-amd64 -O /usr/bin/zaposs \
                || die "zaposs install failed"
        elif command -v curl >/dev/null 2>&1; then
            curl -fsSL https://mirrors.zap.cn/zaposs/zaposs-linux-amd64 -o /usr/bin/zaposs \
                || curl -fsSL https://mirrors.zap.sh/zaposs/zaposs-linux-amd64 -o /usr/bin/zaposs \
                || die "zaposs install failed"
        else
            die "zaposs not found and neither wget nor curl available"
        fi
        chmod +x /usr/bin/zaposs
        ok "zaposs installed"
    fi
}

# ── sync GitHub Release assets to mirrors (--sync) ───────────
sync_github_assets() {
    local ver="$1"
    local tag="v$ver" tmp repo
    repo="zapsh/zap"
    tmp=$(mktemp -d)
    info "downloading GitHub Release assets for $tag (repo: $repo) ..."
    if command -v gh >/dev/null 2>&1 && gh auth status >/dev/null 2>&1; then
        gh release download "$tag" --repo "$repo" --dir "$tmp" \
            || die "gh release download $tag failed (need 'gh auth login' or set GH_TOKEN)"
    else
        local api="https://api.github.com/repos/$repo/releases/tags/$tag"
        local urls
        urls=$(curl -fsSL "$api" | grep -o '"browser_download_url": *"[^"]*"' | sed 's/.*"browser_download_url": *"//; s/"$//')
        [ -n "$urls" ] || die "no assets found for $tag (or GitHub API unreachable)"
        ( cd "$tmp" && for u in $urls; do
            info "  get $(basename "$u")"
            curl -fsSL -O "$u" || die "download failed: $u"
        done )
    fi
    ensure_zaposs
    [ -n "${COS_ID:-}" ]  || die "COS_ID not set (needed for: zaposs mirror upload)"
    [ -n "${COS_KEY:-}" ] || die "COS_KEY not set (needed for: zaposs mirror upload)"
    local f n
    for f in "$tmp"/*; do
        [ -f "$f" ] || continue
        n=$(basename "$f")
        info "uploading $n -> COS mirror (zap/releases/)"
        zaposs upload zap/releases/ "$f" \
            || die "zaposs upload $n (COS) failed"
        info "uploading $n -> Cloudflare mirror (zap/releases/, --aws)"
        zaposs upload zap/releases/ "$f" --aws \
            || die "zaposs upload $n (Cloudflare, --aws) failed"
    done
    # latest.txt（内容即版本号，面板/安装器据此判断是否可升级）；必须在包体之后发布，
    # 避免「latest.txt 先发、包体还没传完」导致的 404 升级 race
    info "publishing latest.txt -> $ver (COS + Cloudflare)"
    zaposs put "zap/releases/latest.txt" "$ver" \
        || die "zaposs put latest.txt (COS) failed"
    zaposs put "zap/releases/latest.txt" "$ver" --aws \
        || die "zaposs put latest.txt (Cloudflare, --aws) failed"
    # 安装脚本（zap/install.sh, zap/uninstall.sh）
    for s in scripts/install.sh scripts/uninstall.sh; do
        [ -f "$s" ] || die "missing $s"
        info "uploading $s -> COS (zap/)"
        zaposs upload zap/ "$s" \
            || die "zaposs upload $s (COS) failed"
        info "uploading $s -> Cloudflare (zap/, --aws)"
        zaposs upload zap/ "$s" --aws \
            || die "zaposs upload $s (Cloudflare, --aws) failed"
    done
    ok "synced GitHub Release $tag -> COS + Cloudflare ($(ls -1 "$tmp" | wc -l) files + latest.txt + scripts)"
    rm -rf "$tmp"
}

# ── --sync-tag: only update the version label (latest.txt), no asset re-upload ──
sync_tag_only() {
    local ver="$1"
    ensure_zaposs
    [ -n "${COS_ID:-}" ]  || die "COS_ID not set (needed for: zaposs mirror upload)"
    [ -n "${COS_KEY:-}" ] || die "COS_KEY not set (needed for: zaposs mirror upload)"
    info "publishing latest.txt -> $ver (COS + Cloudflare)  [仅标签，不重传包体/脚本]"
    zaposs put "zap/releases/latest.txt" "$ver" \
        || die "zaposs put latest.txt (COS) failed"
    zaposs put "zap/releases/latest.txt" "$ver" --aws \
        || die "zaposs put latest.txt (Cloudflare, --aws) failed"
    ok "latest.txt -> $ver 已同步到 COS(mirrors.zap.cn) + Cloudflare(mirrors.zap.sh)"
}

# ── --sync / --sync-tag: mirror to COS + Cloudflare (standalone) ──
if [ "$SYNC" -eq 1 ] || [ "$SYNC_TAG" -eq 1 ]; then
    if [ "$SYNC" -eq 1 ]; then
        sync_github_assets "$VERSION"
        echo
        printf "${GREEN}========================================${NC}\n"
        printf "${GREEN}   ZAP mirror sync v${VERSION} done${NC}\n"
        printf "${GREEN}========================================${NC}\n"
        echo "  Source:    GitHub Release v$VERSION"
        echo "  Target:    COS (mirrors.zap.cn) + Cloudflare (mirrors.zap.sh)"
    else
        sync_tag_only "$VERSION"
        echo
        printf "${GREEN}========================================${NC}\n"
        printf "${GREEN}   ZAP tag sync -> v${VERSION} done${NC}\n"
        printf "${GREEN}========================================${NC}\n"
        echo "  Target:    COS (mirrors.zap.cn) + Cloudflare (mirrors.zap.sh) latest.txt"
    fi
    exit 0
fi

# ── 1. set Cargo workspace version ────────────────────────────
set_cargo_version() {
    local ver="$1" tmp
    tmp=$(mktemp)
    awk -v v="$ver" '
        /^\[workspace\.package\]/ { in_wp=1 }
        in_wp && /^version[[:space:]]*=/ { print "version = \"" v "\""; in_wp=0; next }
        { print }
    ' Cargo.toml > "$tmp" && mv "$tmp" Cargo.toml
}
set_cargo_version "$VERSION"
info "Cargo.toml [workspace.package].version -> $VERSION"
grep -q "^version = \"$VERSION\"\$" Cargo.toml \
    || die "failed to set Cargo.toml version (check [workspace.package])"

# Cargo.lock 里逐个记着成员的 version，漏了同步会让 release.yml 的
# `cross build --locked` 直接失败（历史上就这么翻过一次），所以一并刷新。
BUMP_FILES=(Cargo.toml)
if [ -f Cargo.lock ]; then
    if command -v cargo >/dev/null 2>&1; then
        cargo update --workspace --offline -q 2>/dev/null \
            || cargo update --workspace -q \
            || die "同步 Cargo.lock 失败（cargo update --workspace）"
        info "Cargo.lock 已同步到 $VERSION"
    else
        warn "没找到 cargo，跳过 Cargo.lock 同步；发布前请手动跑 cargo update --workspace --offline"
    fi
    BUMP_FILES+=(Cargo.lock)
fi

# ── 2. commit + push (branch / no-branch) ──────────────────
if git diff --quiet -- "${BUMP_FILES[@]}"; then
    info "版本号已是 $VERSION，无需提交"
else
    if [ "$NO_BRANCH" -ne 1 ]; then
        # default contributor PR flow: bump on a dedicated branch
        BUMP_BRANCH_NAME="${BUMP_BRANCH:-bump-version-v$VERSION}"
        info "creating version-bump branch: $BUMP_BRANCH_NAME"
        git checkout -b "$BUMP_BRANCH_NAME"
    fi
    git add -- "${BUMP_FILES[@]}"
    git commit -q -m "chore(release): v$VERSION"
    git push origin "$(git rev-parse --abbrev-ref HEAD)" >/dev/null
    if [ "$NO_BRANCH" -ne 1 ]; then
        # 有 gh 就直接把 PR 开了，标题/正文可控；没有再退回手动开 PR 提示
        PR_URL=""
        if command -v gh >/dev/null 2>&1; then
            if [ -n "$CURRENT" ]; then
                PR_BODY="自动 bump：$CURRENT -> $VERSION。合并后在 $RELEASE_BRANCH 上执行 \`./release.sh $VERSION --tag\` 触发发布。"
            else
                PR_BODY="发布 v$VERSION。合并后在 $RELEASE_BRANCH 上执行 \`./release.sh $VERSION --tag\` 触发发布。"
            fi
            PR_URL=$(gh pr create --base "$RELEASE_BRANCH" --head "$BUMP_BRANCH_NAME" \
                --title "release: v$VERSION" --body "$PR_BODY" 2>/dev/null)
        fi
        if [ -n "$PR_URL" ]; then
            ok "PR 已创建：$PR_URL"
        else
            ok "version set, committed & pushed to branch $BUMP_BRANCH_NAME (open a PR into $RELEASE_BRANCH)"
        fi
    else
        ok "version set, committed & pushed to $(git rev-parse --abbrev-ref HEAD)"
    fi
fi

# ── 3. tag + push (release mode, --tag) ───────────────────
#    镜像发布（包体 + .sha256 + .sig + latest.txt + 安装脚本）已统一收口到
#    .github/workflows/release.yml 的 release job，打 tag 后由 Actions 自动完成。
if [ "$WITH_TAG" -eq 1 ]; then
    git tag "v$VERSION"
    git push origin "v$VERSION" >/dev/null
    ok "tagged & pushed v$VERSION"
    info "GitHub Actions 将自动构建并发布 GitHub Release（包体 / .sha256 / .sig / latest 别名）。"
    info "镜像（COS + Cloudflare 的包体 / latest.txt / 安装脚本）不在 CI 做，且需等 "
    info "GitHub Release 先就绪；请等 Actions 把 v$VERSION 发布完成后，再单独执行："
    info "    ./release.sh $VERSION --sync"
fi

echo
printf "${GREEN}========================================${NC}\n"
printf "${GREEN}   ZAP release v${VERSION} prepared${NC}\n"
printf "${GREEN}========================================${NC}\n"
if [ -n "$BUMP_LEVEL" ]; then
    echo "  Version:   $VERSION  (--bump $BUMP_LEVEL，原 $CURRENT)"
elif [ -n "$CURRENT" ] && [ "$CURRENT" != "$VERSION" ]; then
    echo "  Version:   $VERSION  (当前版本已打 tag，自动 bump，原 $CURRENT)"
else
    echo "  Version:   $VERSION"
fi
if [ "$WITH_TAG" -eq 1 ]; then
    echo "  Tag:       v$VERSION (pushed)"
    echo "  next:      GitHub Release 发布后，单独跑 ./release.sh $VERSION --sync 做镜像"
    echo "              （latest.txt / 安装脚本 / 包体 -> COS + Cloudflare）"
    echo "  next:      若只想同步 latest.txt（不重传包体/脚本），跑 ./release.sh $VERSION --sync-tag"
else
    echo "  Tag:       (none; run with --tag to release)"
    if [ "$NO_BRANCH" -ne 1 ]; then
        if [ -n "${PR_URL:-}" ]; then
            echo "  PR:        $PR_URL"
        else
            echo "  Branch:    bump-version-v$VERSION (open PR to merge)"
        fi
    else
        echo "  Branch:    $RELEASE_BRANCH (pushed, no tag)"
    fi
fi
echo "  Install:   bash install.sh $VERSION   (or: install.sh latest)"
