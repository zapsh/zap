// SPDX-License-Identifier: AGPL-3.0-only
import { http } from '@/utils/request'
import type { ApiResponse } from '@/types/api_response'

/**
 * 获取菜单树s
 */
export async function getSystemInfo() {
  return http.get<ApiResponse>('/system/info')
}

/**
 * 服务器状态（含 CPU / 内存 / 负载 / 网络历史曲线数据）。
 *
 * @param range `live`（默认，近 5 分钟原始点，前端 10s 轮询）或
 *              `1h / 6h / 24h / 7d / 30d`（后端按时间桶降采样，~120-180 点）
 */
export async function getRTStatus(params?: { range?: string }) {
  return http.get<ApiResponse>('/system/status', { params })
}

export async function getSystemOverview() {
  return http.get<ApiResponse>('/system/overview')
}

export async function getSystemAbout() {
  return http.get<ApiResponse>('/system/about')
}

/**
 * 仪表盘统计：一次返回首页全部计数，按当前角色可见范围收敛。
 *
 * 站点 / 域名 / 应用 / 证书与 `/site/list`、`/ssl/cert/list` 同一套归属口径，
 * 首页数字与列表页对得上；备份与未读站内信只按本人归属。
 */
export interface DashboardCounts {
  users: number
  sites: number
  sites_running: number
  domains: number
  apps: number
  certs: number
  /** 已过期证书数（not_after > 0 且早于当前时间） */
  certs_expired: number
  /** 30 天内到期证书数 */
  certs_expiring: number
  databases: number
  notices_unread: number
  /** 成功的备份归档数 */
  backups: number
  /** 最近一条备份（含失败 / 进行中）的时间戳，0 = 从未备份 */
  backup_last_at: number
  /** 最近一条备份状态：1 成功 / -1 失败 / 0 进行中或无记录 */
  backup_last_status: number
}

/** 计数初值：接口按角色只填相关字段，前端一律从 0 起算 */
export function emptyDashboardCounts(): DashboardCounts {
  return {
    users: 0,
    sites: 0,
    sites_running: 0,
    domains: 0,
    apps: 0,
    certs: 0,
    certs_expired: 0,
    certs_expiring: 0,
    databases: 0,
    notices_unread: 0,
    backups: 0,
    backup_last_at: 0,
    backup_last_status: 0,
  }
}

export async function getDashboardCounts() {
  return http.get<ApiResponse<DashboardCounts>>('/dashboard/counts')
}

/**
 * 首页「我的站点」行。
 *
 * 刻意不复用 `/site/list`：那个接口没有分页，会把域名、IP、vhost 档案、磁盘与
 * 流量采集等十来张子表全加载出来，首页只要名字、状态和用量。
 */
export interface DashboardSite {
  id: number
  name: string
  status: number
  /** 老数据可能为空串，前端按 status 兜底推导 */
  run_state: string
  domain: string
  traffic_month_bytes: number
  disk_used_bytes: number
  created_at: number
}

/** 首页站点摘要（默认前 6 条，按新建时间倒序） */
export function getDashboardSites(limit = 6) {
  return http.get<ApiResponse<{ items: DashboardSite[] }>>('/dashboard/sites', {
    params: { limit },
  })
}

/**
 * 经销商首页「客户概览」行。
 *
 * 同样刻意不复用 `/system/user/list`：那个接口没有分页，每行还带权限数组和该客户
 * 名下全部站点，首页只要 6 行。归属口径与 `/dashboard/counts` 的客户数一致。
 */
export interface DashboardCustomer {
  id: number
  username: string
  nickname: string
  status: number
  /** 未绑定套餐时为空串 */
  package_name: string
  disk_used_bytes: number
  last_login_time: number
  created_at: number
}

/** 名下客户摘要（默认前 6 条，按创建顺序倒序） */
export function getDashboardCustomers(limit = 6) {
  return http.get<ApiResponse<{ items: DashboardCustomer[] }>>('/dashboard/customers', {
    params: { limit },
  })
}

/** 流量走势单个采样点（day 为 YYYYMMDD） */
export interface TrafficPoint {
  day: string
  bytes: number
  requests: number
}

/**
 * 归属范围内各站点按天流量合并。
 *
 * 数据由 access.log 增量解析写入，日志未开启或站点新建时可能整段为空。
 */
export async function getDashboardTraffic(days = 30) {
  return http.get<ApiResponse<{ days: number; points: TrafficPoint[] }>>('/dashboard/traffic', {
    params: { days },
  })
}
