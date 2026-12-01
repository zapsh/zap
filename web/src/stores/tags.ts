// SPDX-License-Identifier: AGPL-3.0-only
/**
 * 顶部导航标签。规则：
 *
 * 1. 标签只到二级，标题形如「一级 › 二级」，两级同名只写一次；页内 tab 切换（path 没变）
 *    不产生新标签。分类的默认落点也带二级标题，否则同分类下的标签长得一模一样认不出来。
 * 2. 普通页面在标签栏里始终只有一个：切一级菜单时关掉上一分类那条，同分类内点别的二级菜单
 *    就地改写它（一级标题不动，只换二级标题 / 图标 / path）。
 * 3. 常驻存活页面（`NavTab.alive`）各占独立标签，不参与改写、不随切分类清除，只有用户点 X
 *    才关，关的同时才摘掉它的 keep-alive 缓存。所以标签栏通常是「仪表盘 + 存活页 + 当前页」。
 * 4. 只有仪表盘常驻（不可关，也是标签全关光时的兜底）。刻意不看 `meta.affix`：后端几乎给
 *    所有菜单都标了 affix（历史遗留），照它来标签会全部关不掉。
 * 5. keep-alive 的 include 按**组件 name** 匹配，菜单下发的路由 name（`files-index` 这种）
 *    对不上，所以常规页面切页即重建；常驻页面靠 `ALIVE_CANDIDATES` 登记的组件 name 命中缓存。
 *
 * 状态只在内存里：刷新回到「仪表盘 + 当前页」，不跨会话持久化。
 */
import { computed, ref } from 'vue'
import { defineStore } from 'pinia'
import type { RouteLocationNormalizedLoaded } from 'vue-router'

/** 常驻标签：仪表盘 */
export const DASHBOARD_PATH = '/dashboard'
/** 仪表盘标题用 i18n key，渲染时由 translateTitle 处理 */
const DASHBOARD_TITLE = 'menu.dashboard'
const DASHBOARD_ICON = 'material-symbols:home'
const DASHBOARD_NAME = 'Dashboard'

/**
 * 可设为「常驻存活」的候选页面：`component` 必须是视图里显式声明的组件 name，
 * 否则 keep-alive 匹配不上（见文件头第 5 条）。`labelKey` 供偏好设置弹层展示。
 */
export interface AliveCandidate {
  path: string
  component: string
  labelKey: string
}

export const ALIVE_CANDIDATES: readonly AliveCandidate[] = [
  { path: '/files/index', component: 'FileManager', labelKey: 'prefs.pages.files' },
  { path: '/terminal/index', component: 'Terminal', labelKey: 'prefs.pages.terminal' },
  { path: '/site/index', component: 'SiteIndex', labelKey: 'prefs.pages.site' },
  { path: '/backup/index', component: 'BackupIndex', labelKey: 'prefs.pages.backup' },
  { path: '/server-status/index', component: 'ServerStatusIndex', labelKey: 'prefs.pages.serverStatus' },
  { path: '/server/system', component: 'ServerSystem', labelKey: 'prefs.pages.serverSystem' },
  { path: '/server/network', component: 'ServerNetwork', labelKey: 'prefs.pages.serverNetwork' },
  { path: '/server/env', component: 'ServerEnv', labelKey: 'prefs.pages.serverEnv' },
  { path: '/system/automation', component: 'AutomationScripts', labelKey: 'prefs.pages.automation' },
  { path: '/system/access', component: 'SystemAccess', labelKey: 'prefs.pages.access' },
  { path: '/system/zap-config', component: 'ZapConfig', labelKey: 'prefs.pages.zapConfig' },
  { path: '/dev/app-script-guide', component: 'DevAppScriptGuide', labelKey: 'prefs.pages.appScriptGuide' },
]

/** 偏好存储键：只存本地 localStorage，不上服务器 */
const ALIVE_PAGES_LS_KEY = 'zap_alive_pages'
/** 默认常驻：文件管理 + 终端（偏好设置弹层里给这两项加「默认」标记） */
export const DEFAULT_ALIVE_PATHS: readonly string[] = ['/files/index', '/terminal/index']

/** 从 localStorage 读用户偏好；只保留合法候选，手改塞进来的垃圾路径直接过滤掉 */
function loadAlivePaths(): string[] {
  try {
    const raw = localStorage.getItem(ALIVE_PAGES_LS_KEY)
    if (!raw) return [...DEFAULT_ALIVE_PATHS]
    const parsed: unknown = JSON.parse(raw)
    if (!Array.isArray(parsed)) return [...DEFAULT_ALIVE_PATHS]
    return parsed.filter(
      (p): p is string =>
        typeof p === 'string' && ALIVE_CANDIDATES.some((c) => c.path === p),
    )
  } catch {
    return [...DEFAULT_ALIVE_PATHS]
  }
}

export interface NavTab {
  /** 唯一键，也是跳转目标：不含 query，同一页面带不同 query 视作同一个标签 */
  path: string
  /** 路由 name，也进 keep-alive 白名单；但 include 按组件 name 匹配，见文件头第 5 条 */
  name?: string
  /** 标题原文（i18n key 或后端下发的中文），渲染时过 translateTitle */
  title: string
  /** 二级标签的父级标题，渲染成「一级 › 二级」 */
  parentTitle?: string
  icon?: string
  /** 所属主分类（`matched[0].path`），建标签时记下；存活页面标签跨分类保留 */
  group: string
  /** 是否可关闭：仅常驻标签为 false */
  closable: boolean
  /** 常驻存活页面的标签：不参与自动关闭与就地改写，只有用户点 X 才关（缓存同时释放） */
  alive?: boolean
}

function dashboardTab(): NavTab {
  return {
    path: DASHBOARD_PATH,
    name: DASHBOARD_NAME,
    title: DASHBOARD_TITLE,
    icon: DASHBOARD_ICON,
    group: '/',
    closable: false,
  }
}

/** 拼「一级 › 二级」：同名只留一份，自身标题缺失时退回一级 */
function tabTitles(groupTitle: string, ownTitle: string): { title: string; parentTitle?: string } {
  if (!ownTitle) return { title: groupTitle }
  if (!groupTitle || groupTitle === ownTitle) return { title: ownTitle }
  return { title: ownTitle, parentTitle: groupTitle }
}

export const useTagsStore = defineStore('tags', () => {
  const tabs = ref<NavTab[]>([dashboardTab()])
  /** 当前主分类（`matched[0].path`）；空串表示还没进过任何分类 */
  const group = ref('')

  /** 刷新页面时临时摘出白名单的组件 name，见 suspendCache */
  const suspended = ref<string[]>([])

  /** 常驻存活页面集合（仅存本浏览器 localStorage），由偏好设置弹层写入 */
  const alivePaths = ref<string[]>(loadAlivePaths())

  /** 偏好 → 生效映射：path → 组件 name（keep-alive include 按组件 name 匹配） */
  const aliveMap = computed<Record<string, string>>(() => {
    const m: Record<string, string> = {}
    for (const c of ALIVE_CANDIDATES) {
      if (alivePaths.value.includes(c.path)) m[c.path] = c.component
    }
    return m
  })

  /** 保存偏好并同步已打开标签的 alive 标记：取消的摘掉，新勾选且开着的补上 */
  function setAlivePages(paths: string[]) {
    alivePaths.value = [...paths]
    try {
      localStorage.setItem(ALIVE_PAGES_LS_KEY, JSON.stringify(alivePaths.value))
    } catch {
      // localStorage 写满 / 被禁用：偏好仍在本会话内生效
    }
    tabs.value.forEach((t) => {
      if (t.closable) t.alive = !!aliveMap.value[t.path]
    })
  }

  /**
   * keep-alive 白名单：开着的标签 name + 存活页的组件 name，再减掉刷新时临时摘掉的。
   * 存活页的缓存与标签绑定：标签在就在，点 X 关掉即释放。
   */
  const cachedNames = computed(() => {
    const names = new Set<string>()
    tabs.value.forEach((t) => {
      if (t.name) names.add(t.name)
      // 存活页面：路由 name（菜单下发的 `files-index` 这种）和组件 name 对不上，
      // 所以显式补上组件 name，keep-alive 才认得出。
      const alive = aliveMap.value[t.path]
      if (alive) names.add(alive)
    })
    suspended.value.forEach((n) => names.delete(n))
    return [...names]
  })

  /**
   * 把页面的缓存实例临时摘出白名单，返回「放回去」的函数。
   * 常驻页面刷新必须走这套，否则跳 `/redirect` 会复用缓存实例，刷新等于没点。
   * 调用顺序见 TagsView.refresh：摘掉 → 等实例销毁 → 跳中转页 → 放回去
   * （放早了老实例被重新缓存，放晚了新实例进不了缓存）。
   */
  function suspendCache(path: string): () => void {
    const name = aliveMap.value[path] ?? tabs.value.find((t) => t.path === path)?.name
    if (!name) return () => {}
    suspended.value = [...suspended.value, name]
    return () => {
      suspended.value = suspended.value.filter((n) => n !== name)
    }
  }

  /**
   * 按当前路由同步标签，布局层每次导航后调用（标签栏唯一入口）：
   * 换分类关掉上一分类的当前页标签（仪表盘与存活页保留）；存活页各占独立标签；
   * 普通页面复用同一个标签就地改写。已存在的标签只是激活切换，不改动。
   */
  function sync(route: RouteLocationNormalizedLoaded) {
    const path = route.path
    // `/redirect/xxx` 是「刷新当前页」的中转路由，会立刻 replace 回去，不该留下标签
    if (path.startsWith('/redirect')) return

    const first = route.matched[0]
    const currentGroup = first?.path || path

    if (currentGroup !== group.value) {
      // 换主分类：上一分类的「当前页」标签关掉，但仪表盘和存活页面的标签都留着
      tabs.value = tabs.value.filter((t) => !t.closable || t.alive)
      group.value = currentGroup
    }

    // 已经开着这个标签了：只是激活切换，不改动
    if (tabs.value.some((t) => t.path === path)) return

    const isDashboard = path === DASHBOARD_PATH
    const isAlive = !isDashboard && !!aliveMap.value[path]
    const titles = tabTitles((first?.meta?.title as string) || '', (route.meta.title as string) || '')
    const name = typeof route.name === 'string' ? route.name : undefined
    const icon = isDashboard ? DASHBOARD_ICON : (route.meta.icon as string | undefined)

    // 存活页面：独立标签，不参与就地改写，一直留在标签栏直到用户点 X 关闭
    if (isAlive) {
      tabs.value.push({
        path,
        name,
        title: titles.title,
        parentTitle: titles.parentTitle,
        icon,
        group: currentGroup,
        closable: true,
        alive: true,
      })
      sortTabs()
      return
    }

    // 普通页面：只留一个「当前页」标签，再点别的二级菜单时就地改写它，
    // 一级标题（parentTitle）保持不变，只变二级标题、图标和 path。
    const current = tabs.value.find((t) => t.closable && !t.alive)
    if (!isDashboard && current) {
      current.path = path
      current.name = name
      current.title = titles.title
      current.parentTitle = titles.parentTitle
      current.icon = icon
      return
    }

    tabs.value.push({
      path,
      name,
      title: isDashboard ? DASHBOARD_TITLE : titles.title,
      parentTitle: isDashboard ? undefined : titles.parentTitle,
      icon,
      group: currentGroup,
      closable: !isDashboard,
      alive: false,
    })

    sortTabs()
  }

  /** 常驻标签永远排在最前（仪表盘在最左） */
  function sortTabs() {
    tabs.value.sort((a, b) => Number(a.closable) - Number(b.closable))
  }

  /**
   * 关闭标签；关的若是当前页，返回该跳去的相邻标签。
   * store 不碰 router，免得和路由守卫绕成循环依赖。
   */
  function close(path: string, activePath: string): string | null {
    const idx = tabs.value.findIndex((t) => t.path === path)
    if (idx < 0 || !tabs.value[idx].closable) return null

    tabs.value.splice(idx, 1)
    if (path !== activePath) return null

    const next = tabs.value[idx] || tabs.value[idx - 1] || tabs.value[0]
    return next ? next.path : DASHBOARD_PATH
  }

  function closeOthers(path: string) {
    tabs.value = tabs.value.filter((t) => !t.closable || t.path === path)
  }

  /** 关闭所有可关标签，返回兜底跳转目标 */
  function closeAll(): string {
    tabs.value = tabs.value.filter((t) => !t.closable)
    return DASHBOARD_PATH
  }

  /** 登出 / 换账号：回到只有常驻标签的初始态 */
  function reset() {
    tabs.value = [dashboardTab()]
    group.value = ''
  }

  return {
    tabs,
    group,
    cachedNames,
    alivePaths,
    setAlivePages,
    sync,
    suspendCache,
    close,
    closeOthers,
    closeAll,
    reset,
  }
})
