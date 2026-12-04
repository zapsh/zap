// SPDX-License-Identifier: AGPL-3.0-only
// 内置 Git（对应 zapd /git/* 路由与 zapexec verbs/git.rs）。
// 执行身份由后端按登录态决定（面板用户 → 其 Linux 账号降权），前端不传。
import { http } from '@/utils/request'

// ── 类型（与 verbs/git.rs 的 data 结构一一对应）──────────────

export interface GitHead {
  hash: string
  subject: string
  author: string
  ts: number
}

export interface GitRemoteItem {
  name: string
  url: string
  /** 该远程绑定的 SSH 密钥名（zap.ssh.<remote>）；空 = 用仓库默认 */
  ssh_key: string
}

export interface GitRepoInfo {
  root: string
  branch: string
  /** 上游分支（如 origin/main）；空 = 未设置 */
  upstream: string
  ahead: number
  behind: number
  remotes: GitRemoteItem[]
  /** 仓库默认 SSH 密钥名（zap.ssh.key）；空 = 系统默认身份 */
  default_key: string
  /** SSH 提交签名状态（gpg.format=ssh） */
  sign: { enabled: boolean; key: string }
  /** 提交身份：本地（仓库级）与全局 user.name / user.email */
  identity: {
    local: { name: string; email: string }
    global: { name: string; email: string }
  }
  /** 未提交变更文件数 */
  dirty: number
  head: GitHead | null
}

export interface GitStatusItem {
  path: string
  /** porcelain 暂存区状态码（M/A/D/R/?…） */
  index: string
  /** porcelain 工作区状态码 */
  worktree: string
  untracked: boolean
  /** gitlink 条目（子模块 / 嵌入仓库） */
  submodule?: boolean
  /** 子模块仅内部有改动（指针未变），父仓库无可提交内容 */
  subDirtyOnly?: boolean
}

export interface GitLogItem {
  hash: string
  short: string
  author: string
  email: string
  ts: number
  subject: string
}

export interface GitBranchItem {
  name: string
  hash: string
  upstream: string
  /** 是否为当前 HEAD */
  head: boolean
  ts: number
  subject: string
}

export interface GitBranchesInfo {
  current: string
  local: GitBranchItem[]
  remote: GitBranchItem[]
}

export interface GitStashItem {
  /** stash@{n} */
  ref: string
  desc: string
  date: string
}

// ── 读操作（git:view）────────────────────────────────────

export function gitRepo(cwd: string) {
  return http.post('/git/repo', { cwd })
}

export function gitStatus(cwd: string) {
  return http.post('/git/status', { cwd })
}

export function gitLog(cwd: string, opts?: { branch?: string; limit?: number; offset?: number }) {
  return http.post('/git/log', { cwd, ...opts })
}

export function gitDiff(cwd: string, opts?: { path?: string; commit?: string; staged?: boolean }) {
  return http.post('/git/diff', { cwd, ...opts })
}

export function gitBranches(cwd: string) {
  return http.post('/git/branches', { cwd })
}

export function gitStashList(cwd: string) {
  return http.post('/git/stash', { cwd })
}

// ── 写操作（git:write，后端落审计）───────────────────────

export function gitStage(cwd: string, op: 'add' | 'unstage' | 'restore', paths: string[]) {
  return http.post('/git/stage', { cwd, op, paths })
}

export function gitCommit(cwd: string, message: string, amend = false) {
  return http.post('/git/commit', { cwd, message, amend })
}

export function gitBranch(
  cwd: string,
  op: 'checkout' | 'create' | 'delete' | 'rename',
  name: string,
  opts?: { new_name?: string; force?: boolean },
) {
  return http.post('/git/branch', { cwd, op, name, ...opts })
}

export function gitSync(
  cwd: string,
  op: 'fetch' | 'pull' | 'push',
  opts?: {
    branch?: string
    force?: boolean
    remote?: string
    ssh_key?: string
    /** pull 策略：ff-only（缺省）/ rebase / merge */
    pull_mode?: 'ff-only' | 'rebase' | 'merge'
  },
) {
  return http.post('/git/sync', { cwd, op, ...opts })
}

/**
 * 远程与 SSH 密钥管理（写操作）：
 * add / set_url / remove / set_key（name 空 = 仓库默认密钥，ssh_key 空 = 清除）/
 * set_sign（ssh_key 空 = 关闭签名）/
 * set_identity（local=true 写仓库本地 user.name/user.email，false 清除回退全局）。
 * 列表数据直接走 gitRepo。
 */
export function gitRemote(
  cwd: string,
  op: 'add' | 'set_url' | 'remove' | 'set_key' | 'set_sign' | 'set_identity',
  opts?: { name?: string; url?: string; ssh_key?: string; email?: string; local?: boolean },
) {
  return http.post('/git/remote', { cwd, op, ...opts })
}

export function gitStashOp(
  cwd: string,
  op: 'save' | 'pop' | 'apply' | 'drop',
  opts?: { index?: number; message?: string },
) {
  return http.post('/git/stash_op', { cwd, op, ...opts })
}

export function gitSetup(cwd: string, op: 'init' | 'clone', url?: string, sshKey?: string) {
  return http.post('/git/setup', { cwd, op, url, ssh_key: sshKey || undefined })
}
