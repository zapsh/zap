// SPDX-License-Identifier: AGPL-3.0-only
/** 站点运行状态三态；权威定义在 zap-proto/src/run_state.rs，别在组件里另写字符串 */
export const SITE_RUN = {
  running: 'running',
  stopped: 'stopped',
  maintenance: 'maintenance',
} as const
export type SiteRunState = (typeof SITE_RUN)[keyof typeof SITE_RUN]

/** 运行态归一化：库里 run_state 为空的老数据按 status 推导 */
export function resolveSiteRunState(s: { run_state?: string; status: number }): SiteRunState {
  const v = (s.run_state || '').toLowerCase()
  if (v === SITE_RUN.running || v === SITE_RUN.stopped || v === SITE_RUN.maintenance) {
    return v as SiteRunState
  }
  return s.status === 1 ? SITE_RUN.running : SITE_RUN.stopped
}
