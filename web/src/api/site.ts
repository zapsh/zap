// SPDX-License-Identifier: AGPL-3.0-only
import { http } from '@/utils/request'
import type { ApiResponse } from '@/types/api_response'
import type { WafAuditData } from '@/api/waf'

// ── 站点日志 ────────────────────────────────────────────────

/** 日志文件：当前日志（scope=current）或归档（scope=archive） */
export interface SiteLogFile {
  name: string
  /** access | error */
  kind: string
  /** current | archive */
  scope: string
  /** 归档日期 YYYYMMDD（当前日志为空） */
  date: string
  size: number
  mtime: number
}

export interface SiteLogsData {
  path: string
  lines: string[]
  count: number
  size: number
}

export interface SiteLogsArchivesData {
  current: SiteLogFile[]
  archives: SiteLogFile[]
}

/** 读取站点日志尾部行（kind: access | error；archive 为空 = 当前日志） */
export async function getSiteLogs(params: {
  id: number
  kind?: string
  archive?: string
  lines?: number
  keyword?: string
  status?: string
}) {
  return http.get<ApiResponse<SiteLogsData>>('/site/logs', { params })
}

/** 当前日志与历史归档列表 */
export async function getSiteLogArchives(id: number) {
  return http.get<ApiResponse<SiteLogsArchivesData>>('/site/logs/archives', { params: { id } })
}

/** 清空当前日志（kind 空 = access + error） */
export async function clearSiteLogs(id: number, kind = '') {
  return http.post<ApiResponse>('/site/logs/clear', { id, kind })
}

/** 立即轮转（按天切割归档） */
export async function rotateSiteLogs(id: number) {
  return http.post<ApiResponse>('/site/logs/rotate', { id })
}

/** 按 unique_id 反查 WAF 审计明细（租户日志界面，仅 unique_id 模式） */
export async function getSiteLogAudit(id: number, uniqueId: string) {
  return http.get<ApiResponse<WafAuditData>>('/site/logs/audit', {
    params: { id, unique_id: uniqueId },
  })
}

// ── 站点流量分析 ────────────────────────────────────────────

export interface SiteTrafficPoint {
  /** YYYYMMDD */
  day: string
  bytes: number
  requests: number
}

export interface SiteTrafficTop {
  path: string
  hits: number
  bytes: number
}

export interface SiteTrafficData {
  daily: SiteTrafficPoint[]
  top: SiteTrafficTop[]
  today_bytes: number
  month_bytes: number
  /** 统计周期 YYYYMM */
  month: string
  total_bytes: number
}

/** 站点流量分析：按天曲线 + Top URL + 汇总 */
export async function getSiteTraffic(id: number, days = 30) {
  return http.get<ApiResponse<SiteTrafficData>>('/site/traffic', { params: { id, days } })
}

// ── 站点安全（WAF / 限速 / 限并发）────────────────────────────

export interface SiteSecurity {
  /** 站点启用 WAF（仍需全局已安装并启用 ModSecurity） */
  waf_enable: boolean
  /** WAF 模式：0=跟随全局 1=拦截(SecRuleEngine On) 2=仅检测(DetectionOnly) */
  waf_mode: number
  /** 站点自定义 ModSecurity 规则（管理组维护） */
  waf_rules: string
  /** 开启站点独立 WAF 审计日志（写入站点日志目录 waf.log） */
  waf_audit: boolean
  /** 限速 / WAF 白名单：IP 或 CIDR，逗号或换行分隔（管理组维护） */
  whitelist: string
  /** 限速干跑：命中只记日志不拦截（需 nginx ≥ 1.17.1） */
  limit_dry_run: boolean
  /** 请求限速 */
  limit_req_enable: boolean
  /** 每秒请求数上限 */
  limit_req_rate: number
  /** 突发放行数 */
  limit_req_burst: number
  /** 并发连接限制 */
  limit_conn_enable: boolean
  /** 单 IP 并发上限 */
  limit_conn_num: number
  /** 防盗链：开启后由执行端生成 valid_referers + if ($invalid_referer) return 403 的 location 块 */
  anti_hotlink_enable: boolean
  /** 防盗链保护的文件扩展名（竖线分隔，空=内置默认列表） */
  anti_hotlink_exts: string
  /** 防盗链额外允许的 Referer（空格分隔的域名 / *.域名 / ~正则） */
  anti_hotlink_referers: string
}

export interface SiteSecurityData {
  sec: SiteSecurity
  /** 套餐是否开放站点 WAF */
  waf_allowed: boolean
  /** 全局 WAF 是否已安装并启用 */
  waf_ready: boolean
  /** waf_ready=false 时的逐项原因（来自执行端检查） */
  blockers: string[]
}

/** 站点安全配置（含两项能力判定，供 UI 决定开关可用性） */
export async function getSiteSecurity(id: number) {
  return http.get<ApiResponse<SiteSecurityData>>('/site/security', { params: { id } })
}

export interface SecurityCaps {
  waf_allowed: boolean
  waf_ready: boolean
  /** waf_ready=false 时的逐项原因（来自执行端检查） */
  blockers: string[]
}

/** 安全能力判定（不依赖站点 id）：新建站点时用它决定 WAF 开关能否打开 */
export async function getSecurityCaps() {
  return http.get<ApiResponse<SecurityCaps>>('/site/security/caps')
}

/** 保存站点安全配置：后端保存后立即同步该站点 vhost */
export async function saveSiteSecurity(id: number, sec: SiteSecurity) {
  return http.post<ApiResponse>('/site/security/save', { id, sec })
}

// ── 站点应用（Application Manager）───────────────────────────

/** 站点应用：一个应用 = 一个 systemd unit，以站点用户身份运行 */
export interface SiteApp {
  id: number
  name: string
  /** python | nodejs */
  app_type: string
  workdir: string
  entry: string
  /** 自定义启动命令（空 = 用类型默认模板） */
  command: string
  port: number
  env: string
  autostart: boolean
  running: boolean
  /** systemd is-active 结果：active / inactive / unknown ... */
  state: string
  active: boolean
  enabled: boolean
  pid: number
}

/** 当前操作者在该站点上的应用能力（套餐控制） */
export interface SiteAppCaps {
  allowed: boolean
  types: string[]
  /** 每站点应用数上限（0 = 不限） */
  max_apps: number
  /** 应用可监听端口下界（0 = 不限） */
  port_min: number
  /** 应用可监听端口上界（0 = 不限） */
  port_max: number
  /** 该用户全部站点合计应用数上限（0 = 不限） */
  max_total: number
  /** 该用户已部署的应用数 */
  used_total: number
}

export function getSiteAppCaps(site_id: number) {
  return http.get<ApiResponse<SiteAppCaps>>('/site/app/caps', { params: { site_id } })
}

/** 服务器上已安装的运行时版本（部署向导下拉用） */
export interface AppRuntimes {
  python: string[]
  nodejs: string[]
  types: string[]
  /** 当前套餐是否允许部署应用 */
  allowed: boolean
  port_min: number
  port_max: number
}

export function getAppRuntimes() {
  return http.get<ApiResponse<AppRuntimes>>('/site/app/runtimes')
}

/** 跨站点应用列表（应用管理面板） */
export interface AllAppItem {
  /** 遗留服务：执行端还装着 unit，数据库里却没有记录（误删记录 / DB 回档 / 老版本残留） */
  orphan?: boolean
  /** 站点上的挂载点（location 前缀），未挂载时为空 */
  mount_path?: string
  /** 挂载点匹配方式：空 = 前缀，exact = `= /api`，prefer = `^~ /api` */
  mount_mode?: string
  id: number
  site_id: number
  site_name: string
  name: string
  app_type: string
  runtime_version: string
  build_cmd: string
  /** 自定义依赖安装命令（空 = 执行端自动探测管理器） */
  deps_cmd?: string
  workdir: string
  entry: string
  command: string
  port: number
  env: string
  autostart: boolean
  /** DB 里的期望状态 */
  running: boolean
  /** systemd 实时状态：active / inactive / unknown */
  state: string
  active: boolean
  enabled: boolean
  pid: number
  /** git 部署：仓库地址（为空 = 非 git 部署） */
  repo_url?: string
  /** 分支（空 = 执行端探测默认分支） */
  branch?: string
  /** 指定提交 / 标签（可选） */
  git_ref?: string
  /** 仓库内子目录 */
  git_subdir?: string
  /** 浅克隆深度（0 = 不浅克隆） */
  git_depth?: number
  /** 静态型：构建产物目录 */
  output_dir?: string
  /** 部署状态：pending / deploying / success / failed（提交即建记录，失败也留痕） */
  deploy_status?: string
  /** 最近一次部署 / 更新对应的后台任务号（打开实时日志用） */
  task_id?: string
}

export function listAllApps() {
  return http.get<ApiResponse<AllAppItem[]>>('/site/app/list_all')
}

export function getSiteApps(site_id: number) {
  return http.get<ApiResponse<{ apps: SiteApp[] }>>('/site/app/list', { params: { site_id } })
}

export interface SiteAppDeployPayload {
  /** 0 = 用 domain 自动建反代站点 */
  site_id: number
  name: string
  app_type: string
  /** 运行时版本，如 `3.11` / `20`；空 = 系统默认 */
  runtime_version?: string
  /** 构建 / 编译命令（部署时先执行） */
  build_cmd?: string
  /** python：是否生成 .venv（默认 true） */
  create_venv?: boolean
  workdir?: string
  entry?: string
  command?: string
  port?: number
  /** true = 在套餐端口段里自动挑一个空闲端口 */
  auto_port?: boolean
  env?: string
  autostart?: boolean
  install_deps?: boolean
  /** 自定义依赖安装命令：空 = 执行端按 packageManager / 锁文件 / 依赖清单探测 */
  deps_cmd?: string
  /** 站点上的挂载点（location 前缀），默认 / */
  mount_path?: string
  /** 匹配方式：空 = 前缀（默认），exact = 精确，prefer = 优先前缀 */
  match_mode?: string
  /** 剥掉挂载前缀再转发：挂 /njs 时后端收到 /a 而不是 /njs/a */
  strip_prefix?: boolean
  /** 填了就自动创建反代站点（site_id = 0 时生效） */
  domain?: string
  /** 源代码仓库（公开仓库；为空 = 使用现有 workdir） */
  repo_url?: string
  /** 分支（空 = 执行端探测默认分支） */
  branch?: string
  /** 指定提交 / 标签（可选） */
  git_ref?: string
  /** 仓库内子目录（应用根不在仓库根时用） */
  git_subdir?: string
  /** 浅克隆深度（0 = 不浅克隆） */
  git_depth?: number
  /** 静态型：构建产物目录（相对 workdir；空 = 执行端自动探测） */
  build_output?: string
}

export function deploySiteApp(p: SiteAppDeployPayload) {
  return http.post<ApiResponse>('/site/app/deploy', p)
}

/** 手动更新：从仓库拉取最新代码 + 重建（+ 重启 / 重同步） */
export function gitUpdateSiteApp(site_id: number, name: string) {
  return http.post<ApiResponse>('/site/app/git-update', { site_id, name })
}

/** start | stop | restart | enable | disable */
export function siteAppAction(site_id: number, name: string, action: string) {
  return http.post<ApiResponse>('/site/app/action', { site_id, name, action })
}

export function removeSiteApp(site_id: number, name: string) {
  return http.post<ApiResponse>('/site/app/remove', { site_id, name })
}

export function getSiteAppLog(site_id: number, name: string, lines = 200) {
  return http.get<ApiResponse<{ lines: string[] }>>('/site/app/log', {
    params: { site_id, name, lines },
  })
}

/** location 附加指令白名单条目（与执行端校验同一份表） */
export interface LocDirectiveSpec {
  key: string
  kind: 'on_off' | 'duration' | 'size' | 'token' | 'header' | 'path_or_off' | 'rewrite' | 'referers'
  multi: boolean
  hint: string
  sample: string
}

/** 面板下拉项：可附加到 location 的 nginx 指令白名单 */
export function getLocDirectives() {
  return http.get<ApiResponse<{ directives: LocDirectiveSpec[] }>>('/site/loc-directives')
}

// ── 站点回收站（删除为软删，可恢复 / 彻底删除）──────────────

export interface SiteTrashItem {
  id: number
  user_id: number
  name: string
  remark: string
  /** 归属用户名 */
  owner_username: string
  /** 删除时间（秒级时间戳） */
  deleted_at: number
}

/** 列出回收站里的站点（已软删） */
export function listSiteTrash() {
  return http.get<ApiResponse<{ list: SiteTrashItem[] }>>('/site/trash')
}

/** 从回收站恢复：取消软删并重新同步 vhost（按原 run_state 恢复对外服务） */
export function restoreSites(ids: number[]) {
  return http.post<ApiResponse>('/site/restore', { ids })
}

/** 彻底删除：清理 vhost 与数据库记录，不可恢复（remove_data=false 时保留数据目录） */
export function purgeSites(ids: number[], remove_data = false) {
  return http.post<ApiResponse>('/site/purge', { ids, remove_data })
}

export { SITE_RUN, resolveSiteRunState } from '@/utils/site-run'
export type { SiteRunState } from '@/utils/site-run'
import type { SiteRunState } from '@/utils/site-run'

/** 三态启停：后端一次调用完成落库 + vhost 同步，返回文案可直接提示 */
export function setSiteState(id: number, state: SiteRunState) {
  return http.post<ApiResponse>('/site/state', { id, state })
}

// ── 重建站点配置（按站点档案重新渲染 Nginx vhost + PHP-FPM pool 并 reload）────
/** 单站点重建配置结果（data 为渲染出的 vhost 内容，前端一般忽略） */
export interface SiteRebuildResult {
  code: number
  message: string
  data?: unknown
}

/** 按站点主键重建其配置：后端依据站点档案（域名/状态/PHP 实例/SSL 等）重新渲染并 reload */
export function rebuildSiteVhost(id: number) {
  return http.post<ApiResponse>('/site/sync', { id })
}
