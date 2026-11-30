// SPDX-License-Identifier: AGPL-3.0-only
import { onBeforeUnmount, onMounted, ref, watch, type Ref } from 'vue'

/**
 * 仪表盘类页面的自动轮询：固定间隔 + 手动刷新 + 页面隐藏时自动暂停。
 *
 * 首页指标以前只在 `onMounted` 拉一次，用户挂着标签页看一天还是旧数字；
 * 直接 `setInterval` 又会在后台标签页里空跑（`/system/status` 要读库、算进程）。
 * 这里把「切走就停、切回立刻补一次」收敛成一个开关，调用方只管写取数逻辑。
 */
export function useAutoRefresh(
  fetcher: () => Promise<void> | void,
  seconds = 5,
  options: { immediate?: boolean } = {},
): { enabled: Ref<boolean>; lastUpdated: Ref<number>; refresh: () => Promise<void> } {
  /** 与页面上的「自动刷新」开关双向绑定 */
  const enabled = ref(true)
  /** 最近一次成功取数的毫秒时间戳；0 表示还没取过 */
  const lastUpdated = ref(0)
  let timer: ReturnType<typeof setInterval> | undefined
  let running = false

  function stop() {
    if (timer) {
      clearInterval(timer)
      timer = undefined
    }
  }

  function start() {
    stop()
    if (!enabled.value || typeof document === 'undefined' || document.hidden) return
    timer = setInterval(() => void tick(), seconds * 1000)
  }

  async function tick() {
    // 慢响应叠加定时器会并发打同一个接口；上一轮没结束就跳过这一轮
    if (running) return
    running = true
    try {
      await fetcher()
      lastUpdated.value = Date.now()
    } finally {
      running = false
    }
  }

  function onVisibility() {
    if (document.hidden) stop()
    else {
      void tick()
      start()
    }
  }

  async function refresh() {
    await tick()
  }

  watch(enabled, (on) => {
    if (on) {
      void tick()
      start()
    } else {
      stop()
    }
  })

  onMounted(() => {
    if (options.immediate !== false) void tick()
    start()
    document.addEventListener?.('visibilitychange', onVisibility)
  })

  onBeforeUnmount(() => {
    stop()
    document.removeEventListener?.('visibilitychange', onVisibility)
  })

  return { enabled, lastUpdated, refresh }
}
