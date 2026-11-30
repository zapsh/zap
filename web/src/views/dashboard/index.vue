<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <!-- 布局的 .app-main 已经有 20px 内边距，这里不再叠加 -->
  <div class="dashboard-container">
    <AdminDashboard v-if="isAdmin" />
    <ResellerDashboard v-else-if="isReseller" />
    <UserDashboard v-else />
  </div>
</template>

<script setup lang="ts">
import { computed, defineAsyncComponent, h, ref } from 'vue'
import { useUserStore } from '@/stores/user'

const userStore = useUserStore()

// 角色是登录后异步写入 store 的：快照成常量会让页面永远停在首屏那一份仪表盘
const roles = computed(() => userStore.roles || [])
const isAdmin = computed(() => roles.value.includes('admin'))
const isReseller = computed(() => roles.value.includes('reseller'))

/** 分包加载期间的占位，避免切角色 / 冷启动时整页空白 */
const DashboardSkeleton = {
  name: 'DashboardSkeleton',
  setup() {
    return () =>
      h('div', { class: 'dashboard-skeleton' }, [
        h('div', { class: 'skeleton-row' }),
        h('div', { class: 'skeleton-row short' }),
        h('div', { class: 'skeleton-block' }),
      ])
  },
}

const retryTimes = ref(0)

// 按需分包；chunk 拉取失败（发版后旧 hash 404）先重试一次，仍失败就交回默认错误
const lazyDashboard = (loader: () => Promise<unknown>) =>
  defineAsyncComponent({
    loader: loader as () => Promise<any>,
    loadingComponent: DashboardSkeleton,
    delay: 120,
    onError(err, retry, fail) {
      if (retryTimes.value < 1) {
        retryTimes.value++
        retry()
      } else {
        fail()
      }
    },
  })

const AdminDashboard = lazyDashboard(() => import('@/views/dashboard/admin.vue'))
const ResellerDashboard = lazyDashboard(() => import('@/views/dashboard/reseller.vue'))
const UserDashboard = lazyDashboard(() => import('@/views/dashboard/user.vue'))
</script>

<style scoped>
.dashboard-container {
  min-height: 200px;
}

.dashboard-skeleton {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.skeleton-row,
.skeleton-block {
  border-radius: 8px;
  background: linear-gradient(
    90deg,
    var(--el-fill-color-light) 25%,
    var(--el-fill-color) 37%,
    var(--el-fill-color-light) 63%
  );
  background-size: 400% 100%;
  animation: dashboard-skeleton 1.4s ease infinite;
}

.skeleton-row {
  height: 64px;
}

.skeleton-row.short {
  height: 44px;
}

.skeleton-block {
  height: 180px;
}

@keyframes dashboard-skeleton {
  0% {
    background-position: 100% 50%;
  }
  100% {
    background-position: 0 50%;
  }
}
</style>
