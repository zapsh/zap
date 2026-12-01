<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script setup lang="ts">
import { ref, computed, watch, onMounted } from 'vue'
import { useI18n } from 'vue-i18n'
import { http } from '@/utils/request'
import { Search } from '@/icons'

interface PortItem {
  proto: string
  address: string
  port: number
  pid: number
  process: string
  user: string
}

interface UnixItem {
  path: string
  kind: string
  listening: boolean
  /** 同路径下非监听状态的 socket 条数 */
  peers: number
  pid: number
  process: string
  user: string
}

const { t } = useI18n()

const view = ref<'net' | 'unix'>('net')
const ports = ref<PortItem[]>([])
const sockets = ref<UnixItem[]>([])
const socketsLoaded = ref(false)
const loading = ref(false)
const filter = ref('')

/** 只绑回环：外部连不上，风险等级和「对所有网卡开放」不是一回事 */
const LOCAL_ADDRS = new Set(['127.0.0.1', '::1'])

function isLocal(row: PortItem) {
  return LOCAL_ADDRS.has(row.address)
}

const openCount = computed(() => ports.value.filter((p) => !isLocal(p)).length)

const filteredPorts = computed(() => {
  if (!filter.value) return ports.value
  const f = filter.value.toLowerCase()
  return ports.value.filter(
    (p) =>
      String(p.port).includes(f) ||
      p.proto.toLowerCase().includes(f) ||
      p.address.toLowerCase().includes(f) ||
      p.process.toLowerCase().includes(f) ||
      p.user.toLowerCase().includes(f),
  )
})

const filteredSockets = computed(() => {
  if (!filter.value) return sockets.value
  const f = filter.value.toLowerCase()
  return sockets.value.filter(
    (s) =>
      s.path.toLowerCase().includes(f) ||
      s.kind.toLowerCase().includes(f) ||
      s.process.toLowerCase().includes(f) ||
      s.user.toLowerCase().includes(f),
  )
})

async function load() {
  loading.value = true
  try {
    if (view.value === 'net') {
      const res = await http.get<{ code: number; data: { ports: PortItem[] } }>(
        '/system/config/ports',
      )
      ports.value = res.data?.ports ?? []
    } else {
      const res = await http.get<{ code: number; data: { sockets: UnixItem[] } }>(
        '/system/config/unix-sockets',
      )
      sockets.value = res.data?.sockets ?? []
      socketsLoaded.value = true
    }
  } catch {
    /* handled */
  } finally {
    loading.value = false
  }
}

// Unix socket 那张表要遍历 /proc/*/fd 才能给出归属，成本比 TCP 表高一个量级：
// 第一次切过去才请求，之后靠手动刷新，不做轮询。
watch(view, (v) => {
  if (v === 'unix' && !socketsLoaded.value) load()
})

onMounted(load)
</script>

<template>
  <div class="ports-container">
    <el-card>
      <template #header>
        <div class="card-header">
          <div class="header-left">
            <el-radio-group v-model="view">
              <el-radio-button value="net">{{ t('serverPorts.netTab') }}</el-radio-button>
              <el-radio-button value="unix">{{ t('serverPorts.unixTab') }}</el-radio-button>
            </el-radio-group>
            <span v-if="view === 'net' && ports.length" class="summary">
              {{ t('serverPorts.summary', { n: ports.length, open: openCount }) }}
            </span>
          </div>
          <div class="header-actions">
            <el-input
              v-model="filter"
              :placeholder="t('serverPorts.searchPlaceholder')"
              clearable
              style="width: 240px"
            >
              <template #prefix>
                <el-icon><Search /></el-icon>
              </template>
            </el-input>
            <el-button type="primary" :loading="loading" @click="load">
              {{ t('common.refresh') }}
            </el-button>
          </div>
        </div>
      </template>

      <!-- 网络端口：后端只回 LISTEN / 已绑定，所以这张表就是「这台机器开了哪些口」 -->
      <el-table
        v-if="view === 'net'"
        v-loading="loading"
        :data="filteredPorts"
        stripe
        style="width: 100%"
        :empty-text="t('serverPorts.empty')"
        size="default"
      >
        <el-table-column
          prop="port"
          :label="t('serverPorts.port')"
          width="100"
          align="center"
          sortable
        />
        <el-table-column prop="proto" :label="t('serverPorts.proto')" width="100" align="center">
          <template #default="{ row }">
            <el-tag size="small" effect="plain">{{ row.proto }}</el-tag>
          </template>
        </el-table-column>
        <el-table-column :label="t('serverPorts.scope')" width="120" align="center">
          <template #default="{ row }">
            <el-tag size="small" effect="plain" :type="isLocal(row) ? 'info' : 'warning'">
              {{ isLocal(row) ? t('serverPorts.scopeLocal') : t('serverPorts.scopePublic') }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column
          prop="address"
          :label="t('serverPorts.address')"
          min-width="180"
          show-overflow-tooltip
        />
        <el-table-column :label="t('serverPorts.process')" min-width="160" show-overflow-tooltip>
          <template #default="{ row }">
            <span v-if="row.process">{{ row.process }}</span>
            <span v-else class="muted">{{ t('serverPorts.unknownOwner') }}</span>
          </template>
        </el-table-column>
        <el-table-column prop="pid" label="PID" width="90" align="center">
          <template #default="{ row }">{{ row.pid || '-' }}</template>
        </el-table-column>
        <el-table-column
          prop="user"
          :label="t('serverPorts.user')"
          width="110"
          show-overflow-tooltip
        >
          <template #default="{ row }">
            <span v-if="row.user">{{ row.user }}</span>
            <span v-else class="muted">-</span>
          </template>
        </el-table-column>
      </el-table>

      <!-- Unix socket：路径就是它的地址，抽象 socket 保留 @ 前缀 -->
      <el-table
        v-else
        v-loading="loading"
        :data="filteredSockets"
        stripe
        style="width: 100%"
        :empty-text="t('serverPorts.emptyUnix')"
        size="default"
      >
        <el-table-column
          prop="path"
          :label="t('serverPorts.path')"
          min-width="280"
          show-overflow-tooltip
        />
        <el-table-column prop="kind" :label="t('serverPorts.kind')" width="110" align="center">
          <template #default="{ row }">
            <el-tag size="small" effect="plain">{{ row.kind }}</el-tag>
          </template>
        </el-table-column>
        <el-table-column :label="t('common.status')" width="110" align="center">
          <template #default="{ row }">
            <el-tag size="small" :type="row.listening ? 'success' : 'info'" effect="plain">
              {{ row.listening ? t('serverPorts.listening') : t('serverPorts.notListening') }}
            </el-tag>
          </template>
        </el-table-column>
        <!-- 同一路径下的其他 socket 条数。0 是常态（多数只有一条监听），不抢视觉 -->
        <el-table-column :label="t('serverPorts.peers')" width="90" align="center">
          <template #default="{ row }">
            <span v-if="row.peers > 0">{{ row.peers }}</span>
            <span v-else class="muted">-</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('serverPorts.process')" min-width="160" show-overflow-tooltip>
          <template #default="{ row }">
            <span v-if="row.process">{{ row.process }}</span>
            <span v-else class="muted">{{ t('serverPorts.unknownOwner') }}</span>
          </template>
        </el-table-column>
        <el-table-column prop="pid" label="PID" width="90" align="center">
          <template #default="{ row }">{{ row.pid || '-' }}</template>
        </el-table-column>
        <el-table-column
          prop="user"
          :label="t('serverPorts.user')"
          width="110"
          show-overflow-tooltip
        />
      </el-table>

      <div class="table-note">
        {{ view === 'net' ? t('serverPorts.noteNet') : t('serverPorts.noteUnix') }}
      </div>
    </el-card>
  </div>
</template>

<style scoped>
.ports-container {
  padding: 0;
}
.card-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}
.header-left {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
}
.header-actions {
  display: flex;
  align-items: center;
  gap: 12px;
}
.summary {
  color: var(--el-text-color-secondary);
  font-size: 13px;
  white-space: nowrap;
}
.muted {
  color: var(--el-text-color-placeholder);
}
.table-note {
  margin-top: 12px;
  color: var(--el-text-color-secondary);
  font-size: 12px;
  line-height: 1.5;
}
</style>
