<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <div class="docker-page">
    <!-- 顶部：环境状态 + 全局操作 -->
    <header class="docker-topbar">
      <div class="docker-topbar__title">
        <el-icon :size="18"><Box /></el-icon>
        <h3>{{ t('docker.title') }}</h3>
        <el-tag size="small" round effect="dark" :type="envType">{{ envText }}</el-tag>
        <el-tag v-if="env && env.daemon && !env.compose" size="small" round effect="plain" type="warning">
          {{ t('docker.env.composeOff') }}
        </el-tag>
      </div>
      <div class="docker-topbar__actions">
        <el-tooltip :content="t('docker.autoRefreshTip')" placement="bottom">
          <el-checkbox v-model="autoRefresh" size="small">{{ t('docker.autoRefresh') }}</el-checkbox>
        </el-tooltip>
        <!-- daemon.json 配置：普通设置 + 配置文件编辑，仅管理员可改 -->
        <el-button v-if="isAdmin" size="small" :icon="Setting" @click="settingsVisible = true">
          {{ t('docker.settings') }}
        </el-button>
        <el-button v-if="isAdmin" size="small" @click="migrateVisible = true">
          {{ t('docker.migrate') }}
        </el-button>
        <el-button size="small" :icon="Refresh" @click="reload">{{ t('docker.refresh') }}</el-button>
      </div>
    </header>

    <el-alert
      v-if="envHint"
      :title="envHint"
      type="warning"
      :closable="false"
      show-icon
      class="docker-alert"
    />

    <!-- 中段：nav pill 导航 -->
    <nav class="docker-pills">
      <button
        v-for="tab in tabs"
        :key="tab.key"
        type="button"
        class="docker-pill"
        :class="{ 'is-active': active === tab.key }"
        @click="active = tab.key"
      >
        <span>{{ tab.label }}</span>
        <span class="docker-pill__count">{{ counts[tab.key] ?? 0 }}</span>
      </button>
    </nav>

    <!-- 下方：功能区 -->
    <section class="docker-panel">
      <component
        :is="currentPanel.component"
        :kind="currentPanel.kind"
        :refresh-token="token"
        @count="(n: number) => (counts[active] = n)"
        @refresh="reload"
      />
    </section>

    <!-- 服务设置：daemon.json 的普通设置 / 配置文件编辑 -->
    <el-drawer
      v-model="settingsVisible"
      :title="t('docker.settingsTitle')"
      size="72%"
      destroy-on-close
    >
      <DockerSettings />
    </el-drawer>

    <el-dialog v-model="migrateVisible" :title="t('docker.migrate')" width="520px">
      <el-form label-width="100px">
        <el-form-item :label="t('docker.migrateKind')">
          <el-radio-group v-model="migrateKind">
            <el-radio value="images">{{ t('docker.migrateImages') }}</el-radio>
            <el-radio value="volumes">{{ t('docker.migrateVolumes') }}</el-radio>
          </el-radio-group>
        </el-form-item>
        <el-form-item :label="t('docker.migrateNames')">
          <el-input
            v-model="migrateNames"
            type="textarea"
            :rows="6"
            :placeholder="t('docker.migrateNamesTip')"
          />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="migrateVisible = false">{{ t('common.cancel') }}</el-button>
        <el-button type="primary" :loading="migrating" @click="submitMigration">
          {{ t('docker.migrateStart') }}
        </el-button>
      </template>
    </el-dialog>
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, provide, reactive, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { Box, Refresh, Setting } from '@/icons'
import { useUserStore } from '@/stores/user'
import { dockerStatus, migrateContainer, type DockerEnvStatus } from '@/api/docker'
import DockerSettings from './components/DockerSettings.vue'
import Containers from './panels/Containers.vue'
import Images from './panels/Images.vue'
import Volumes from './panels/Volumes.vue'
import Networks from './panels/Networks.vue'
import Compose from './panels/Compose.vue'
import Events from './panels/Events.vue'
import TaskQueuePanel from '@/components/TaskQueuePanel.vue'

const { t } = useI18n()
const userStore = useUserStore()

const active = ref('containers')
const token = ref(0)
const autoRefresh = ref(false)
const counts = reactive<Record<string, number>>({})

const settingsVisible = ref(false)
const migrateVisible = ref(false)
const migrateKind = ref<'images' | 'volumes'>('images')
const migrateNames = ref('')
const migrating = ref(false)
/** 改 daemon.json 走 /system/service-conf，管理员才可见入口 */
const isAdmin = computed(() => userStore.roles.includes('admin'))

async function submitMigration() {
  const names = migrateNames.value
    .split(/[\n,]/)
    .map((v) => v.trim())
    .filter(Boolean)
  if (!names.length) {
    ElMessage.warning(t('docker.migrateEmpty'))
    return
  }
  migrating.value = true
  try {
    const res = await migrateContainer(migrateKind.value, names)
    ElMessage.success(t('docker.migrateDone', { count: res.data?.count ?? names.length }))
    migrateVisible.value = false
    migrateNames.value = ''
  } finally {
    migrating.value = false
  }
}

const env = ref<DockerEnvStatus | null>(null)
/** Compose 面板用它判断插件是否可用 */
provide('docker-env', env)

const tabs = computed(() => [
  { key: 'containers', label: t('docker.tabs.containers'), component: Containers },
  { key: 'images', label: t('docker.tabs.images'), component: Images },
  { key: 'volumes', label: t('docker.tabs.volumes'), component: Volumes },
  { key: 'networks', label: t('docker.tabs.networks'), component: Networks },
  { key: 'compose', label: t('docker.tabs.compose'), component: Compose },
  { key: 'events', label: t('docker.tabs.events'), component: Events },
  // 构建 / 镜像相关的任务（通用队列里 kind=docker 的那部分）
  { key: 'tasks', label: t('docker.tabs.tasks'), component: TaskQueuePanel, kind: 'docker' },
])

const currentPanel = computed(() => tabs.value.find((p) => p.key === active.value) ?? tabs.value[0])

const envText = computed(() => {
  if (!env.value) return t('docker.env.unknown')
  if (!env.value.installed) return t('docker.env.missing')
  if (!env.value.daemon) return t('docker.env.stopped')
  const runtime = (env.value.runtime || 'docker').toUpperCase()
  const mode = env.value.rootless ? t('docker.env.rootless') : ''
  return `${runtime}${mode ? ` · ${mode}` : ''} ${t('docker.env.ready', { version: env.value.version || '' })}`
})

const envType = computed(() => (env.value?.daemon ? 'success' : 'danger'))

const envHint = computed(() => {
  if (!env.value) return ''
  if (!env.value.installed) return t('docker.env.hintMissing')
  if (!env.value.daemon) {
    const detail = env.value.error?.trim()
    return detail ? `${t('docker.env.hintStopped')}（${detail}）` : t('docker.env.hintStopped')
  }
  return ''
})

let timer: ReturnType<typeof setInterval> | undefined

function reload() {
  token.value += 1
  loadEnv()
}

async function loadEnv() {
  try {
    env.value = (await dockerStatus()).data
  } catch {
    // 探测接口失败时保持上一次状态；各面板自身会给出错误提示
    if (!env.value) env.value = null
  }
}

watch(autoRefresh, (v) => {
  if (timer) clearInterval(timer)
  timer = v ? setInterval(() => (token.value += 1), 5000) : undefined
})

onMounted(loadEnv)
onBeforeUnmount(() => {
  if (timer) clearInterval(timer)
})
</script>

<style scoped>
.docker-page {
  padding: 16px;
}

.docker-topbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  margin-bottom: 12px;
}

.docker-topbar__title {
  display: flex;
  align-items: center;
  gap: 8px;
}

.docker-topbar__title h3 {
  margin: 0;
  font-size: 16px;
  font-weight: 600;
}

.docker-topbar__actions {
  display: flex;
  align-items: center;
  gap: 12px;
}

.docker-alert {
  margin-bottom: 12px;
}

/* Docker Desktop 风格的分段导航 */
.docker-pills {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 4px;
  margin-bottom: 12px;
  background: var(--el-fill-color-light);
  border-radius: 10px;
  overflow-x: auto;
}

.docker-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 7px 16px;
  border: none;
  border-radius: 8px;
  background: transparent;
  color: var(--el-text-color-regular);
  font-size: 13px;
  white-space: nowrap;
  cursor: pointer;
  transition: background 0.2s, color 0.2s;
}

.docker-pill:hover {
  color: var(--el-color-primary);
}

.docker-pill.is-active {
  background: var(--el-color-primary);
  color: #fff;
  font-weight: 500;
}

.docker-pill__count {
  min-width: 20px;
  padding: 0 6px;
  border-radius: 8px;
  background: var(--el-fill-color);
  font-size: 12px;
  text-align: center;
  color: var(--el-text-color-secondary);
}

.docker-pill.is-active .docker-pill__count {
  background: rgba(255, 255, 255, 0.24);
  color: #fff;
}
</style>
