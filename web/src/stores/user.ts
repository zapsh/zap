// SPDX-License-Identifier: AGPL-3.0-only
import { defineStore } from 'pinia'
import { ref, computed } from 'vue'
import { login, getUserInfo, logout as logoutApi } from '@/api/user'
import { useTagsStore } from '@/stores/tags'
import { setToken, removeToken, setTokenExpire, getToken, getTokenExpire } from '@/utils/auth'
import { setNodeContext } from '@/utils/base'
import { ElMessage } from 'element-plus'
import { t } from '@/i18n'

/** 默认头像：内联 SVG。面板可能跑在纯内网，引用外网图片会加载失败 */
const DEFAULT_AVATAR =
  'data:image/svg+xml,' +
  encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024">' +
      '<circle cx="512" cy="512" r="512" fill="#d9d9d9"/>' +
      '<circle cx="512" cy="380" r="150" fill="#ffffff"/>' +
      '<path d="M512 570c-143 0-260 90-282 207-9 47 21 87 70 87h424c49 0 79-40 70-87-22-117-139-207-282-207z" fill="#ffffff"/>' +
      '</svg>',
  )

export const useUserStore = defineStore(
  'user',
  () => {
    const token = ref('')
    const userId = ref<number>(0)
    const name = ref('')
    const avatar = ref('')
    const roles = ref<string[]>([])
    const permissions = ref<string[]>([])
    /** 当前账号类型：0=普通用户/客户 / 1=成员（子账号，共享父账号的家目录与系统账号） */
    const userKind = ref<number>(0)
    /** 只读账号：共享可见但不可改（后端只放行查看类权限点） */
    const readOnly = ref<boolean>(false)
    const email = ref('')
    const phone = ref('')
    const nickname = ref('')

    /** 代登录（一键登录客户面板）状态：实时读 sessionStorage 推导，不进持久化，
     *  免得被 persist 插件覆盖；关掉标签页即自然失效 */
    const SUDO_PREV_KEY = 'Zap-Sudo-Prev'
    const readSudoPrev = (): {
      token?: string
      expire?: number
      username?: string
      target?: string
    } | null => {
      try {
        return JSON.parse(sessionStorage.getItem(SUDO_PREV_KEY) || 'null')
      } catch {
        return null
      }
    }
    const sudoMode = computed(() => !!readSudoPrev())
    const sudoUsername = computed(() => {
      const p = readSudoPrev()
      return p?.target || p?.username || ''
    })

    /** 进入代登录：先把操作员会话存进 sessionStorage，再切到目标客户令牌。
     *  两层 token 都要写，刷新后才是目标视角 */
    function startSudo(newToken: string, newExpire: number, targetUsername: string) {
      const prev = {
        token: getToken(),
        expire: getTokenExpire(),
        username: name.value,
        target: targetUsername,
      }
      sessionStorage.setItem(SUDO_PREV_KEY, JSON.stringify(prev))
      setToken(newToken)
      setTokenExpire(newExpire)
      token.value = newToken
    }

    /** 退出代登录：恢复操作员会话 */
    function stopSudo() {
      const raw = sessionStorage.getItem(SUDO_PREV_KEY)
      if (raw) {
        try {
          const p = JSON.parse(raw)
          if (p.token) {
            setToken(p.token)
            if (p.expire) {
              setTokenExpire(Math.max(0, (p.expire - Date.now()) / 1000))
            }
            token.value = p.token
          }
        } catch {
          /* 解析失败不阻断退出 */
        }
        sessionStorage.removeItem(SUDO_PREV_KEY)
      }
    }

    const userInfo = computed(() => ({
      id: userId.value,
      name: name.value || t('app.user'),
      username: name.value || t('app.user'),
      nickname: nickname.value || name.value || t('app.user'),
      avatar: avatar.value || DEFAULT_AVATAR,
      roles: roles.value,
      permissions: permissions.value,
      /** 账号类型：成员（子账号）不能再建成员，也不显示部分账号级功能 */
      user_kind: userKind.value,
      /** 只读账号：页面可据此隐藏写操作，后端也会直接拒绝 */
      read_only: readOnly.value,
      email: email.value || '',
      phone: phone.value || '',
      introduction: t('app.welcome'),
    }))

    async function loginAction(userInfo: { username: string; password: string }) {
      try {
        const res = await login(userInfo)
        if (res.access_token) {
          token.value = res.access_token
          setToken(res.access_token)
          setTokenExpire(res.expire_in)
          return Promise.resolve(res)
        }
        return Promise.reject(new Error(t('app.loginFailed')))
      } catch (error) {
        return Promise.reject(error)
      }
    }

    async function getInfoAction() {
      try {
        const res = await getUserInfo()
        if (res) {
          userId.value = res.data.id ?? 0
          name.value = res.data.username
          nickname.value = res.data.nickname
          avatar.value = res.data.avatar
          roles.value = res.data.roles
          permissions.value = res.data.permissions
          userKind.value = res.data.user_kind ?? 0
          readOnly.value = res.data.read_only ?? false
          email.value = res.data.email ?? ''
          phone.value = res.data.phone ?? ''
          return Promise.resolve(res)
        }
        return Promise.reject(new Error(t('app.fetchUserFailed')))
      } catch (error) {
        return Promise.reject(error)
      }
    }

    /**
     * 清理上一账号的动态路由与菜单，否则同会话换账号时 guard 会因残留菜单放行，
     * 低权限账号看到高权限菜单。动态 import 是为规避 user → router/permission 的循环依赖。
     */
    async function clearDynamicRoutes() {
      try {
        const [{ resetRouter }, { usePermissionStore }] = await Promise.all([
          import('@/router'),
          import('@/stores/permission'),
        ])
        usePermissionStore().setRoutes([])
        // 标签栏也清空：否则换账号后会残留上一个账号的页面路径
        useTagsStore().reset()
        resetRouter()
      } catch {
        // 清理失败不影响登出本身
      }
    }

    async function logout() {
      try {
        await logoutApi()
        await clearDynamicRoutes()
        token.value = ''
        userId.value = 0
        name.value = ''
        nickname.value = ''
        avatar.value = ''
        email.value = ''
        roles.value = []
        permissions.value = []
        userKind.value = 0
        readOnly.value = false
        // 接管态存在 sessionStorage，不清就跨会话残留：重新登录后请求仍打向那台节点，
        // 受控端一换 Token 就成了「登录成功 → 401 → 踢回登录页」的死循环。
        setNodeContext(null)
        removeToken()
        ElMessage({ type: 'success', message: t('app.logoutSuccess') })
        return Promise.resolve()
      } catch (error) {
        return Promise.reject(error)
      }
    }

    /** 只清本地态，不调后端（路由守卫取身份失败时走这里） */
    async function resetToken() {
      await clearDynamicRoutes()
      token.value = ''
      userId.value = 0
      name.value = ''
      nickname.value = ''
      avatar.value = ''
      email.value = ''
      roles.value = []
      permissions.value = []
      userKind.value = 0
      readOnly.value = false
      // 同上：不退出接管，下次登录仍打向那台凭据已失效的节点
      setNodeContext(null)
      removeToken()
      return Promise.resolve()
    }

    return {
      token,
      userId,
      name,
      avatar,
      roles,
      permissions,
      readOnly,
      userInfo,
      sudoMode,
      sudoUsername,
      login: loginAction,
      getInfoAction,
      logout,
      resetToken,
      startSudo,
      stopSudo,
    }
  },
  // 只持久化登录态；代登录态由 computed 实时读 sessionStorage 推导，不进 $state
  { persist: true },
)
