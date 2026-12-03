<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script setup lang="ts">
import { ref, computed, onMounted } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'
import { useI18n } from 'vue-i18n'
import { http } from '@/utils/request'
import { Search } from '@/icons'

interface ServiceItem {
  name: string
  load: string
  active: string
  sub: string
  description: string
  /** 开机自启（后端 join 了 list-unit-files）；旧版 zapexec 无此字段时按 false 处理 */
  enabled?: boolean
}

const { t } = useI18n()

const services = ref<ServiceItem[]>([])
const loading = ref(false)
const actingName = ref('')
const filter = ref('')
/** 状态筛选：汇总 chip 兼任入口，failed 一键聚焦是本页最高频动作 */
const statusFilter = ref<'all' | 'active' | 'failed' | 'inactive'>('all')
const lastUpdated = ref('')

const counts = computed(() => {
  let active = 0
  let failed = 0
  let inactive = 0
  for (const s of services.value) {
    if (s.active === 'active') active++
    else if (s.active === 'failed') failed++
    else if (s.active === 'inactive') inactive++
  }
  // activating / deactivating 等过渡态只计入「全部」
  return { all: services.value.length, active, failed, inactive }
})

const filteredServices = computed(() => {
  let list = services.value
  if (statusFilter.value !== 'all') {
    list = list.filter((s) => s.active === statusFilter.value)
  }
  if (!filter.value) return list
  const f = filter.value.toLowerCase()
  return list.filter(
    (s) => s.name.toLowerCase().includes(f) || s.description.toLowerCase().includes(f),
  )
})

async function loadServices() {
  loading.value = true
  try {
    const res = await http.get<{ code: number; data: { services: ServiceItem[] } }>(
      '/system/config/services',
    )
    services.value = res.data?.services ?? []
    lastUpdated.value = new Date().toLocaleTimeString()
  } catch {
    /* handled */
  } finally {
    loading.value = false
  }
}

/** 状态列排序口径：failed 置顶、过渡态次之——字典序对排障毫无意义 */
const STATUS_ORDER: Record<string, number> = {
  failed: 0,
  activating: 1,
  deactivating: 2,
  active: 3,
  inactive: 4,
}
function byStatus(a: ServiceItem, b: ServiceItem) {
  return (STATUS_ORDER[a.active] ?? 9) - (STATUS_ORDER[b.active] ?? 9)
}

function activeType(active: string): 'success' | 'danger' | 'warning' | 'info' {
  if (active === 'active') return 'success'
  if (active === 'failed') return 'danger'
  if (active === 'inactive') return 'info'
  return 'warning'
}

/** systemd 的状态是有限枚举，翻不出来的原样回显 */
function activeLabel(active: string): string {
  if (active === 'active') return t('serverServices.active')
  if (active === 'failed') return t('serverServices.failed')
  if (active === 'inactive') return t('serverServices.stopped')
  return active
}

function actionLabel(action: string): string {
  switch (action) {
    case 'start':
      return t('serverServices.start')
    case 'stop':
      return t('serverServices.stop')
    case 'restart':
      return t('serverServices.restart')
    case 'reload':
      return t('serverServices.reload')
    case 'enable':
      return t('serverServices.enableBoot')
    case 'disable':
      return t('serverServices.disableBoot')
    default:
      return action
  }
}

/** failed 行淡红底：一屏几百个 unit 里先看见异常 */
function rowClass({ row }: { row: ServiceItem }) {
  return row.active === 'failed' ? 'row-failed' : ''
}

/** 自启开关走与其他动作一致的确认流程；开关绑定 row.enabled，确认取消后自动弹回 */
function onBootChange(row: ServiceItem, value: string | number | boolean) {
  void doAction(row, value ? 'enable' : 'disable')
}

async function doAction(row: ServiceItem, action: string) {
  const label = actionLabel(action)
  try {
    await ElMessageBox.confirm(
      t('serverServices.actionConfirm', { name: row.name, action: label }),
      t('common.tip'),
      { type: action === 'stop' || action === 'disable' ? 'warning' : 'info' },
    )
  } catch {
    return
  }
  actingName.value = row.name
  try {
    const res = await http.post<{ code: number; message: string; data: { status?: string } }>(
      '/system/config/services/action',
      { name: row.name, action },
    )
    ElMessage.success(res.message ?? t('serverServices.actionSuccess', { action: label }))
    // 动作完成后刷新列表，保持状态最新
    await loadServices()
  } catch {
    /* handled */
  } finally {
    actingName.value = ''
  }
}

onMounted(loadServices)
</script>

<template>
  <div class="services-container">
    <el-card>
      <template #header>
        <div class="card-header">
          <span>{{ t('serverServices.title') }}</span>
          <div class="header-actions">
            <!-- 汇总 chip：既是概览也是筛选入口 -->
            <div class="status-chips">
              <button
                v-for="c in ([
                  { key: 'all', label: t('serverServices.statAll'), count: counts.all, dot: 'dot-all' },
                  { key: 'active', label: t('serverServices.active'), count: counts.active, dot: 'dot-active' },
                  { key: 'failed', label: t('serverServices.failed'), count: counts.failed, dot: 'dot-failed' },
                  { key: 'inactive', label: t('serverServices.stopped'), count: counts.inactive, dot: 'dot-inactive' },
                ] as const)"
                :key="c.key"
                class="chip"
                :class="{ active: statusFilter === c.key }"
                type="button"
                @click="statusFilter = c.key"
              >
                <span class="dot" :class="c.dot" />
                {{ c.label }}
                <b>{{ c.count }}</b>
              </button>
            </div>
            <el-input
              v-model="filter"
              :placeholder="t('serverServices.searchPlaceholder')"
              clearable
              style="width: 240px"
            >
              <template #prefix>
                <el-icon><Search /></el-icon>
              </template>
            </el-input>
            <span v-if="lastUpdated" class="last-updated">
              {{ t('serverServices.lastUpdated', { time: lastUpdated }) }}
            </span>
            <el-button type="primary" :loading="loading" @click="loadServices">
              {{ t('common.refresh') }}
            </el-button>
          </div>
        </div>
      </template>

      <el-table
        :data="filteredServices"
        v-loading="loading"
        stripe
        style="width: 100%"
        max-height="600"
        :row-class-name="rowClass"
        :empty-text="t('serverServices.empty')"
      >
        <el-table-column
          prop="name"
          :label="t('serverServices.serviceName')"
          min-width="220"
          show-overflow-tooltip
        />
        <el-table-column
          prop="description"
          :label="t('common.description')"
          min-width="260"
          show-overflow-tooltip
        />
        <el-table-column prop="load" :label="t('serverServices.load')" width="90" align="center">
          <template #default="{ row }">
            <el-tag size="small" :type="row.load === 'loaded' ? 'success' : 'info'">
              {{ row.load }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column
          prop="active"
          :label="t('common.status')"
          width="110"
          align="center"
          sortable
          :sort-method="byStatus"
        >
          <template #default="{ row }">
            <el-tag size="small" :type="activeType(row.active)">
              {{ activeLabel(row.active) }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column
          prop="sub"
          :label="t('serverServices.subState')"
          width="110"
          align="center"
        />
        <el-table-column :label="t('serverServices.autoBoot')" width="80" align="center">
          <template #default="{ row }">
            <el-switch
              size="small"
              :model-value="!!row.enabled"
              :loading="actingName === row.name"
              :disabled="!!actingName || loading"
              @change="onBootChange(row, $event)"
            />
          </template>
        </el-table-column>
        <el-table-column :label="t('common.operation')" width="330" align="center" fixed="right">
          <template #default="{ row }">
            <el-button
              size="small"
              type="success"
              :loading="actingName === row.name"
              :disabled="row.active === 'active' || !!actingName"
              @click="doAction(row, 'start')"
            >
              {{ t('serverServices.start') }}
            </el-button>
            <el-button
              size="small"
              type="danger"
              :loading="actingName === row.name"
              :disabled="row.active !== 'active' || !!actingName"
              @click="doAction(row, 'stop')"
            >
              {{ t('serverServices.stop') }}
            </el-button>
            <el-button
              size="small"
              type="warning"
              :loading="actingName === row.name"
              :disabled="!!actingName"
              @click="doAction(row, 'restart')"
            >
              {{ t('serverServices.restart') }}
            </el-button>
            <el-button
              size="small"
              type="info"
              plain
              :loading="actingName === row.name"
              :disabled="row.active !== 'active' || !!actingName"
              @click="doAction(row, 'reload')"
            >
              {{ t('serverServices.reload') }}
            </el-button>
          </template>
        </el-table-column>
      </el-table>
    </el-card>
  </div>
</template>

<style scoped>
.services-container {
  padding: 0;
}
.card-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}
.header-actions {
  display: flex;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
}
.status-chips {
  display: flex;
  gap: 8px;
}
.chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 10px;
  border-radius: 999px;
  border: 1px solid var(--el-border-color);
  background: transparent;
  color: var(--el-text-color-regular);
  font-size: 12px;
  line-height: 1.4;
  cursor: pointer;
  transition:
    border-color 0.15s,
    color 0.15s,
    background-color 0.15s;
}
.chip:hover {
  border-color: var(--el-color-primary);
  color: var(--el-color-primary);
}
.chip.active {
  border-color: var(--el-color-primary);
  color: var(--el-color-primary);
  background: var(--el-color-primary-light-9);
  font-weight: 600;
}
.chip .dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  flex: none;
}
.dot-all {
  background: var(--el-text-color-secondary);
}
.dot-active {
  background: var(--el-color-success);
}
.dot-failed {
  background: var(--el-color-danger);
}
.dot-inactive {
  background: var(--el-text-color-placeholder);
}
.last-updated {
  font-size: 12px;
  color: var(--el-text-color-secondary);
  white-space: nowrap;
}
:deep(.row-failed) {
  --el-table-tr-bg-color: var(--el-color-danger-light-9);
}
</style>
