<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <div class="appstore-page">
    <!-- 页内导航：应用商店是单一菜单，已安装 / 我的站点应用都在本页切换 -->
    <div class="view-tabs">
      <nav class="view-pills">
        <button
          v-for="tab in tabs"
          :key="tab.value"
          type="button"
          class="view-pill"
          :class="{ 'is-active': activeTab === tab.value }"
          @click="switchTab(tab.value)"
        >
          {{ tab.label }}
        </button>
      </nav>
      <div class="view-tabs__actions">
        <!-- 任务队列入口：编译/安装是排队的，这里看得到排到哪了 -->
        <el-button size="small" :icon="List" @click="openQueue">
          {{ t('appstore.queueBtn') }}
          <el-tag v-if="activeCount" size="small" type="warning" effect="dark" round>
            {{ activeCount }}
          </el-tag>
        </el-button>
        <el-button v-if="isAdmin" size="small" :icon="Goods" @click="storeDrawerRef?.open()">
          {{ t('appstore.storeManage') }}
        </el-button>
      </div>
    </div>

    <!-- 商店源管理抽屉：状态 / 检查更新 / 同步 / 上传源码包 -->
    <StoreManageDrawer ref="storeDrawerRef" @changed="onStoreChanged" @log="onStoreLog" />

    <!-- 已安装实例（按实例操作：启停 / 卸载） -->
    <InstalledPane
      v-if="activeTab === 'installed'"
      @task="onPaneTask"
      :key="'installed'"
    />
    <InstalledPane v-if="activeTab === 'mine'" scope="mine" @task="onPaneTask" :key="'mine'" />
    <PluginsPane v-if="activeTab === 'plugins'" :key="'plugins'" />

    <!-- 自定义包（仅管理员）：finder 式管理 data/appstore/custom/ + 源码包导入 -->
    <CustomPackagesPanel v-if="activeTab === 'custom'" :key="'custom'" @changed="onCustomChanged" />

    <!-- 应用商店（全部分类；安装/升级/卸载在组件内完成） -->
    <AppStorePackages
      ref="packagesRef"
      v-if="activeTab === 'store'"
      :on-multi-instance-uninstall="() => (activeTab = 'installed')"
      @open-queue="openQueue"
      @queue-changed="loadQueueCount"
    />

    <!-- 任务队列抽屉：应用商店自己的任务（安装 / 升级 / 脚本 / 仓库同步） -->
    <el-drawer v-model="queueVisible" :title="t('appstore.queueTitle')" size="72%" destroy-on-close>
      <TaskQueuePanel ref="queuePanelRef" kind="appstore" @changed="onQueueChanged" />
    </el-drawer>

    <!-- 日志抽屉（已安装 / 我的 / 插件 面板的任务共用） -->
    <AppStoreLogDrawer ref="logDrawerRef" />
  </div>
</template>

<script setup lang="ts">
import { ref, computed, watch, onMounted } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { Goods, List } from '@/icons'
import { useUserStore } from '@/stores/user'
import TaskQueuePanel from '@/components/TaskQueuePanel.vue'
import { getTasks } from '@/api/task'
import AppStoreLogDrawer from '@/components/AppStoreLogDrawer.vue'
import InstalledPane from '@/views/appstore/installed.vue'
import PluginsPane from '@/views/appstore/plugins.vue'
import StoreManageDrawer from '@/views/appstore/StoreManageDrawer.vue'
import AppStorePackages from '@/views/appstore/AppStorePackages.vue'
import CustomPackagesPanel from '@/views/appstore/CustomPackagesPanel.vue'

const packagesRef = ref<InstanceType<typeof AppStorePackages> | null>(null)

const { t } = useI18n()
const userStore = useUserStore()
const isAdmin = computed(() => userStore.roles.includes('admin'))

/** 页签：站点应用相关（已安装 / 我的）对全员开放；插件管理全员可见
 *  —— 插件只装在系统目录、仅管理员可安装，普通用户只能使用，由插件页内按权限二次把关 */
const tabs = computed<{ value: AppstoreTab; label: string }[]>(() => [
  { value: 'store', label: t('appstore.tabStore') },
  { value: 'installed', label: t('appstore.tabInstalled') },
  { value: 'mine', label: t('appstore.tabMine') },
  { value: 'plugins', label: t('appstore.tabPlugins') },
  // 自定义包管理仅管理员可见（写操作后端也按 admin 把关）
  ...(isAdmin.value ? [{ value: 'custom' as AppstoreTab, label: t('appstore.tabCustom') }] : []),
])

/** 当前页签：store=应用商店；installed=已安装实例；mine=我的站点应用；plugins=插件管理；custom=自定义包 */
const activeTab = ref<AppstoreTab>('store')

// 支持通过 ?tab=plugins 深链到「插件」页签（旧 /dev/plugins 入口重定向到这里）
// 切换页签时把 tab 写回地址栏（replace，不留历史记录），浏览器刷新后停留在当前页签
const route = useRoute()
const router = useRouter()
function syncTabFromQuery() {
  const q = route.query.tab
  if (q === 'store' || q === 'installed' || q === 'mine' || q === 'plugins') {
    activeTab.value = q
  } else if (q === 'custom' && isAdmin.value) {
    activeTab.value = q
  }
}
syncTabFromQuery()
watch(() => route.query.tab, syncTabFromQuery)

type AppstoreTab = 'store' | 'installed' | 'mine' | 'plugins' | 'custom'

function switchTab(v: AppstoreTab) {
  activeTab.value = v
  if (route.query.tab !== v) {
    router.replace({ query: { ...route.query, tab: v } })
  }
}

/** 已安装面板提交任务后，在这里打开日志抽屉（与商店页共用一个抽屉） */
function onPaneTask(runId: string, title: string) {
  logDrawerRef.value?.openDrawer(runId, title)
}

// ── 任务队列入口（顶部按钮，覆盖全部页签）────────────────────
const queueVisible = ref(false)
const queuePanelRef = ref<InstanceType<typeof TaskQueuePanel> | null>(null)
/** 未结束（排队中 + 进行中）的应用商店任务数，用作入口角标 */
const activeCount = ref(0)

async function loadQueueCount() {
  try {
    const res = await getTasks({ kind: 'appstore', status: 'pending,running', page_size: 1 })
    activeCount.value = res.data?.total ?? 0
  } catch {
    // 角标只是提示，失败不打扰主流程
  }
}

function openQueue() {
  queueVisible.value = true
  queuePanelRef.value?.load()
  loadQueueCount()
}

/** 队列里发生写操作（重跑 / 改脚本后重跑）→ 刷新角标 */
function onQueueChanged() {
  loadQueueCount()
}

const logDrawerRef = ref<InstanceType<typeof AppStoreLogDrawer> | null>(null)
const storeDrawerRef = ref<InstanceType<typeof StoreManageDrawer> | null>(null)

/** 商店源抽屉里的异步任务（检查 / 同步）也用同一个日志抽屉展示 */
function onStoreLog(runId: string, title: string) {
  logDrawerRef.value?.openDrawer(runId, title)
}

/** 商店源同步 / 上传后刷新当前商店包列表 */
function onStoreChanged() {
  packagesRef.value?.reload()
}

/** 自定义包变更（保存 / 删除 / 上传）后刷新商店列表：custom 覆盖同名官方包 */
function onCustomChanged() {
  packagesRef.value?.reload()
}

onMounted(() => {
  loadQueueCount()
})
</script>

<style scoped>
.appstore-page {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

/* 页内导航（应用商店单一菜单，已安装 / 我的站点应用在这里切） */
.view-tabs {
  margin: 12px 0 2px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}

/* nav pill 分段导航（与 Docker 页一致的风格） */
.view-pills {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 4px;
  background: var(--el-fill-color-light);
  border-radius: 10px;
  overflow-x: auto;
}

.view-pill {
  padding: 7px 16px;
  border: none;
  border-radius: 8px;
  background: transparent;
  color: var(--el-text-color-regular);
  font-size: 13px;
  white-space: nowrap;
  cursor: pointer;
  transition:
    background 0.2s,
    color 0.2s;
}

.view-pill:hover {
  color: var(--el-color-primary);
}

.view-pill.is-active {
  background: var(--el-color-primary);
  color: #fff;
  font-weight: 500;
}

.view-tabs__actions {
  display: flex;
  align-items: center;
  gap: 8px;
}
</style>
