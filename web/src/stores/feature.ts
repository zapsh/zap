// SPDX-License-Identifier: AGPL-3.0-only
/**
 * 功能开关状态（「集群」与「客户管理」）。
 *
 * 侧栏不归这里管：后端 `filter_by_feature` 摘掉菜单，动态路由由菜单树生成，入口与路由一起消失。
 * 留一份 store 是为了页面里写死的入口（首页「集群节点」统计卡、快捷入口，还要据此决定发不发
 * `/node/overview`），顺带把设置面板与首页的重复请求去重。
 *
 * 两个开关各一份状态，一个读失败不禁用另一个。节点视图下读到的是被接管那台的档位，
 * 与同页其它数据同源。
 */
import { defineStore } from 'pinia'
import { ref } from 'vue'
import {
  getClusterFeature,
  getResellerFeature,
  setClusterFeature,
  setResellerFeature,
} from '@/api/systemZap'

export const useFeatureStore = defineStore('feature', () => {
  /**
   * 是否启用，`null` = 还没读到。
   *
   * 隐藏入口的一方按 `!== false` 判断（除非明确知道是关闭，否则照常显示）：读失败就判成关闭，
   * 会让开着的东西莫名消失，比多显示一张卡更难排查。设置面板反过来要显示真实档位，
   * 读不到就禁用开关，不猜（见 FeaturePanel 的 readFailed）。
   */
  const clusterEnabled = ref<boolean | null>(null)
  /** 管理员是否显式设置过；false = 生效值由「已纳管节点数」自动判定 */
  const clusterManual = ref(false)
  /** 现有节点数，供「关掉后有多少台机器的监控会停」的提示 */
  const clusterNodeCount = ref(0)

  /** 客户管理（多租户），语义同 clusterEnabled；自动判定看「已有客户账号数」 */
  const resellerEnabled = ref<boolean | null>(null)
  const resellerManual = ref(false)
  /** 现有客户 / 经销商账号数，供「关掉后这些账号的管理入口会一起消失」的提示 */
  const resellerTenantCount = ref(0)

  /** 并发去重：同一时刻只发一次 */
  let inflight: Promise<boolean> | null = null
  let inflightReseller: Promise<boolean> | null = null

  function apply(data: { enabled: boolean; manual: boolean; node_count: number } | undefined) {
    if (!data) return false
    clusterEnabled.value = !!data.enabled
    clusterManual.value = !!data.manual
    clusterNodeCount.value = Number(data.node_count) || 0
    return true
  }

  /** 拉取集群状态；失败保留旧值，返回是否成功 */
  async function reload() {
    if (inflight) return inflight
    inflight = (async () => {
      try {
        const resp = await getClusterFeature()
        return apply(resp.data)
      } catch {
        return false
      } finally {
        inflight = null
      }
    })()
    return inflight
  }

  /** 已有值就不重复请求，供组件 onMounted 无脑调用 */
  function ensureLoaded() {
    if (clusterEnabled.value !== null) return Promise.resolve(true)
    return reload()
  }

  /** 保存集群开关，成功后用返回值覆盖本地状态 */
  async function saveCluster(enabled: boolean) {
    const resp = await setClusterFeature(enabled)
    if (!apply(resp.data)) {
      // 后端没回数据（异常响应）时按提交值本地生效，避免开关弹回原位
      clusterEnabled.value = enabled
    }
    return resp
  }

  function applyReseller(
    data: { enabled: boolean; manual: boolean; tenant_count: number } | undefined,
  ) {
    if (!data) return false
    resellerEnabled.value = !!data.enabled
    resellerManual.value = !!data.manual
    resellerTenantCount.value = Number(data.tenant_count) || 0
    return true
  }

  /** 拉取客户管理开关状态；语义同 reload() */
  async function reloadReseller() {
    if (inflightReseller) return inflightReseller
    inflightReseller = (async () => {
      try {
        const resp = await getResellerFeature()
        return applyReseller(resp.data)
      } catch {
        return false
      } finally {
        inflightReseller = null
      }
    })()
    return inflightReseller
  }

  /** 保存客户管理开关；语义同 saveCluster() */
  async function saveReseller(enabled: boolean) {
    const resp = await setResellerFeature(enabled)
    if (!applyReseller(resp.data)) {
      resellerEnabled.value = enabled
    }
    return resp
  }

  return {
    clusterEnabled,
    clusterManual,
    clusterNodeCount,
    resellerEnabled,
    resellerManual,
    resellerTenantCount,
    reload,
    reloadReseller,
    ensureLoaded,
    saveCluster,
    saveReseller,
  }
})
