// SPDX-License-Identifier: AGPL-3.0-only
import { http } from '@/utils/request'
import type { ApiResponse } from '@/types/api_response'

/** 证书来源：自签 / 证书库 / 手动粘贴 */
export type ZapSslSource = 'self-signed' | 'library' | 'manual'

export interface ZapServerPane {
  address: string
  port: number
  url_prefix: string
  /** 允许访问面板的域名 / IP 白名单（空 = 不限制；支持 *.example.com 通配） */
  allowed_hosts: string[]
  /** 非白名单明文 HTTP 访问跳转到的默认域名（留空 = 拒绝） */
  default_host: string
}

export interface ZapSslCurrent {
  exists: boolean
  cert_file: string
  key_file: string
  cert_exists: boolean
  key_exists: boolean
  common_name: string
  domains: string
  issuer: string
  not_before: number
  not_after: number
  days_left: number
  self_signed: boolean
  /** null 表示未做校验（如私钥文件不存在） */
  key_match: boolean | null
  error: string
}

export interface ZapCertOption {
  id: number
  name: string
  domains: string
  cert_type: string
  not_after: number
}

export interface ZapSettingsData {
  config_path: string
  config_exists: boolean
  // 注意：后端刻意不下发配置文件内容——zap.yaml 含 jwt.jwt_secure（签发管理员凭据的密钥）
  server: ZapServerPane & { url_prefix_path: string }
  ssl: {
    source: ZapSslSource
    cert_id: number
    current: ZapSslCurrent
  }
  certs: ZapCertOption[]
}

export interface ZapSslSavePayload {
  source: ZapSslSource
  cert_id?: number
  cert_file: string
  key_file: string
  cert_content?: string
  key_content?: string
}

/** 保存时仅提交本次修改的 Tab（未传字段保持不变） */
export interface ZapSavePayload {
  server?: Partial<ZapServerPane>
  ssl?: ZapSslSavePayload
}

/** 读取 Zap 设置（系统设置 → Zap 设置，仅 admin） */
export function getZapSettings() {
  return http.get<ApiResponse<ZapSettingsData>>('/system/config/zap')
}

/** 保存 Zap 设置（按 Tab 部分提交） */
export function saveZapSettings(payload: ZapSavePayload) {
  return http.post<ApiResponse>('/system/config/zap', payload)
}

/** 重新生成面板自签证书 */
export function regenerateSelfSignedCert() {
  return http.post<ApiResponse>('/system/config/zap/ssl/self-sign')
}

/** 重启 zapd 服务（端口 / 证书 / URL 前缀需重启后生效） */
export function restartZapdService() {
  const run = (svc: string) =>
    http.post<ApiResponse>('/system/config/services/action', { name: svc, action: 'restart' })
  return run('zapd.service').catch(() => run('zapd'))
}

/** 缓存清理目标（清理前预览） */
export interface ZapCacheTarget {
  id: string
  count: number
  size: number
  protected: number
  dir: string
}
export interface ZapCacheStat {
  targets: ZapCacheTarget[]
}

/** 单类清理结果 */
export interface ZapCacheCleanItem {
  id: string
  removed: number
  freed: number
  skipped_running: number
  failed: number
}
export interface ZapCacheCleanData {
  results: ZapCacheCleanItem[]
  total_freed: number
  total_removed: number
  skipped_running: number
  failed: number
}

/** 读取缓存清理预览（各目标可清理量与运行中保护数，仅 admin） */
export function getZapCache() {
  return http.get<ApiResponse<ZapCacheStat>>('/system/config/zap/cache')
}

/** 清理选中的缓存目标（跳过正在运行的任务，仅 admin） */
export function cleanZapCache(targets: string[]) {
  return http.post<ApiResponse<ZapCacheCleanData>>('/system/config/zap/cache/clean', { targets })
}

/** 安全检测结果：单条检查 */
export type SecurityStatus = 'pass' | 'warn' | 'fail' | 'info'

export interface ZapSecurityCheck {
  id: string
  /** 原始分类 id（如 zap），用于分组 */
  category: string
  /** 分类标题的 i18n key */
  category_key: string
  /** 检查项名称的 i18n key */
  name_key: string
  status: SecurityStatus
  /** 详情模板的 i18n key */
  detail_key: string
  /** 详情模板插值参数 */
  detail_params: Record<string, unknown>
  /** 修复建议模板的 i18n key（无建议则为 null） */
  suggestion_key?: string | null
  /** 修复建议模板插值参数 */
  suggestion_params?: Record<string, unknown> | null
}

export interface ZapSecurityData {
  checks: ZapSecurityCheck[]
}

/** 运行安全检测（Zap 运行环境权限与配置安全，仅 admin） */
export function getZapSecurity() {
  return http.get<ApiResponse<ZapSecurityData>>('/system/config/zap/security')
}

/**
 * 功能总开关（「集群」与「客户管理」各一对）。
 *
 * 单独一对接口而不是塞进 /system/config/zap：那个端点改完必须重启面板，
 * 这里的开关保存即生效。读写都只给管理员（返回值里带规模数字）。
 */
export interface ClusterFeature {
  /** 当前是否生效 */
  enabled: boolean
  /** 管理员是否显式设置过；false 表示按「已纳管节点数」自动判定 */
  manual: boolean
  /** 现有节点数，用于提示「关掉后有多少台机器的监控会停」 */
  node_count: number
}

/** 读取集群功能开关状态（仅管理员） */
export function getClusterFeature() {
  return http.get<ApiResponse<ClusterFeature>>('/system/config/cluster')
}

/** 保存集群功能开关（仅管理员） */
export function setClusterFeature(enabled: boolean) {
  return http.post<ApiResponse<ClusterFeature>>('/system/config/cluster', { enabled })
}

export interface ResellerFeature {
  /** 当前是否生效 */
  enabled: boolean
  /** 管理员是否显式设置过；false 表示按「已有客户账号数」自动判定 */
  manual: boolean
  /** 现有客户 / 经销商账号数，用于提示「关掉后这些账号的管理入口会一起消失」 */
  tenant_count: number
}

/** 读取客户管理（多租户）功能开关状态（仅管理员） */
export function getResellerFeature() {
  return http.get<ApiResponse<ResellerFeature>>('/system/config/reseller')
}

/** 保存客户管理（多租户）功能开关（仅管理员） */
export function setResellerFeature(enabled: boolean) {
  return http.post<ApiResponse<ResellerFeature>>('/system/config/reseller', { enabled })
}
