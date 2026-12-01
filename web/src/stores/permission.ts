// SPDX-License-Identifier: AGPL-3.0-only
import { defineStore } from 'pinia'
import type { RouteRecordRaw } from 'vue-router'
import { asyncRoutes } from '@/router'
import { getMenuTree, getMenusRevision } from '@/api/menu'
import { menuTreeToRoutes } from '@/utils/menu-to-routes'

/** 取可见菜单指纹；接口不可用时返回空串（留给下一次比对，不阻塞建路由） */
async function safeRevision(): Promise<string> {
  try {
    const resp = await getMenusRevision()
    return String(resp.data?.revision ?? '')
  } catch {
    return ''
  }
}

/** 路由未标 meta.roles 视为不限制 */
function hasPermission(roles: string[], route: RouteRecordRaw) {
  if (route.meta?.roles) {
    return roles.some((role) => (route.meta?.roles as string[]).includes(role))
  }
  return true
}

/** 按角色递归过滤本地异步路由表（仅供下面的回退分支用） */
export function filterAsyncRoutes(routes: RouteRecordRaw[], roles: string[]) {
  const res: RouteRecordRaw[] = []

  routes.forEach((route) => {
    const tmp = { ...route }
    if (hasPermission(roles, tmp)) {
      if (tmp.children) {
        tmp.children = filterAsyncRoutes(tmp.children, roles)
      }
      res.push(tmp)
    }
  })

  return res
}

export const usePermissionStore = defineStore('permission', {
  state: () => ({
    routes: [] as RouteRecordRaw[],
    addRoutes: [] as RouteRecordRaw[],
    menus: [] as RouteRecordRaw[],
    /** 建路由那一刻的可见菜单指纹（后端能力 / 授权变化时随之变） */
    revision: '',
  }),
  actions: {
    setRoutes(routes: RouteRecordRaw[]) {
      this.addRoutes = routes
      this.routes = routes
      this.menus = routes
    },
    async generateRoutes(roles: string[]) {
      try {
        const resp = await getMenuTree()
        // 后端已按角色 + user_menus 例外算好可见菜单，这里不再用 meta.roles 二次过滤：
        // 那只是内置角色的静态标注，会误杀管理员自建角色和用户级例外。
        const accessedRoutes = menuTreeToRoutes(resp.data)

        this.setRoutes(accessedRoutes)
        // 与建路由同一时刻取指纹，守卫据此判断菜单是否变了，用户不必手动刷新
        this.revision = await safeRevision()
        return accessedRoutes
      } catch (error) {
        // 菜单接口不可用：回退到本地路由表
        let accessedRoutes
        if (roles.includes('admin')) {
          accessedRoutes = asyncRoutes || []
        } else {
          accessedRoutes = filterAsyncRoutes(asyncRoutes, roles)
        }

        this.setRoutes(accessedRoutes)
        // 留空指纹，让守卫下次比对时仍能发现后端菜单变了
        this.revision = ''
        return accessedRoutes
      }
    },
  },
})
