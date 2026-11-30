// SPDX-License-Identifier: AGPL-3.0-only
import { describe, expect, it } from 'vitest'

import { SITE_RUN, resolveSiteRunState } from '../../utils/site-run'

describe('站点运行状态归一化（与 zap-proto/src/run_state.rs 同源）', () => {
  it('库里三态直接采用', () => {
    expect(resolveSiteRunState({ run_state: 'running', status: 0 })).toBe(SITE_RUN.running)
    expect(resolveSiteRunState({ run_state: 'STOPPED', status: 1 })).toBe(SITE_RUN.stopped)
    expect(resolveSiteRunState({ run_state: 'maintenance', status: 1 })).toBe(SITE_RUN.maintenance)
  })

  it('老站点没有 run_state 时按 status 推导', () => {
    expect(resolveSiteRunState({ status: 1 })).toBe(SITE_RUN.running)
    expect(resolveSiteRunState({ status: 0 })).toBe(SITE_RUN.stopped)
  })

  it('未知状态也按 status 兜底，不猜 maintenance', () => {
    expect(resolveSiteRunState({ run_state: 'paused', status: 1 })).toBe(SITE_RUN.running)
    expect(resolveSiteRunState({ run_state: 'paused', status: 0 })).toBe(SITE_RUN.stopped)
  })
})
