#!/usr/bin/env bash
# ZAP fork PR tool — 专门用于 fork 后的分支开发（origin=fork, upstream=zapsh/zap）
#
# Examples:
#   ./pr.sh --sync                  # 同步官方 main -> 本地 main -> fork origin main
#   ./pr.sh --start feat/xxx        # 从最新 upstream/main 拉开发分支（纯 git，不碰版本号）
#   ./pr.sh --finish ["feat: xxx"]  # 自动提交改动、rebase upstream、push fork、向官方开 PR
#   ./pr.sh --amend ["feat: xxx"]   # PR 提交后微修：把改动并入上一个 commit 并强推（PR 自动更新）
#   ./pr.sh --land                  # PR 合并后：同步 main，清理本地与远端开发分支
#
# Usage:
#   ./pr.sh [--sync | --start <branch> | --finish ["msg"] | --amend ["msg"] | --land]
#
# Env:
#   BASE_BRANCH    base branch on upstream (default: main)
#   UPSTREAM_REPO  official repo (default: zapsh/zap)
#
# 前提：
#   origin   -> git@github.com:<your-user>/zap.git  (你的 fork，可 push)
#   upstream -> git@github.com:zapsh/zap.git        (官方仓库，只读；缺失时脚本会自动添加)
#   gh 已安装并登录时可自动开 PR；否则打印手动开 PR 链接。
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

BASE_BRANCH="${BASE_BRANCH:-main}"
UPSTREAM_REPO="${UPSTREAM_REPO:-zapsh/zap}"
ACTION=""
BRANCH_NAME=""
FINISH_MSG=""
AMEND_MSG=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --sync)
            ACTION="sync"; shift ;;
        --start)
            ACTION="start"
            case "${2:-}" in
                ""|-*) die "--start 需要分支名，例：./pr.sh --start feat/xxx" ;;
                *) BRANCH_NAME="$2"; shift 2 ;;
            esac ;;
        --finish)
            ACTION="finish"
            case "${2:-}" in
                ""|-*) shift ;;
                *) FINISH_MSG="$2"; shift 2 ;;
            esac ;;
        --amend)
            ACTION="amend"
            case "${2:-}" in
                ""|-*) shift ;;
                *) AMEND_MSG="$2"; shift 2 ;;
            esac ;;
        --land) ACTION="land"; shift ;;
        -h|--help)
            sed -n '/^# Usage:/,/^# __END_USAGE__/p' "$0" | sed 's/^#* *//' | sed '/^__END_USAGE__/d'
            exit 0 ;;
        *) die "unknown argument: $1（用 --help 查看用法）" ;;
    esac
done

[ -n "$ACTION" ] || die "请指定动作：--sync | --start <branch> | --finish [\"msg\"] | --amend [\"msg\"] | --land（--help 查看用法）"

git rev-parse --git-dir >/dev/null 2>&1 || die "不在 git 仓库内"

# ── fork / upstream 识别 ─────────────────────────────────────
origin_url=$(git config --get remote.origin.url || true)
[ -n "$origin_url" ] || die "缺少 origin remote（应指向你的 fork）"

parse_github_repo() {
    local url="$1" path
    case "$url" in
        git@github.com:*)      path="${url#git@github.com:}" ;;
        https://github.com/*)  path="${url#https://github.com/}" ;;
        ssh://git@github.com/*) path="${url#ssh://git@github.com/}" ;;
        *) return 1 ;;
    esac
    path="${path%.git}"
    case "$path" in
        */*) echo "$path" ;;
        *) return 1 ;;
    esac
}

FORK_REPO=$(parse_github_repo "$origin_url") \
    || die "无法从 origin 解析 GitHub 仓库（$origin_url）"
FORK_OWNER="${FORK_REPO%%/*}"

ensure_upstream() {
    if ! git remote get-url upstream >/dev/null 2>&1; then
        local url
        case "$origin_url" in
            https://*) url="https://github.com/$UPSTREAM_REPO.git" ;;
            *)         url="git@github.com:$UPSTREAM_REPO.git" ;;
        esac
        info "未配置 upstream，自动添加：$url"
        git remote add upstream "$url"
    fi
}

# 同步官方 main 到本地 main，并推到 fork，保证 --start 基于最新代码
sync_main() {
    git checkout "$BASE_BRANCH" || die "切到 $BASE_BRANCH 失败"
    git fetch --tags upstream || die "fetch upstream 失败"
    git merge --ff-only "upstream/$BASE_BRANCH" \
        || die "本地 $BASE_BRANCH 与 upstream/$BASE_BRANCH 分叉（main 应是 upstream 的镜像，别在 main 上提交）"
    git push origin "$BASE_BRANCH" || die "推送 $BASE_BRANCH 到 fork 失败"
}

ensure_upstream

case "$ACTION" in
    sync)
        sync_main
        ok "本地与 fork 的 $BASE_BRANCH 已同步到 upstream/$BASE_BRANCH"
        ;;

    start)
        git check-ref-format "refs/heads/$BRANCH_NAME" \
            || die "非法分支名：'$BRANCH_NAME'（建议 feat/xxx、fix/xxx 风格）"
        git show-ref --verify --quiet "refs/heads/$BRANCH_NAME" \
            && die "分支已存在：$BRANCH_NAME（git checkout $BRANCH_NAME 直接切过去即可）"
        if [ -n "$(git status --porcelain)" ]; then
            info "工作区不干净，未提交改动将随切换带到新分支"
        fi
        sync_main
        git checkout -b "$BRANCH_NAME" || die "创建分支失败：$BRANCH_NAME"
        ok "已创建并切换到 $BRANCH_NAME（基于最新 upstream/$BASE_BRANCH）"
        ;;

    finish)
        cur=$(git rev-parse --abbrev-ref HEAD)
        [ "$cur" != "$BASE_BRANCH" ] || die "--finish 应在开发分支上执行（当前在 $BASE_BRANCH）"

        # 新增文件 + 已跟踪改动一并提交
        if [ -n "$(git status --porcelain)" ]; then
            if [ -z "$FINISH_MSG" ] && [ -t 0 ]; then
                printf '未提交改动的提交信息（回车放弃）: '
                IFS= read -r FINISH_MSG || true
            fi
            [ -n "$FINISH_MSG" ] || die "有未提交改动，请带提交信息：./pr.sh --finish \"feat: xxx\""
            git add -A
            git commit -q -m "$FINISH_MSG"
            ok "已提交：$FINISH_MSG"
        elif [ -n "$FINISH_MSG" ]; then
            warn "工作区干净，--finish 携带的提交信息用不上，忽略"
        fi

        # 变基到最新 upstream/main，避免 PR 落后产生合并冲突
        git fetch --tags upstream || die "fetch upstream 失败"
        if ! git merge-base --is-ancestor "upstream/$BASE_BRANCH" HEAD; then
            info "upstream/$BASE_BRANCH 有新提交，rebase 中..."
            git rebase "upstream/$BASE_BRANCH" \
                || die "rebase 冲突：解决后 git rebase --continue，再重跑 ./pr.sh --finish"
        fi

        ahead=$(git rev-list --count "upstream/$BASE_BRANCH..$cur" 2>/dev/null || echo 0)
        [ "$ahead" -gt 0 ] || die "当前分支相对 upstream/$BASE_BRANCH 没有提交，无内容可推/可开 PR"

        git push -u --force-with-lease origin "$cur" || die "push 到 fork 失败"
        ok "已推送 $cur -> $FORK_REPO"

        pr_url=""
        if command -v gh >/dev/null 2>&1 && gh auth status >/dev/null 2>&1; then
            pr_url=$(gh pr create --repo "$UPSTREAM_REPO" --base "$BASE_BRANCH" \
                --head "$FORK_OWNER:$cur" --fill 2>/dev/null) || pr_url=""
        fi
        if [ -n "$pr_url" ]; then
            ok "PR 已创建：$pr_url"
        else
            ok "请手动开 PR：$UPSTREAM_REPO ($BASE_BRANCH) <- $FORK_OWNER:$cur"
            echo "  https://github.com/$UPSTREAM_REPO/compare/$BASE_BRANCH...$FORK_OWNER:$cur"
        fi
        info "PR 合并后回本分支目录跑 ./pr.sh --land 收尾"
        ;;

    amend)
        cur=$(git rev-parse --abbrev-ref HEAD)
        [ "$cur" != "$BASE_BRANCH" ] || die "--amend 应在开发分支上执行（当前在 $BASE_BRANCH）"

        # PR 已合并则不能再 amend：改写后的提交进不了已合并的 PR，只会污染 fork 分支
        if command -v gh >/dev/null 2>&1 && gh auth status >/dev/null 2>&1; then
            merged_pr=$(gh pr list --repo "$UPSTREAM_REPO" --head "$FORK_OWNER:$cur" \
                --state merged --json number -q '.[0].number' 2>/dev/null || true)
            [ -n "$merged_pr" ] \
                && die "PR #$merged_pr 已合并，不能再 amend；微修请用 ./pr.sh --start <branch> 开新分支"
        fi
        # 无 gh 时的兜底：分支提交已进 upstream/main（非 squash 合并）说明已合并
        git fetch -q upstream "$BASE_BRANCH" 2>/dev/null || true
        if git merge-base --is-ancestor HEAD "upstream/$BASE_BRANCH" 2>/dev/null; then
            die "当前分支的提交已在 upstream/$BASE_BRANCH 中（PR 已合并），不能再 amend；微修请用 ./pr.sh --start <branch> 开新分支"
        fi

        ahead=$(git rev-list --count "upstream/$BASE_BRANCH..$cur" 2>/dev/null || echo 0)
        [ "$ahead" -gt 0 ] || die "当前分支相对 upstream/$BASE_BRANCH 没有提交，无内容可 amend"
        [ "$ahead" -eq 1 ] || warn "当前分支有 $ahead 个提交，--amend 只会并入最后一个 commit（HEAD）"

        # 微修：把工作区所有改动（含新增文件）并入最后一个 commit；不传 msg 则保留原信息
        if [ -n "$(git status --porcelain)" ]; then
            git add -A
            if [ -n "$AMEND_MSG" ]; then
                git commit -q --amend -m "$AMEND_MSG"
                ok "已并入上一个 commit（提交信息改为：$AMEND_MSG）"
            else
                git commit -q --amend --no-edit
                ok "已并入上一个 commit（保留原提交信息）"
            fi
        elif [ -n "$AMEND_MSG" ]; then
            git commit -q --amend -m "$AMEND_MSG"
            ok "已修改上一个 commit 的提交信息：$AMEND_MSG"
        else
            die "工作区干净且未提供提交信息，无需 amend"
        fi

        # --force-with-lease：远端分支若被他人更新会拒绝强推，避免覆盖
        git push --force-with-lease origin "$cur" \
            || die "强推失败（远端 $cur 可能有新提交：git fetch origin $cur 核对后再重试）"
        ok "已强推 $cur -> $FORK_REPO，已开的 PR 会自动更新"
        ;;

    land)
        cur=$(git rev-parse --abbrev-ref HEAD)
        [ "$cur" != "$BASE_BRANCH" ] || die "--land 应在已合并的开发分支上执行（当前在 $BASE_BRANCH）"

        sync_main

        # 先判断 PR 是否已在官方仓库合并（gh 可兜底 squash 合并的误判）
        merged_pr=""
        if command -v gh >/dev/null 2>&1; then
            merged_pr=$(gh pr list --repo "$UPSTREAM_REPO" --head "$FORK_OWNER:$cur" \
                --state merged --json number -q '.[0].number' 2>/dev/null || true)
        fi

        local_deleted=0
        if git branch -d "$cur" 2>/dev/null; then
            ok "本地分支已删除：$cur"
            local_deleted=1
        elif [ -n "$merged_pr" ] || git diff --quiet "$cur" "$BASE_BRANCH"; then
            # squash 合并后 -d 会误判未合并；PR 已合并或内容已进 main 则可强删
            git branch -D "$cur" && ok "PR 已合并，本地分支已删除：$cur" && local_deleted=1
        else
            warn "分支 $cur 有未合并提交，保留（PR 还没合？）"
        fi

        if [ "$local_deleted" -eq 1 ] && git ls-remote --exit-code --heads origin "$cur" >/dev/null 2>&1; then
            git push origin --delete "$cur" >/dev/null 2>&1 \
                && ok "远端分支已删除：$cur" || warn "远端分支 $cur 删除失败（可能已被自动删除）"
        elif git ls-remote --exit-code --heads origin "$cur" >/dev/null 2>&1; then
            warn "远端分支 $cur 仍在 fork 上，可在 GitHub 手动删除"
        fi
        ok "$BASE_BRANCH 已同步最新，可 ./pr.sh --start <branch> 开新任务"
        ;;
esac
