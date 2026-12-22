<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <div class="tasks-panel">
    <div class="tasks-toolbar">
      <el-select
        v-model="status"
        size="small"
        clearable
        :placeholder="t('task.filterStatus')"
        style="width: 140px"
        @change="load"
      >
        <el-option
          v-for="s in statusOptions"
          :key="s.value"
          :label="s.label"
          :value="s.value"
        />
      </el-select>
      <el-input
        v-model="keyword"
        size="small"
        clearable
        :placeholder="t('task.keyword')"
        style="width: 200px"
        @keyup.enter="load"
        @clear="load"
      />
      <el-button size="small" :icon="Refresh" @click="load">{{ t('task.refresh') }}</el-button>
      <div class="tasks-toolbar__spacer" />
      <el-text v-if="total" size="small" type="info">
        {{ t('task.total', { n: total }) }}
      </el-text>
    </div>

    <el-table v-loading="loading" :data="rows" size="small" stripe>
      <el-table-column
        :label="t('task.columns.task')"
        :min-width="compact ? 140 : 220"
        show-overflow-tooltip
      >
        <template #default="{ row }">
          <span>{{ row.title || row.pkg || row.action }}</span>
          <el-text v-if="row.status === 'pending'" size="small" type="warning" class="tasks-badge">
            {{ t('task.queuePosition', { n: queueIndex(row) }) }}
          </el-text>
        </template>
      </el-table-column>
      <el-table-column :label="t('task.columns.status')" width="110">
        <template #default="{ row }">
          <el-tag size="small" effect="dark" :type="statusType(row.status)">
            {{ statusText(row.status) }}
          </el-tag>
        </template>
      </el-table-column>
      <el-table-column v-if="showFileResult" :label="t('task.columns.progress')" width="140">
        <template #default="{ row }">
          <el-progress
            v-if="row.status === 'running' && row.progress >= 0"
            :percentage="Math.min(100, row.progress)"
            :stroke-width="6"
          />
          <span v-else>{{ row.status === 'success' ? '100%' : '—' }}</span>
        </template>
      </el-table-column>
      <el-table-column
        v-if="isAdmin && !compact"
        :label="t('task.columns.user')"
        width="120"
        prop="username"
      />
      <el-table-column v-if="!compact" :label="t('task.columns.exitCode')" width="100">
        <template #default="{ row }">
          <span :class="{ 'tasks-exit--fail': row.exit_code > 0 }">
            {{ row.exit_code >= 0 ? row.exit_code : '—' }}
          </span>
        </template>
      </el-table-column>
      <el-table-column v-if="!compact" :label="t('task.columns.started')" width="170">
        <template #default="{ row }">{{ fmtTime(row.started_at) }}</template>
      </el-table-column>
      <!-- 下载管理器抽屉里空间有限：隐藏次要列，操作改成纯图标按钮 -->
      <el-table-column
        :label="t('task.columns.ops')"
        :width="compact ? 104 : 230"
        fixed="right"
      >
        <template #default="{ row }">
          <el-button
            v-if="!compact"
            link
            type="primary"
            size="small"
            @click="openLog(row)"
          >
            {{ t('task.ops.log') }}
          </el-button>
          <el-button
            v-else
            link
            type="primary"
            size="small"
            :icon="Document"
            :title="t('task.ops.log')"
            @click="openLog(row)"
          />
          <!-- 离线下载：成功后查看落地文件 -->
          <el-button
            v-if="showFileResult && row.status === 'success'"
            link
            type="primary"
            size="small"
            :icon="compact ? Open : undefined"
            :title="compact ? t('filesLocal.downloadResult') : undefined"
            @click="emit('result', row)"
          >
            {{ compact ? '' : t('filesLocal.downloadResult') }}
          </el-button>
          <!-- 应用商店任务失败后：改快照脚本再重跑（管理员） -->
          <template v-if="isAppstore && canOperate(row)">
            <el-button link type="warning" size="small" @click="openEditor(row)">
              {{ t('task.ops.edit') }}
            </el-button>
            <el-button
              link
              type="danger"
              size="small"
              :loading="retryId === row.task_id"
              @click="retry(row)"
            >
              {{ t('task.ops.retry') }}
            </el-button>
          </template>
          <el-button
            v-if="!compact"
            link
            type="danger"
            size="small"
            :disabled="!isActive(row.status)"
            @click="handleCancel(row)"
          >
            {{ t('task.ops.cancel') }}
          </el-button>
          <el-button
            v-else
            link
            type="danger"
            size="small"
            :icon="Close"
            :title="t('task.ops.cancel')"
            :disabled="!isActive(row.status)"
            @click="handleCancel(row)"
          />
        </template>
      </el-table-column>
      <template #empty>
        <el-empty :description="t('task.empty')" :image-size="60" />
      </template>
    </el-table>

    <div class="tasks-pager">
      <el-pagination
        v-model:current-page="page"
        :page-size="pageSize"
        :total="total"
        layout="prev, pager, next"
        small
        background
        @current-change="load"
      />
    </div>

    <!-- 日志：非应用商店的任务未必有可停止/编辑的句柄，用 simple 模式只展示日志 -->
    <AppStoreLogDrawer ref="drawerRef" :simple="!isAppstore" @retried="onRetried" />
  </div>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { Close, Document, Open, Refresh } from '@/icons'
import { ElMessage, ElMessageBox } from 'element-plus'
import { useUserStore } from '@/stores/user'
import AppStoreLogDrawer from '@/components/AppStoreLogDrawer.vue'
import { useAppstoreRunOps } from '@/composables/useAppstoreRunOps'
import { cancelTask, getTasks, type TaskItem, type TaskStatus } from '@/api/task'

const props = withDefaults(
  defineProps<{
    /** 只看某一类任务（appstore / docker / download ...）；留空 = 全部 */
    kind?: string
    refreshToken?: number
    /** 文件管理的下载管理器：额外显示进度与「查看文件」 */
    showFileResult?: boolean
    /** 紧凑模式：隐藏次要列、操作改图标按钮（下载管理器抽屉用） */
    compact?: boolean
  }>(),
  { kind: '', refreshToken: 0, showFileResult: false, compact: false },
)
const emit = defineEmits<{
  (e: 'count', n: number): void
  (e: 'changed'): void
  (e: 'result', row: TaskItem): void
}>()

const { t } = useI18n()
const userStore = useUserStore()
const isAdmin = !!userStore.roles?.includes('admin')

const drawerRef = ref<InstanceType<typeof AppStoreLogDrawer> | null>(null)

const isAppstore = computed(() => props.kind === 'appstore')
// 应用商店任务的「编辑快照 / 重跑」：改完脚本要刷新列表，重跑会新增一条任务
const { retryId, canOperate, openEditor, retry } = useAppstoreRunOps(drawerRef, () => {
  load()
  emit('changed')
})
/** 抽屉里改脚本后重跑：任务号变了，列表要跟上 */
function onRetried() {
  load()
  emit('changed')
}

const rows = ref<TaskItem[]>([])
const loading = ref(false)
const page = ref(1)
const pageSize = 20
const total = ref(0)
const status = ref('')
const keyword = ref('')

const statusOptions = [
  { value: 'pending', label: t('task.status.pending') },
  { value: 'running', label: t('task.status.running') },
  { value: 'success', label: t('task.status.success') },
  { value: 'failed', label: t('task.status.failed') },
  { value: 'canceled', label: t('task.status.canceled') },
]

function statusText(s: string) {
  return t(`task.status.${s}` as never, s)
}

function statusType(s: string): 'primary' | 'success' | 'danger' | 'info' | 'warning' {
  if (s === 'running') return 'primary'
  if (s === 'success') return 'success'
  if (s === 'failed') return 'danger'
  if (s === 'canceled') return 'info'
  return 'warning'
}

function isActive(s: TaskStatus) {
  return s === 'running' || s === 'pending'
}

/** 排队位次：接口按 id 倒序返回，pending 的倒着数就是「第几位」 */
function queueIndex(row: TaskItem) {
  if (row.status !== 'pending') return 0
  const queued = rows.value.filter((r) => r.status === 'pending')
  return queued.length - queued.findIndex((r) => r.task_id === row.task_id)
}

function fmtTime(ts: number) {
  if (!ts) return '-'
  const d = new Date(ts * 1000)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
}

async function load() {
  loading.value = true
  try {
    const res = await getTasks({
      kind: props.kind || undefined,
      page: page.value,
      page_size: pageSize,
      status: status.value || undefined,
      keyword: keyword.value.trim() || undefined,
    })
    const data = res.data ?? {}
    rows.value = data.items ?? []
    total.value = data.total ?? 0
    emit('count', total.value)
  } catch (e: any) {
    ElMessage.error(e?.message || t('task.loadFailed'))
  } finally {
    loading.value = false
  }
}

function openLog(row: TaskItem) {
  drawerRef.value?.openDrawer(row.task_id, row.title || t('task.logTitle'))
}

async function handleCancel(row: TaskItem) {
  try {
    await ElMessageBox.confirm(t('task.confirmCancel'), t('task.ops.cancel'), {
      type: 'warning',
    })
  } catch {
    return
  }
  try {
    await cancelTask(row.task_id)
    ElMessage.success(t('task.cancelRequested'))
    load()
  } catch (e: any) {
    ElMessage.error(e?.message || t('task.opFailed'))
  }
}

/** 队列里有活儿时才自动刷新：静止的列表不必每 5 秒打一次接口 */
let timer: ReturnType<typeof setInterval> | undefined
function syncTimer() {
  const busy = rows.value.some((r) => isActive(r.status))
  if (busy && !timer) timer = setInterval(load, 5000)
  else if (!busy && timer) {
    clearInterval(timer)
    timer = undefined
  }
}

watch(rows, syncTimer)
watch(() => props.refreshToken, load)
onMounted(load)
onBeforeUnmount(() => {
  if (timer) clearInterval(timer)
})

defineExpose({ load })
</script>

<style scoped>
.tasks-panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
  /* 放进抽屉时不要撑破容器，表格在自身内部横向滚动 */
  width: 100%;
  min-width: 0;
}

.tasks-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.tasks-toolbar__spacer {
  flex: 1;
}

.tasks-badge {
  margin-left: 8px;
}

/* 非 0 退出码标记出来：失败原因往往就写在这个数字里 */
.tasks-exit--fail {
  color: var(--el-color-danger);
  font-weight: 600;
}

.tasks-pager {
  display: flex;
  justify-content: flex-end;
}
</style>
