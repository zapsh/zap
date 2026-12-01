<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <div class="admin-dashboard">
    <!-- 工具栏：指标是轮询来的，得让用户知道数据新不新、能不能停 -->
    <div class="toolbar">
      <span v-if="liveFailed" class="refresh-failed">
        <el-icon><Icon icon="material-symbols:error-outline" /></el-icon>
        {{ t('dashboardAdmin.refreshFailed') }}
      </span>
      <span v-else class="refresh-hint">{{ updatedText }}</span>
      <el-switch
        v-model="autoRefresh"
        size="small"
        :active-text="t('dashboardAdmin.autoRefresh')"
      />
      <el-button size="small" :icon="Refresh" :loading="liveLoading" @click="refreshAll">
        {{ t('dashboardAdmin.refresh') }}
      </el-button>
    </div>

    <!--
      Bento 栅格：12 列，按信息权重分大小格。
      业务概览占窄格，服务器状态占主格，入口导航 / 信息类占侧格，不再是一排等大的卡片。
    -->
    <section class="bento" :style="{ '--kpi-count': String(kpiCount) }">
      <!--
        业务概览：点卡片直达对应管理页。
        卡片自成一层网格，而不是各占 bento 的若干列：张数会随集群开关变，
        12 列除不尽时（5 张各占 2 列 = 10）右边会空出一块，按张数均分则永远摊满整行。
      -->
      <div class="kpis">
        <el-card
          v-for="c in overviewCards"
          :key="c.key"
          shadow="hover"
          class="stat-card"
          @click="go(c.path)"
        >
          <div class="stat-body">
            <el-icon class="stat-icon" :style="{ color: c.color, background: c.bg }">
              <Icon :icon="c.icon" />
            </el-icon>
            <div class="stat-meta">
              <!-- 数字与标题挤到同一行：三行变两行，卡片不再被副标题撑高一档 -->
              <div class="stat-head">
                <span class="stat-value">{{ c.value }}</span>
                <span class="stat-title">{{ c.title }}</span>
              </div>
              <div v-if="c.sub" class="stat-sub" :style="{ color: c.subColor }">
                {{ c.sub }}
              </div>
            </div>
          </div>
        </el-card>
      </div>

      <!-- 服务器状态：主格，内部切 2×2，比四张孤立小卡更好读 -->
      <el-card shadow="never" class="tile tile--main" v-loading="liveLoading && !liveReady">
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardAdmin.serverStatus') }}</span>
            <el-link
              type="primary"
              underline="never"
              @click="go('/server-status/index?tab=monitor')"
            >
              {{ t('dashboardAdmin.viewDetails') }}
            </el-link>
          </div>
        </template>
        <div class="metric-grid">
          <div v-for="item in statusCards" :key="item.id" class="metric-cell">
            <div class="metric-left">
              <div class="metric-header">
                <el-icon :size="22" class="metric-icon" :style="{ color: item.color }">
                  <Icon :icon="item.icon" />
                </el-icon>
                <span class="metric-title">{{ item.title }}</span>
              </div>
              <div class="metric-desc">
                <div v-for="(row, idx) in item.desc" :key="idx" class="metric-desc-row">
                  <span class="metric-desc-label">{{ row.label }}</span>
                  <span class="metric-desc-value">{{ row.value }}</span>
                </div>
              </div>
            </div>
            <div class="metric-right">
              <el-progress
                type="dashboard"
                :percentage="item.value"
                :color="item.color"
                :stroke-width="8"
                :width="82"
              />
              <!-- 近 5 分钟走势：复用同一批采样，不额外打接口 -->
              <svg
                v-if="item.spark.length > 1"
                class="metric-spark"
                viewBox="0 0 100 26"
                preserveAspectRatio="none"
                aria-hidden="true"
              >
                <polyline
                  :points="sparkPoints(item.spark)"
                  fill="none"
                  :stroke="item.color"
                  stroke-width="1.6"
                  stroke-linejoin="round"
                />
              </svg>
            </div>
          </div>
        </div>
      </el-card>

      <!--
        快捷入口：侧边栏菜单本来就有这些页面，首页只留一组按职责分行的入口，
        不再摆 8 张等大的卡片占一整行。
      -->
      <el-card shadow="never" class="tile tile--side">
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardAdmin.shortcuts') }}</span>
          </div>
        </template>
        <nav class="nav-groups">
          <div v-for="group in navGroups" :key="group.title" class="nav-group">
            <div class="nav-group-title">{{ group.title }}</div>
            <RouterLink
              v-for="entry in group.entries"
              :key="entry.path"
              :to="entry.path"
              class="nav-entry"
            >
              <el-icon class="nav-entry-icon" :style="{ color: entry.color }">
                <Icon :icon="entry.icon" />
              </el-icon>
              <span class="nav-entry-title">{{ entry.title }}</span>
              <el-icon class="nav-entry-arrow">
                <Icon icon="material-symbols:chevron-right-rounded" />
              </el-icon>
            </RouterLink>
          </div>
        </nav>
      </el-card>

      <!-- 磁盘使用 / 网络接口：资源类明细紧跟状态指标 -->
      <el-card shadow="never" class="tile tile--major" v-loading="slowLoading && !slowReady">
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardAdmin.diskUsage') }}</span>
            <el-link type="primary" underline="never" @click="go('/server-status/index?tab=disk')">
              {{ t('dashboardAdmin.viewDetails') }}
            </el-link>
          </div>
        </template>
        <el-table :data="diskUsage" size="small" :empty-text="t('dashboardAdmin.unknown')">
          <el-table-column prop="mount_point" label="Mount" min-width="100" />
          <el-table-column label="Usage" min-width="160">
            <template #default="{ row }">
              <el-progress :percentage="row.usage_pct" :color="diskColor(row.usage_pct)" />
            </template>
          </el-table-column>
          <el-table-column prop="used" :label="t('dashboardAdmin.used')" min-width="90">
            <template #default="{ row }">{{ formatBytes(row.used) }}</template>
          </el-table-column>
          <el-table-column prop="available" :label="t('dashboardAdmin.available')" min-width="90">
            <template #default="{ row }">{{ formatBytes(row.available) }}</template>
          </el-table-column>
        </el-table>
      </el-card>

      <el-card shadow="never" class="tile tile--minor" v-loading="slowLoading && !slowReady">
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardAdmin.network') }}</span>
            <el-link
              type="primary"
              underline="never"
              @click="go('/server-status/index?tab=network')"
            >
              {{ t('dashboardAdmin.viewDetails') }}
            </el-link>
          </div>
        </template>
        <div class="net-rate">
          <span>{{ t('dashboardAdmin.netRx') }} {{ rateText(netRate.rx) }}</span>
          <span>{{ t('dashboardAdmin.netTx') }} {{ rateText(netRate.tx) }}</span>
        </div>
        <el-table :data="networks" size="small" :empty-text="t('dashboardAdmin.unknown')">
          <el-table-column prop="interface_name" label="Interface" min-width="110" />
          <el-table-column prop="ipaddrs" label="IP" min-width="160">
            <template #default="{ row }">{{ row.ipaddrs.join(', ') || '-' }}</template>
          </el-table-column>
          <el-table-column prop="down" :label="`↓ ${t('dashboardAdmin.total')}`" min-width="110">
            <template #default="{ row }">{{ formatBytes(row.down) }}</template>
          </el-table-column>
          <el-table-column prop="up" :label="`↑ ${t('dashboardAdmin.total')}`" min-width="110">
            <template #default="{ row }">{{ formatBytes(row.up) }}</template>
          </el-table-column>
        </el-table>
      </el-card>

      <!-- 服务器信息 / About Zap -->
      <el-card shadow="never" class="tile tile--major" v-loading="staticLoading && !staticReady">
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardAdmin.serverInfo') }}</span>
            <el-link type="primary" underline="never" @click="go('/server-status/index')">
              {{ t('dashboardAdmin.viewDetails') }}
            </el-link>
          </div>
        </template>
        <el-descriptions :column="1" size="small" border>
          <el-descriptions-item :label="t('dashboardAdmin.hostname')">
            {{ overview.host_name || sysinfo.host_name || '-' }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.os')">
            {{ overview.os_version || sysinfo.os_name_version || '-' }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.arch')">
            {{ overview.arch || sysinfo.arch || '-' }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.cpu')">
            {{ cpuModel }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.systemLoad')">
            {{ loadAvgText }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.kernel')">
            {{ kernelText }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.publicIp')">
            {{ sysinfo.public_ip || '-' }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.uptime')">
            {{ live.uptime || overview.uptime || sysinfo.uptime || '-' }}
          </el-descriptions-item>
        </el-descriptions>
      </el-card>

      <el-card shadow="never" class="tile tile--minor" v-loading="staticLoading && !staticReady">
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardAdmin.aboutZap') }}</span>
          </div>
        </template>
        <el-descriptions :column="1" size="small" border>
          <el-descriptions-item :label="t('dashboardAdmin.version')">
            {{ about.version || '-' }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.buildDate')">
            {{ buildDateText }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.commit')">
            {{ commitText }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.branch')">
            {{ about.git_branch || '-' }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.rust')">
            {{ rustText }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.target')">
            {{ targetText }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardAdmin.license')">
            {{ about.license || '-' }}
          </el-descriptions-item>
        </el-descriptions>
        <div class="about-actions">
          <el-link type="primary" underline="never" @click="go('/system/about')">
            {{ t('dashboardAdmin.docs') }}
          </el-link>
          <el-link type="primary" underline="never" @click="go('/dev/api-docs')">
            {{ t('dashboardAdmin.apiDocs') }}
          </el-link>
          <el-link
            type="primary"
            underline="never"
            target="_blank"
            href="https://github.com/zapsh/zap"
          >
            Github
          </el-link>
        </div>
      </el-card>
      <!-- dashboard.card 槽位：插件可以在这里放一张自己的卡片（没有插件时整块不显示） -->
      <el-card v-if="dashPlugins.length" shadow="never" class="tile tile--full">
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardAdmin.plugins') }}</span>
          </div>
        </template>
        <PluginSlot ref="dashSlotRef" placement-slot="dashboard.card" hide-empty />
      </el-card>
    </section>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { RouterLink, useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { Icon, Refresh } from '@/icons'
import PluginSlot from '@/components/PluginSlot.vue'
import type { PluginInfo } from '@/api/plugin'
import { useAutoRefresh } from '@/composables/useAutoRefresh'

// dashboard.card 槽位：拿插件清单决定要不要显示这一块
const dashSlotRef = ref<InstanceType<typeof PluginSlot> | null>(null)
const dashPlugins = computed<PluginInfo[]>(() => {
  const list = (dashSlotRef.value as unknown as { plugins?: PluginInfo[] } | null)?.plugins
  return Array.isArray(list) ? list : []
})
import { formatBytes } from '@/utils/fmt'
import { isArray } from '@/utils/validate'
import {
  emptyDashboardCounts,
  getDashboardCounts,
  getRTStatus,
  getSystemAbout,
  getSystemInfo,
  getSystemOverview,
  type DashboardCounts,
} from '@/api/dashboard'
import { getNodesOverview, type NodeSummary } from '@/api/node'
import { useFeatureStore } from '@/stores/feature'

interface DiskRow {
  mount_point: string
  total: number
  used: number
  available: number
  usage_pct: number
}

interface NetRow {
  interface_name: string
  ipaddrs: string[]
  down: number
  up: number
}

interface StatPoint {
  created_at: number
  cpu_usage: number | null
  memory_usage: number | null
  loadavg_one: number | null
}

interface NetStatPoint {
  name: string
  created_at: number
  received: number
  transmitted: number
}

const { t } = useI18n()
const router = useRouter()
const featureStore = useFeatureStore()

/**
 * 集群功能是否还在。
 *
 * 判成「没读到也照常显示」（`!== false`）：读开关是个本地接口，失败说明面板本身
 * 就出问题了，这时候把统计卡悄悄摘掉只会让人以为「集群没了」，比多显示一张卡更难排查。
 */
const clusterOn = computed(() => featureStore.clusterEnabled !== false)

/** 硬件 / 版本等慢变量：进页面拉一次即可 */
const sysinfo = ref<Record<string, any>>({})
const about = ref<Record<string, any>>({})
/** 磁盘、网络累计量、集群节点汇总：60s 一轮 */
const overview = ref<Record<string, any>>({})
const nodeSummary = ref<NodeSummary | null>(null)
const counts = ref<DashboardCounts>(emptyDashboardCounts())
/** 首轮计数没回来前显示 '-'，避免把「还没取到」读成「真的是 0」 */
const countsReady = ref(false)
/** CPU / 内存 / 负载 / 网络速率 + 近 5 分钟采样：5s 一轮 */
const live = ref<Record<string, any>>({})

const staticLoading = ref(true)
const slowLoading = ref(true)
const liveLoading = ref(true)
const liveFailed = ref(false)

// 首轮到位后不再盖 loading：5s / 60s 轮询时整块转圈比数字跳动更干扰阅读
const staticReady = ref(false)
const slowReady = ref(false)
const liveReady = ref(false)

/**
 * 快捷入口按职责分三组。左侧菜单本来就有这些页面，首页不再摆一排等大的卡片，
 * 而是收进一张侧格卡片里，靠分组标题建立层级，视线一扫就能定位。
 */
const allNavGroups = computed(() => [
  {
    title: t('dashboardAdmin.groupContent'),
    entries: [
      {
        title: t('dashboardAdmin.sites'),
        path: '/site/index',
        icon: 'material-symbols:public',
        color: '#409eff',
      },
      {
        title: t('dashboardAdmin.databases'),
        path: '/database/index',
        icon: 'material-symbols:database',
        color: '#67c23a',
      },
      {
        title: t('dashboardAdmin.files'),
        path: '/files/index',
        icon: 'material-symbols:folder',
        color: '#e6a23c',
      },
    ],
  },
  {
    title: t('dashboardAdmin.groupSecurity'),
    entries: [
      // 用户管理与角色管理已合并为一页（/system/access 页内 nav pill 切换）：
      // 旧路径 /system/users 已随菜单合并下架，点进去没有任何路由匹配，页面打不开。
      {
        title: t('dashboardAdmin.users'),
        path: '/system/access?tab=users',
        icon: 'material-symbols:person',
        color: '#9254de',
      },
      {
        title: 'SSL/TLS',
        path: '/ssl-tls/certs',
        icon: 'material-symbols:lock',
        color: '#eb2f96',
      },
      {
        title: t('dashboardAdmin.terminal'),
        path: '/terminal/index',
        icon: 'material-symbols:terminal',
        color: '#13c2c2',
      },
    ],
  },
  {
    title: t('dashboardAdmin.groupOps'),
    entries: [
      {
        title: t('dashboardAdmin.settings'),
        path: '/system/zap-config',
        icon: 'material-symbols:settings',
        color: '#606266',
      },
      {
        title: t('dashboardAdmin.serverStatusPage'),
        path: '/server-status/index',
        icon: 'material-symbols:monitoring',
        color: '#f56c6c',
      },
      {
        title: t('dashboardAdmin.clusterMonitor'),
        path: '/cluster/monitor',
        icon: 'material-symbols:dns',
        color: '#2f54eb',
      },
    ],
  },
])

/**
 * 集群关闭时把对应快捷入口一起摘掉：侧栏菜单已经没了，首页留一个指向 404 的按钮
 * 只会让人以为面板坏了。整组空了就连分组标题一起收掉，不留空壳。
 */
const navGroups = computed(() => {
  if (clusterOn.value) return allNavGroups.value
  return allNavGroups.value
    .map((g) => ({ ...g, entries: g.entries.filter((e) => !e.path.startsWith('/cluster')) }))
    .filter((g) => g.entries.length > 0)
})

/** 概览卡：sub 是可选的一句结论，站点与证书卡带（光看总数判断不了有没有要处理的事） */
interface OverviewCard {
  key: string
  title: string
  value: string
  sub?: string
  subColor?: string
  icon: string
  color: string
  bg: string
  path: string
}

const overviewCards = computed<OverviewCard[]>(() => {
  const nodes = nodeSummary.value
  const c = counts.value
  const num = (v: number) => (countsReady.value ? String(v) : '-')
  // 过期优先于即将到期：已经失效的证书比快要失效的更需要立刻看到
  const certBad = c.certs_expired > 0 || c.certs_expiring > 0
  // 站点被自动停（超配额 / 被禁用）在管理员视角同样是第一眼的事，口径与用户 / 经销商首页一致
  const sitesBad = countsReady.value && c.sites > 0 && c.sites_running < c.sites
  const certSub = !countsReady.value
    ? '-'
    : c.certs === 0
      ? t('dashboardAdmin.sslNone')
      : c.certs_expired > 0
        ? t('dashboardAdmin.sslExpired', { n: c.certs_expired })
        : c.certs_expiring > 0
          ? t('dashboardAdmin.sslExpiring', { n: c.certs_expiring })
          : t('dashboardAdmin.sslOk')
  return [
    {
      key: 'users',
      title: t('dashboardAdmin.users'),
      value: num(c.users),
      icon: 'material-symbols:group',
      color: '#9254de',
      bg: '#f9f0ff',
      path: '/system/access?tab=users',
    },
    {
      key: 'sites',
      title: t('dashboardAdmin.sites'),
      value: num(c.sites),
      sub: !countsReady.value
        ? '-'
        : c.sites === 0
          ? t('dashboardAdmin.sitesNone')
          : sitesBad
            ? t('dashboardAdmin.sitesStopped', { n: c.sites - c.sites_running })
            : t('dashboardAdmin.sitesAllRunning', { n: c.sites }),
      subColor: sitesBad ? '#f56c6c' : 'var(--el-text-color-secondary)',
      icon: 'material-symbols:public',
      color: '#409eff',
      bg: '#ecf5ff',
      path: '/site/index',
    },
    {
      key: 'certs',
      title: t('dashboardAdmin.certs'),
      value: num(c.certs),
      sub: certSub,
      subColor: certBad ? '#f56c6c' : 'var(--el-text-color-secondary)',
      icon: 'material-symbols:lock',
      color: certBad ? '#f56c6c' : '#13c2c2',
      bg: certBad ? '#fef0f0' : '#e6fffb',
      path: '/ssl-tls/certs',
    },
    {
      key: 'databases',
      title: t('dashboardAdmin.databases'),
      value: num(c.databases),
      icon: 'material-symbols:database',
      color: '#67c23a',
      bg: '#f0f9eb',
      path: '/database/index',
    },
    // 集群关闭时这张卡直接不出现：它的数据来源 /node/overview 已被服务端拒绝，
    // 留一张永远显示 '-' 的卡比没有更让人困惑。少一张卡由 --kpi-count 摊满整行。
    ...(clusterOn.value
      ? [
          {
            key: 'nodes',
            // 没纳管节点时显示 '-'，点进去就是集群大屏
            title: t('dashboardAdmin.clusterNodes'),
            value: nodes && nodes.total ? `${nodes.online}/${nodes.total}` : '-',
            icon: 'material-symbols:dns',
            color: '#e6a23c',
            bg: '#fdf6ec',
            path: '/cluster/monitor',
          },
        ]
      : []),
  ]
})

/** KPI 卡张数（受集群开关影响）：交给 .kpis 网格按张数均分，多一张少一张都摊满整行 */
const kpiCount = computed(() => overviewCards.value.length)

/** 构建信息缺失时 vergen 会返回 unknown，统一不展示内部占位串 */
function meta(value: any) {
  return !value || value === 'unknown' ? '' : String(value)
}

const buildDateText = computed(() => {
  const date = meta(about.value.build_date)
  if (!date) return '-'
  const ts = meta(about.value.build_timestamp)
  const time = ts.length >= 19 ? ts.slice(11, 19) : ''
  return time ? `${date} ${time}` : date
})

const commitText = computed(() => {
  const sha = meta(about.value.git_sha)
  if (!sha) return '-'
  const short = sha.slice(0, 7)
  return about.value.git_dirty === 'true' ? `${short} (dirty)` : short
})

const rustText = computed(() => {
  const version = meta(about.value.rustc_version)
  if (!version) return '-'
  const channel = meta(about.value.rustc_channel)
  return channel ? `${version} (${channel})` : version
})

const targetText = computed(() => {
  const triple = meta(about.value.target_triple)
  if (!triple) return '-'
  const profile = meta(about.value.profile)
  return profile ? `${triple} / ${profile}` : triple
})

const cpuModel = computed(() => {
  const cpu = overview.value.cpu || {}
  const model = cpu.model || sysinfo.value.product_name || '-'
  const cores = cpu.logical_cores || sysinfo.value.cpu_num || 0
  return cores ? `${model} (${cores} ${t('dashboardAdmin.cores')})` : model
})

const cpuCores = computed(() =>
  Number(live.value.cpu_num ?? sysinfo.value.cpu_num ?? overview.value.cpu?.logical_cores ?? 1),
)

/** 负载三个值：实时接口优先，退回系统信息 / 概览 */
function loadValues() {
  const pick = (key: string) =>
    Number(live.value[key] ?? sysinfo.value[key] ?? overview.value.cpu?.[key] ?? 0)
  return { one: pick('loadavg_one'), five: pick('loadavg_five'), fifteen: pick('loadavg_fifteen') }
}

/** 负载百分比按核数归一：4 核跑到 4.0 才算 100% */
const loadAvgPct = computed(() => {
  const one = loadValues().one
  return cpuCores.value ? parseFloat(((one / cpuCores.value) * 100).toFixed(2)) : 0
})

const loadAvgText = computed(() => {
  const { one, five, fifteen } = loadValues()
  if (!one && !five && !fifteen) return '-'
  return `${one.toFixed(2)} / ${five.toFixed(2)} / ${fifteen.toFixed(2)}`
})

const kernelText = computed(
  () => overview.value.kernel_version || sysinfo.value.kernel_version || '-',
)

const cpuUsage = computed(() => {
  const raw = live.value.cpu_usage ?? sysinfo.value.cpu_usage ?? overview.value.cpu?.usage ?? 0
  return Number(Number(raw).toFixed(2))
})

const memoryTotal = computed(() =>
  Number(
    live.value.memory_total_b ??
      sysinfo.value.memory_total_b ??
      overview.value.memory_usage?.total ??
      0,
  ),
)

const memoryAvailable = computed(() =>
  Number(
    live.value.available_memory_b ??
      sysinfo.value.available_memory_b ??
      overview.value.memory_usage?.available ??
      0,
  ),
)

const memoryPct = computed(() => {
  if (!memoryTotal.value) return 0
  return parseFloat(
    (((memoryTotal.value - memoryAvailable.value) / memoryTotal.value) * 100).toFixed(2),
  )
})

const diskUsage = computed<DiskRow[]>(() => {
  const list = overview.value.disk_usage || sysinfo.value.disk_info || []
  return isArray(list) ? (list as DiskRow[]) : []
})

/** 根分区只查一次，三处展示共用 */
const rootDisk = computed(() => diskUsage.value.find((d) => d.mount_point === '/'))

const diskRootPct = computed(() => rootDisk.value?.usage_pct ?? 0)

const systemStats = computed<StatPoint[]>(() => {
  const list = live.value.system_stats
  return isArray(list) ? (list as StatPoint[]) : []
})

const netStats = computed<NetStatPoint[]>(() => {
  const list = live.value.network_stats
  return isArray(list) ? (list as NetStatPoint[]) : []
})

/**
 * 实时网络速率：节点侧每 10s 记一次各网卡增量，取最后一个时间桶求和折算成 B/s。
 */
const netRate = computed(() => {
  const points = netStats.value
  if (!points.length) return { rx: 0, tx: 0 }
  const lastTs = points.reduce((m, p) => (p.created_at > m ? p.created_at : m), 0)
  const seen = new Set<string>()
  let rx = 0
  let tx = 0
  for (let i = points.length - 1; i >= 0; i--) {
    const p = points[i]
    if (p.created_at !== lastTs || seen.has(p.name)) continue
    seen.add(p.name)
    rx += Number(p.received) || 0
    tx += Number(p.transmitted) || 0
  }
  return { rx: rx / 10, tx: tx / 10 }
})

function rateText(v: number): string {
  if (!v || v < 1) return '0 B/s'
  if (v < 1024) return `${v.toFixed(0)} B/s`
  if (v < 1024 * 1024) return `${(v / 1024).toFixed(1)} KB/s`
  return `${(v / 1024 / 1024).toFixed(1)} MB/s`
}

/** 折线点：把任意量纲的序列归一到 100×26 视图框，只表达趋势不标刻度 */
function sparkPoints(series: number[]): string {
  const max = Math.max(...series)
  const min = Math.min(...series)
  const step = series.length > 1 ? 100 / (series.length - 1) : 100
  // 全程无波动时贴中线画平线，否则压在最底边看着像「归零」
  if (max === min) {
    return series.map((_, i) => `${(i * step).toFixed(1)},13`).join(' ')
  }
  return series
    .map((v, i) => `${(i * step).toFixed(1)},${(24 - ((v - min) / (max - min)) * 22).toFixed(1)}`)
    .join(' ')
}

function sparkOf(pick: (p: StatPoint) => number | null): number[] {
  return systemStats.value.map((p) => Number(pick(p) ?? 0))
}

const statusCards = computed(() => {
  const load1m = loadValues().one.toFixed(2)
  return [
    {
      id: 'load',
      icon: 'material-symbols:monitoring',
      title: t('dashboardAdmin.systemLoad'),
      value: loadAvgPct.value,
      color: '#e6a23c',
      spark: sparkOf((p) => p.loadavg_one),
      desc: [
        { label: t('dashboardAdmin.cores'), value: cpuCores.value ? String(cpuCores.value) : '-' },
        { label: t('systemMonitor.load1m'), value: load1m },
      ],
    },
    {
      id: 'cpu',
      icon: 'material-symbols:memory',
      title: 'CPU',
      value: cpuUsage.value,
      color: '#409eff',
      spark: sparkOf((p) => p.cpu_usage),
      desc: [
        { label: t('dashboardAdmin.cores'), value: cpuCores.value ? String(cpuCores.value) : '-' },
        { label: t('dashboardAdmin.usage'), value: `${cpuUsage.value}%` },
      ],
    },
    {
      id: 'memory',
      icon: 'material-symbols:memory',
      title: t('dashboardAdmin.memory'),
      value: memoryPct.value,
      color: '#67c23a',
      spark: sparkOf((p) => p.memory_usage),
      desc: [
        {
          label: t('dashboardAdmin.used'),
          value: memoryTotal.value
            ? `${formatBytes(memoryTotal.value - memoryAvailable.value)} / ${formatBytes(memoryTotal.value)}`
            : '-',
        },
        { label: t('dashboardAdmin.available'), value: formatBytes(memoryAvailable.value) },
      ],
    },
    {
      id: 'disk',
      icon: 'material-symbols:storage',
      title: t('dashboardAdmin.diskRoot'),
      value: diskRootPct.value,
      color: '#f56c6c',
      // 磁盘没有历史采样表，留空不画折线
      spark: [] as number[],
      desc: [
        {
          label: t('dashboardAdmin.used'),
          value: rootDisk.value
            ? `${formatBytes(rootDisk.value.used)} / ${formatBytes(rootDisk.value.total)}`
            : '-',
        },
        {
          label: t('dashboardAdmin.available'),
          value: formatBytes(rootDisk.value?.available ?? 0),
        },
      ],
    },
  ]
})

const networks = computed<NetRow[]>(() => {
  const list = overview.value.networks || []
  return isArray(list) ? (list as NetRow[]) : []
})

function go(path: string) {
  router.push(path)
}

function diskColor(pct: number) {
  if (pct >= 90) return '#f56c6c'
  if (pct >= 70) return '#e6a23c'
  return '#67c23a'
}

/** 实时指标：5s 一轮，只读主控已有的采样表 */
async function loadLive() {
  liveLoading.value = true
  try {
    const [status, cnt] = await Promise.all([getRTStatus({ range: 'live' }), getDashboardCounts()])
    if (status.code === 0) live.value = status.data || {}
    if (cnt.code === 0 && cnt.data) {
      counts.value = cnt.data
      countsReady.value = true
    }
    liveFailed.value = status.code !== 0
  } catch {
    // 保留上一轮数据，只把「刷新失败」标出来，别把整屏指标清零
    liveFailed.value = true
  } finally {
    liveLoading.value = false
    liveReady.value = true
  }
}

/** 慢变量：磁盘 / 网络累计 / 集群节点汇总，60s 一轮 */
async function loadSlow() {
  slowLoading.value = true
  // 先确认开关状态再决定发不发节点请求：ensureLoaded 有并发去重，多轮调用只发一次
  await featureStore.ensureLoaded()
  // 集群关闭时连请求都不发：服务端会直接 403，每 60s 制造一次失败请求毫无意义
  const nodesReq = clusterOn.value ? getNodesOverview() : Promise.resolve(null)
  const [overviewResp, nodesResp] = await Promise.allSettled([getSystemOverview(), nodesReq])
  if (overviewResp.status === 'fulfilled' && overviewResp.value.code === 0)
    overview.value = overviewResp.value.data || {}
  if (nodesResp.status === 'fulfilled' && nodesResp.value?.code === 0)
    nodeSummary.value = nodesResp.value.data?.summary ?? null
  slowLoading.value = false
  slowReady.value = true
}

async function refreshAll() {
  await Promise.all([loadLive(), loadSlow()])
}

const { enabled: autoRefresh, lastUpdated } = useAutoRefresh(loadLive, 5)
useAutoRefresh(loadSlow, 60)

const updatedText = computed(() =>
  lastUpdated.value
    ? t('dashboardAdmin.lastUpdated', { time: new Date(lastUpdated.value).toLocaleTimeString() })
    : t('dashboardAdmin.loading'),
)

onMounted(async () => {
  const [infoResp, aboutResp] = await Promise.allSettled([getSystemInfo(), getSystemAbout()])
  if (infoResp.status === 'fulfilled' && infoResp.value.code === 0)
    sysinfo.value = infoResp.value.data || {}
  if (aboutResp.status === 'fulfilled' && aboutResp.value.code === 0)
    about.value = aboutResp.value.data || {}
  staticLoading.value = false
  staticReady.value = true
})
</script>

<style scoped>
.admin-dashboard {
  padding-bottom: 24px;
}

.toolbar {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 14px;
  margin-bottom: 12px;
}

.refresh-hint {
  font-size: 12px;
  font-weight: normal;
  color: var(--el-text-color-secondary);
}

.refresh-failed {
  display: flex;
  align-items: center;
  gap: 4px;
  font-size: 12px;
  color: var(--el-color-danger);
}

/* 12 列 bento：窄屏单列，宽屏按信息权重分格 */
.bento {
  display: grid;
  grid-template-columns: repeat(12, minmax(0, 1fr));
  gap: 16px;
}

.tile {
  grid-column: span 12;
  border-radius: 10px;
}

/*
 * KPI 卡自成一层网格，宽屏按张数均分：4 张各占 1/4，集群关闭后 3 张各占 1/3。
 * 写死列数的话，少一张卡右下角就会空出一块——看着像布局坏了，而不是功能关了。
 * 窄屏保持一行两张不动：那里 4 列宽的卡片放不下数字。
 */
.kpis {
  grid-column: span 12;
  display: grid;
  gap: 16px;
  grid-template-columns: repeat(2, minmax(0, 1fr));
}

@media (min-width: 992px) {
  .kpis {
    grid-template-columns: repeat(var(--kpi-count, 4), minmax(0, 1fr));
  }

  /* 状态指标吃主格，入口导航吃侧格 */
  .tile--main {
    grid-column: span 8;
  }

  .tile--side {
    grid-column: span 4;
  }
}

@media (min-width: 1200px) {
  /* 明细类按 7:5 错落，避免满屏等大方块 */
  .tile--major {
    grid-column: span 7;
  }

  .tile--minor {
    grid-column: span 5;
  }
}

.tile--full {
  grid-column: span 12;
}

.tile :deep(.el-card__body) {
  padding: 14px 16px;
}

.tile-title {
  font-size: 15px;
  font-weight: 600;
  color: var(--el-text-color-primary);
}

.stat-card {
  /*
   * 尺度分两档：窄屏一行两张、卡片只有 180px 上下，用小档；
   * 宽屏卡片摊到 300px 以上，22px 的图标和数字压不住那片空白，整档放大。
   * 见下方 992px 覆盖——和 .kpis 换列数的断点保持同一个宽度。
   */
  --stat-gap: 12px;
  --stat-icon-box: 40px;
  --stat-icon-size: 20px;
  --stat-icon-radius: 8px;
  --stat-value-size: 22px;
  --stat-title-size: 13px;
  --stat-sub-size: 12px;

  cursor: pointer;
  box-shadow: 0 1px 4px rgba(0, 0, 0, 0.06) !important;
  transition:
    transform 0.15s ease,
    box-shadow 0.15s ease;
}

@media (min-width: 992px) {
  .stat-card {
    --stat-gap: 16px;
    --stat-icon-box: 52px;
    --stat-icon-size: 26px;
    --stat-icon-radius: 10px;
    --stat-value-size: 30px;
    --stat-title-size: 14px;
    --stat-sub-size: 13px;
  }
}

.stat-card:hover {
  transform: translateY(-2px);
  box-shadow: 0 4px 12px rgba(0, 0, 0, 0.08);
}

.stat-card :deep(.el-card__body) {
  padding: 12px 16px;
}

.stat-body {
  display: flex;
  /* 顶对齐而非居中：卡片被网格拉到同行最高那张，居中会让带副标题的卡把图标下推近 10px */
  align-items: flex-start;
  gap: var(--stat-gap);
}

.stat-icon {
  /*
   * 底块尺寸只能写 width/height：el-icon 自带 width/height: 1em，全局又是 border-box，
   * 用 padding 撑不开盒子，反而把字形从 1em 里挤掉（26px 盒子塞 11px padding，图标只剩 4px）。
   * margin 归零是抵消 el-icon 默认的 0 6px，间距统一交给 --stat-gap。
   */
  width: var(--stat-icon-box);
  height: var(--stat-icon-box);
  margin: 0;
  padding: 0;
  font-size: var(--stat-icon-size);
  border-radius: var(--stat-icon-radius);
}

/* meta 是 flex 子项，不给 min-width: 0 长文案会撑破卡片而不是省略号截断 */
.stat-meta {
  min-width: 0;
}

/* 数字与标题同一行、baseline 对齐：卡片由三行压成两行 */
.stat-head {
  display: flex;
  align-items: baseline;
  gap: 8px;
}

.stat-value {
  font-size: var(--stat-value-size);
  font-weight: 600;
  line-height: 1.2;
  font-variant-numeric: tabular-nums;
}

.stat-title {
  min-width: 0;
  overflow: hidden;
  color: var(--el-text-color-secondary);
  font-size: var(--stat-title-size);
  white-space: nowrap;
  text-overflow: ellipsis;
}

/* 卡片副标题：目前只有证书卡带一句风险结论，窄列下省略号收尾，不撑破卡片 */
.stat-sub {
  margin-top: 2px;
  font-size: var(--stat-sub-size);
  line-height: 1.3;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

/* 入口分组：窄屏一组一行，宽屏自动并排，行内只留图标 + 名称 + 箭头 */
.nav-groups {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(190px, 1fr));
  gap: 16px;
}

.nav-group + .nav-group {
  border-top: 1px solid var(--el-border-color-lighter);
  padding-top: 12px;
}

@media (min-width: 992px) {
  .nav-group + .nav-group {
    border-top: none;
    padding-top: 0;
  }
}

.nav-group-title {
  font-size: 12px;
  font-weight: 600;
  letter-spacing: 0.4px;
  color: var(--el-text-color-secondary);
  margin-bottom: 6px;
}

.nav-entry {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 7px 8px;
  border-radius: 8px;
  /* 入口是路由跳转，用链接语义保留中键新开 / 键盘可达 */
  color: inherit;
  text-decoration: none;
  transition: background-color 0.15s ease;
}

.nav-entry:hover {
  background: var(--el-fill-color-light);
}

.nav-entry-icon {
  flex: none;
  font-size: 18px;
  display: flex;
  align-items: center;
  justify-content: center;
}

.nav-entry-title {
  flex: 1;
  min-width: 0;
  font-size: 14px;
  color: var(--el-text-color-primary);
  /* 标题永不折行：放不下省略号收尾，避免「服务器状/态」式难看换行 */
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.nav-entry-arrow {
  flex: none;
  font-size: 16px;
  color: var(--el-text-color-placeholder);
  opacity: 0;
  transition: opacity 0.15s ease;
}

.nav-entry:hover .nav-entry-arrow {
  opacity: 1;
}

.card-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-weight: 600;
}

.refresh-hint {
  font-size: 12px;
  font-weight: normal;
  color: var(--el-text-color-secondary);
}

.about-actions {
  display: flex;
  gap: 16px;
  margin-top: 8px;
  padding-top: 12px;
  border-top: 1px solid var(--el-border-color-lighter);
}

/* 主格内部固定 2×2：比一排四张小卡更好读，窄屏退回单列 */
.metric-grid {
  display: grid;
  grid-template-columns: 1fr;
  gap: 12px;
}

@media (min-width: 576px) {
  .metric-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}

.metric-cell {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
  padding: 12px 14px;
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 10px;
  background: var(--el-fill-color-lighter);
}

.metric-body {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
}

.metric-left {
  flex: 1;
  min-width: 0;
}

.metric-header {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 10px;
}

.metric-icon {
  display: flex;
  align-items: center;
  justify-content: center;
}

.metric-title {
  font-size: 15px;
  font-weight: 600;
  color: var(--el-text-color-primary);
  white-space: nowrap;
}

.metric-desc {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.metric-desc-row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
  font-size: 12px;
  line-height: 1.6;
}

.metric-desc-label {
  color: var(--el-text-color-secondary);
}

.metric-desc-value {
  color: var(--el-text-color-primary);
  font-variant-numeric: tabular-nums;
  text-align: right;
}

.metric-right {
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 2px;
}

/* 迷你走势线：贴在仪表盘下方，只表趋势不表刻度 */
.metric-spark {
  width: 76px;
  height: 20px;
  opacity: 0.75;
}

.net-rate {
  display: flex;
  gap: 20px;
  margin-bottom: 10px;
  font-size: 12px;
  color: var(--el-text-color-secondary);
  font-variant-numeric: tabular-nums;
}
</style>
