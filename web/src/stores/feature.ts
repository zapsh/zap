// SPDX-License-Identifier: AGPL-3.0-only
/**
 * 功能开关状态（当前只有「集群」）。
 *
 * 侧栏菜单不需要这里参与：后端 `filter_by_feature` 已经把不可用的菜单摘掉，
 * 动态路由又是从菜单树生成的，入口和路由一起消失。
 *
 * 那为什么还要一个 store：管理员首页的「集群节点」统计卡与快捷入口不是菜单项，
 * 是写死在页面里的，后端过滤够不着；同一页还要据此决定要不要发 `/node/overview`
 * （关闭时服务端会直接 403）。设置面板与首页各自请求一次既浪费，
 * 又可能读到不一致的值，所以集中一份并做并发去重。
 *
 * 注意读的是**当前接管目标**的状态：节点视图下这个请求会一并代理过去，
 * 于是首页反映的是被接管那台机器的档位——与同页其它数据同源，不是 bug。
 */
import { defineStore } from 'pinia'
import { ref } from 'vue'
import { getClusterFeature, setClusterFeature } from '@/api/systemZap'

export const useFeatureStore = defineStore('feature', () => {
  /**
   * 集群功能是否启用。`null` = 还没读到。
   *
   * 隐藏入口的一方（首页统计卡、快捷入口）按「除非明确知道是关闭，否则照常显示」
   * 处理（`!== false`）：读失败时把功能判成关闭，会让一个本来开着的东西莫名消失，
   * 比多显示一张卡更难排查。设置面板反过来必须区分 `null`——它要显示真实档位，
   * 读不到就禁用开关，不能猜（见 FeaturePanel 的 readFailed）。
   */
  const clusterEnabled = ref<boolean | null>(null)
  /** 管理员是否显式设置过；false 表示生效值由「已纳管节点数」自动判定 */
  const clusterManual = ref(false)
  /** 现有节点数，用于「关掉后有多少台机器的监控会停」的提示 */
  const clusterNodeCount = ref(0)

  /** 并发去重：首屏首页与顶栏可能同时要读，只发一次 */
  let inflight: Promise<boolean> | null = null

  function apply(data: { enabled: boolean; manual: boolean; node_count: number } | undefined) {
    if (!data) return false
    clusterEnabled.value = !!data.enabled
    clusterManual.value = !!data.manual
    clusterNodeCount.value = Number(data.node_count) || 0
    return true
  }

  /** 拉取状态；已读过也重取，返回是否成功（失败时保留上次的值，不做乐观改写） */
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

  /** 首次读取；已有值时不重复请求，供组件在 onMounted 里无脑调用 */
  function ensureLoaded() {
    if (clusterEnabled.value !== null) return Promise.resolve(true)
    return reload()
  }

  /** 保存开关。成功后直接用返回值覆盖本地状态，页面与侧栏立即反映新档位 */
  async function saveCluster(enabled: boolean) {
    const resp = await setClusterFeature(enabled)
    if (!apply(resp.data)) {
      // 后端没回数据（异常响应）时按提交值本地生效，避免开关弹回原位
      clusterEnabled.value = enabled
    }
    return resp
  }

  return { clusterEnabled, clusterManual, clusterNodeCount, reload, ensureLoaded, saveCluster }
})
