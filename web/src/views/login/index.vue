<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script setup lang="ts">
import { ref, reactive, computed, nextTick, onMounted } from 'vue'
import { useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { useUserStore } from '@/stores/user'
import { useLocale } from '@/composables/useLocale'
import { themeMode, setThemeMode, type ThemeMode } from '@/composables/useTheme'
import { setNodeContext } from '@/utils/base'
import type { FormInstance, FormRules, InputOtpInstance } from 'element-plus'
import type { LoginForm } from '@/types/user'
import { ElectricBoltOutline, Lock, Monitor, Moon, Sunny, User } from '@/icons'

const router = useRouter()
const userStore = useUserStore()
const { t } = useI18n()

// 登录页也要能切语言：英文用户第一次进来不该只看到中文
const { locale, options: localeOptions, change: changeLocale } = useLocale()

// 登录页没有顶栏，补一个主题切换，方便深色用户不用登录后再改
const themeOrder: ThemeMode[] = ['light', 'dark', 'auto']
const themeIcon = computed(() => {
  if (themeMode.value === 'dark') return Moon
  if (themeMode.value === 'auto') return Monitor
  return Sunny
})
const themeText = computed(() => {
  if (themeMode.value === 'dark') return t('layout.themeDark')
  if (themeMode.value === 'auto') return t('layout.themeAuto')
  return t('layout.themeLight')
})
function cycleTheme() {
  const next = themeOrder[(themeOrder.indexOf(themeMode.value) + 1) % themeOrder.length]
  setThemeMode(next)
}

const year = new Date().getFullYear()

// 登录表单
const loginForm = reactive<LoginForm>({
  username: '',
  password: '',
  totp_code: '',
})

// 两步验证（TOTP）第二步是否可见：第二步是独立视图，不再挤在账号密码下方
const showTotp = ref(false)
const totpInputRef = ref<InputOtpInstance>()

// 表单校验规则
const validatePassword = (_rule: any, value: string, callback: any) => {
  if (!value) {
    callback(new Error(t('login.passwordRequired')))
  } else if (value.length < 6) {
    callback(new Error(t('login.passwordTooShort')))
  } else if (value.length > 128) {
    callback(new Error(t('login.passwordTooLong')))
  } else {
    callback()
  }
}

// 用 computed：切换语言时校验提示跟着变（reactive 只在 setup 时求值一次）
const loginRules = computed<FormRules>(() => ({
  username: [
    { required: true, message: t('login.usernameRequired'), trigger: 'blur' },
    { min: 2, max: 50, message: t('login.usernameLength'), trigger: 'blur' },
  ],
  password: [{ required: true, validator: validatePassword, trigger: 'blur' }],
  totp_code: [{ pattern: /^\d{6}$/, message: t('login.totpRequired'), trigger: 'blur' }],
}))

const loginFormRef = ref<FormInstance>()
const loading = ref(false)

// 进入登录页自动聚焦用户名（登录过期跳转/刷新后重新挂载时，方便直接输入）
const usernameInputRef = ref()
const passwordInputRef = ref()
onMounted(() => {
  // 登录页永远属于主控。残留的接管上下文（sessionStorage）不清，登录成功后的
  // /user/info、/system/menus 仍会打向那台机器——受控端一旦删掉 API Token，
  // 就变成「登录 → 401 → 踢回登录页」的死循环，面板再也进不去。
  setNodeContext(null)
  nextTick(() => usernameInputRef.value?.focus())
})

// 大写锁定提示：Caps Lock 开着时密码很容易输错，且看不到字符难以自查
const capsLockOn = ref(false)
function syncCapsLock(e: KeyboardEvent) {
  capsLockOn.value = e.getModifierState?.('CapsLock') ?? false
}

// 第二步返回重输密码：不清用户名，减少重复输入
function backToPassword() {
  showTotp.value = false
  loginForm.totp_code = ''
  loginForm.password = ''
  loginFormRef.value?.clearValidate()
  nextTick(() => passwordInputRef.value?.focus())
}

// 登录方法（两步验证：密码正确但未提交验证码时进入第二步）
const handleLogin = async (formEl: FormInstance | undefined) => {
  if (!formEl || loading.value) return

  // 已进入第二步时必须先填写验证码
  if (showTotp.value && !/^\d{6}$/.test(loginForm.totp_code || '')) {
    ElMessage.warning(t('login.totpRequired'))
    totpInputRef.value?.focus()
    return
  }

  await formEl.validate(async (valid) => {
    if (valid) {
      loading.value = true
      try {
        await userStore.login(loginForm)

        // 获取用户信息（包含角色和权限）
        await userStore.getInfoAction()

        ElMessage.success(t('login.success'))
        router.push({ path: '/' })
      } catch (error: any) {
        // 密码正确但账号已启用两步验证 → 切到两步验证视图
        if (error?.code === 1002) {
          showTotp.value = true
          loginForm.totp_code = ''
          nextTick(() => totpInputRef.value?.focus())
          return
        }
        ElMessage.error(error.message || t('login.failed'))
        if (showTotp.value) {
          // 第二步失败（如验证码错误）：保留验证码框，仅清空验证码
          loginForm.totp_code = ''
          totpInputRef.value?.focus()
        } else {
          loginForm.password = ''
          if (formEl) {
            formEl.clearValidate('password')
          }
        }
      } finally {
        loading.value = false
      }
    }
  })
}
</script>

<template>
  <div class="login-page">
    <!-- Aurora 背景 + 细网格：纯装饰，对屏幕阅读器隐藏 -->
    <div class="login-bg" aria-hidden="true">
      <span class="blob blob-1" />
      <span class="blob blob-2" />
      <span class="blob blob-3" />
      <span class="grid" />
    </div>

    <button
      type="button"
      class="theme-toggle"
      :title="`${t('layout.theme')}：${themeText}`"
      :aria-label="`${t('layout.theme')}：${themeText}`"
      @click="cycleTheme"
    >
      <el-icon :size="16"><component :is="themeIcon" /></el-icon>
    </button>

    <!-- 居中登录区 -->
    <main class="login-main">
      <section class="login-card">
        <span class="card-logo">
          <el-icon :size="24"><ElectricBoltOutline /></el-icon>
        </span>
        <h3 class="title">{{ showTotp ? t('login.totpTitle') : t('login.welcome') }}</h3>

        <el-form
          ref="loginFormRef"
          :model="loginForm"
          :rules="loginRules"
          class="login-form"
          autocomplete="on"
          label-position="top"
          @submit.prevent
        >
          <template v-if="!showTotp">
            <el-form-item prop="username" :label="t('login.username')">
              <el-input
                ref="usernameInputRef"
                v-model="loginForm.username"
                :placeholder="t('login.username')"
                type="text"
                size="large"
                tabindex="1"
                autocomplete="username"
                :disabled="loading"
                @keyup.enter="passwordInputRef?.focus()"
              >
                <template #prefix>
                  <el-icon><User /></el-icon>
                </template>
              </el-input>
            </el-form-item>

            <el-form-item prop="password" :label="t('login.password')">
              <el-input
                ref="passwordInputRef"
                v-model="loginForm.password"
                :placeholder="t('login.password')"
                type="password"
                size="large"
                tabindex="2"
                autocomplete="current-password"
                show-password
                :disabled="loading"
                @keydown="syncCapsLock"
                @keyup="syncCapsLock"
                @blur="capsLockOn = false"
                @keyup.enter="handleLogin(loginFormRef)"
              >
                <template #prefix>
                  <el-icon><Lock /></el-icon>
                </template>
              </el-input>
              <div v-if="capsLockOn" class="capslock-tip" role="status">
                {{ t('login.capsLockTip') }}
              </div>
            </el-form-item>
          </template>

          <template v-else>
            <el-form-item prop="totp_code" :label="t('login.totpCode')" class="totp-item">
              <el-input-otp
                ref="totpInputRef"
                v-model="loginForm.totp_code"
                :maxlength="6"
                format="number"
                class="totp-input"
                :disabled="loading"
                @complete="handleLogin(loginFormRef)"
              />
              <div class="totp-tip">{{ t('login.totpTip') }}</div>
            </el-form-item>
          </template>

          <el-button
            class="submit-btn"
            :loading="loading"
            type="primary"
            size="large"
            @click="handleLogin(loginFormRef)"
          >
            {{ showTotp ? t('login.totpSubmit') : t('login.submit') }}
          </el-button>

          <div v-if="showTotp" class="back-row">
            <button type="button" class="back-link" @click="backToPassword">
              {{ t('login.backToPassword') }}
            </button>
          </div>
        </el-form>
      </section>

      <!-- 语言切换：放在登录卡片下方，英文用户第一次进来也能看懂 -->
      <div class="locale-switch" role="group" :aria-label="t('layout.language')">
        <button
          v-for="item in localeOptions"
          :key="item.value"
          type="button"
          class="locale-item"
          :class="{ active: locale === item.value }"
          :aria-pressed="locale === item.value"
          @click="changeLocale(item.value)"
        >
          {{ item.label }}
        </button>
      </div>

      <footer class="login-footer">© {{ year }} ZAP</footer>
    </main>
  </div>
</template>

<style lang="scss" scoped>
.login-page {
  /* 背景与投影参数集中在变量里，深色模式只需覆盖这一组，不动结构 */
  --login-aurora-1: rgba(64, 158, 255, 0.22);
  --login-aurora-2: rgba(34, 211, 238, 0.16);
  --login-aurora-3: rgba(129, 140, 248, 0.16);
  --login-grid-line: rgba(100, 116, 139, 0.09);
  --login-card-shadow: 0 24px 70px rgba(15, 23, 42, 0.1);
  --login-logo-shadow: 0 10px 26px rgba(30, 111, 240, 0.32);

  position: relative;
  min-height: 100vh;
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 48px 24px;
  overflow: hidden;
  background-color: var(--el-fill-color-light);
}

html.dark .login-page {
  --login-aurora-1: rgba(37, 99, 235, 0.3);
  --login-aurora-2: rgba(8, 145, 178, 0.22);
  --login-aurora-3: rgba(109, 40, 217, 0.24);
  --login-grid-line: rgba(148, 163, 184, 0.07);
  --login-card-shadow: 0 24px 70px rgba(0, 0, 0, 0.55);
  --login-logo-shadow: 0 10px 26px rgba(0, 0, 0, 0.45);

  background-color: var(--el-bg-color-page);
}

/* ── Aurora 背景 ────────────────────────────────── */
.login-bg {
  position: absolute;
  inset: 0;
  pointer-events: none;

  .blob {
    position: absolute;
    border-radius: 50%;
    animation: drift 18s ease-in-out infinite alternate;
  }

  .blob-1 {
    width: 760px;
    height: 760px;
    top: -260px;
    right: -180px;
    background: radial-gradient(circle, var(--login-aurora-1) 0%, transparent 68%);
  }

  .blob-2 {
    width: 680px;
    height: 680px;
    bottom: -280px;
    left: -220px;
    background: radial-gradient(circle, var(--login-aurora-2) 0%, transparent 68%);
    animation-delay: -6s;
  }

  .blob-3 {
    width: 520px;
    height: 520px;
    top: 38%;
    left: 52%;
    background: radial-gradient(circle, var(--login-aurora-3) 0%, transparent 70%);
    animation-delay: -12s;
  }

  /* 细网格只在中心区域显现，四周淡出，避免背景喧宾夺主 */
  .grid {
    position: absolute;
    inset: 0;
    background-image:
      linear-gradient(var(--login-grid-line) 1px, transparent 1px),
      linear-gradient(90deg, var(--login-grid-line) 1px, transparent 1px);
    background-size: 44px 44px;
    mask-image: radial-gradient(ellipse at center, #000 0%, transparent 72%);
  }
}

@keyframes drift {
  from {
    transform: translate3d(0, 0, 0) scale(1);
  }
  to {
    transform: translate3d(-40px, 32px, 0) scale(1.08);
  }
}

/* ── 表单区 ─────────────────────────────────────── */
.login-main {
  position: relative;
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  padding: 48px 24px;
}

.theme-toggle {
  position: absolute;
  top: 20px;
  right: 20px;
  z-index: 1;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 34px;
  height: 34px;
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 10px;
  background: var(--el-bg-color);
  color: var(--el-text-color-secondary);
  cursor: pointer;
  transition:
    color 0.2s,
    border-color 0.2s;

  &:hover {
    color: var(--el-color-primary);
    border-color: var(--el-color-primary-light-5);
  }
}

.locale-switch {
  display: flex;
  gap: 14px;
  margin-top: 22px;
  font-size: 13px;

  .locale-item {
    padding: 0;
    border: none;
    background: none;
    font: inherit;
    cursor: pointer;
    color: var(--el-text-color-secondary);
    user-select: none;
    transition: color 0.2s;

    &:hover {
      color: var(--el-color-primary);
    }

    &.active {
      color: var(--el-color-primary);
      font-weight: 600;
    }
  }
}

.login-footer {
  margin-top: 14px;
  font-size: 12px;
  color: var(--el-text-color-secondary);
  opacity: 0.85;
}

.login-card {
  width: 420px;
  max-width: 100%;
  padding: 44px 40px 36px;
  background: var(--el-bg-color);
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 14px;
  box-shadow: var(--login-card-shadow);
  text-align: center;
  animation: card-in 0.35s ease-out;

  .card-logo {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 52px;
    height: 52px;
    margin-bottom: 18px;
    border-radius: 14px;
    color: #fff;
    background: linear-gradient(140deg, var(--el-color-primary), #1b6ff0);
    box-shadow: var(--login-logo-shadow);
  }

  .title {
    margin: 14px 0 28px;
    font-size: 24px;
    font-weight: 700;
    letter-spacing: 0.3px;
    color: var(--el-text-color-primary);
  }

  .login-form {
    text-align: left;

    /* 视觉沿用 placeholder-only，但保留 label 供屏幕阅读器关联输入框 */
    :deep(.el-form-item__label) {
      position: absolute;
      width: 1px;
      height: 1px;
      padding: 0;
      margin: -1px;
      overflow: hidden;
      clip: rect(0 0 0 0);
      white-space: nowrap;
      border: 0;
    }

    :deep(.el-input__wrapper) {
      border-radius: 8px;
      transition: box-shadow 0.2s;
    }
  }

  .capslock-tip {
    margin-top: 6px;
    font-size: 12px;
    color: var(--el-color-warning);
  }

  .totp-item {
    :deep(.el-form-item__content) {
      display: block;
    }
  }

  .totp-input {
    width: 100%;

    :deep(.el-input__wrapper) {
      justify-content: center;
    }
  }

  .totp-tip {
    margin-top: 10px;
    font-size: 12px;
    color: var(--el-text-color-secondary);
    line-height: 1.5;
    text-align: left;
  }

  .submit-btn {
    width: 100%;
    margin-top: 6px;
    border-radius: 8px;
  }

  .back-row {
    margin-top: 14px;
    text-align: center;
  }

  .back-link {
    padding: 0;
    border: none;
    background: none;
    font-size: 13px;
    color: var(--el-color-primary);
    cursor: pointer;

    &:hover {
      text-decoration: underline;
    }
  }
}

@keyframes card-in {
  from {
    opacity: 0;
    transform: translateY(14px);
  }
  to {
    opacity: 1;
    transform: translateY(0);
  }
}

/* 小屏：收窄卡片内边距，给输入区留出更多可用宽度 */
@media (max-width: 480px) {
  .login-page {
    padding: 24px 12px;
  }

  .login-main {
    padding: 24px 12px;
  }

  .login-card {
    padding: 32px 22px 26px;

    .title {
      font-size: 21px;
    }
  }

  .theme-toggle {
    top: 12px;
    right: 12px;
  }
}

/* 尊重系统「减少动态效果」：关闭入场与背景漂移动画 */
@media (prefers-reduced-motion: reduce) {
  .login-card {
    animation: none;
  }

  .login-bg .blob {
    animation: none;
  }
}
</style>
