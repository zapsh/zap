<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <div class="cpanel-home">
    <!-- 刷新状态条：数字新不新、有没有取到，都要让用户看得见 -->
    <div class="toolbar">
      <span v-if="hasFailed" class="refresh-failed">
        <el-icon><Icon icon="material-symbols:error-outline" /></el-icon>
        {{ t('dashboardCpanel.refreshFailed') }}
      </span>
      <span v-else class="refresh-hint">{{ updatedText }}</span>
      <el-switch
        v-model="autoRefresh"
        size="small"
        :active-text="t('dashboardCpanel.autoRefresh')"
      />
      <el-button size="small" :icon="Refresh" :loading="refreshing" @click="refreshNow">
        {{ t('dashboardCpanel.refresh') }}
      </el-button>
    </div>

    <section class="bento">
      <!-- 欢迎横幅 -->
      <el-card shadow="never" class="tile tile--full welcome-card">
        <div class="welcome">
          <el-avatar :size="56" :src="account.avatar || undefined" class="welcome-avatar">
            {{ (account.nickname || account.username || '?').slice(0, 1).toUpperCase() }}
          </el-avatar>
          <div class="welcome-main">
            <div class="welcome-greet">
              {{ greeting }}，{{
                account.nickname || account.username || t('dashboardCpanel.guest')
              }}
            </div>
            <div class="welcome-sub">
              <el-tag v-if="pkg.name" size="small" type="primary" effect="light">{{
                pkg.name
              }}</el-tag>
              <span class="muted">{{ todayText }}</span>
            </div>
          </div>
          <div class="welcome-actions">
            <el-button type="primary" :icon="Plus" @click="goCreateSite">
              {{ t('dashboardCpanel.createSite') }}
            </el-button>
          </div>
        </div>
      </el-card>

      <!-- 关键数字：每张卡除数量外再带一句结论，点进去就是对应管理页 -->
      <el-card
        v-for="c in statCards"
        :key="c.key"
        shadow="hover"
        class="tile tile--kpi stat-card"
        @click="router.push(c.path)"
      >
        <div class="stat-body">
          <el-icon class="stat-icon" :style="{ color: c.color, background: c.bg }">
            <Icon :icon="c.icon" />
          </el-icon>
          <div class="stat-meta">
            <div class="stat-value">{{ c.value }}</div>
            <div class="stat-title">{{ c.title }}</div>
            <div class="stat-sub" :style="{ color: c.subColor }">{{ c.sub }}</div>
          </div>
        </div>
      </el-card>

      <!-- 账户信息（侧格） -->
      <el-card shadow="never" class="tile tile--side">
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardCpanel.generalInfo') }}</span>
          </div>
        </template>
        <el-descriptions :column="1" label-width="96px">
          <el-descriptions-item :label="t('dashboardCpanel.currentUser')">
            {{ account.nickname || account.username || '—' }}
            <span v-if="account.username" class="muted">{{
              t('dashboardCpanel.usernameParen', { name: account.username })
            }}</span>
          </el-descriptions-item>
          <el-descriptions-item :label="t('dashboardCpanel.loginEmail')">{{
            account.email || '—'
          }}</el-descriptions-item>
          <el-descriptions-item :label="t('dashboardCpanel.homeDir')">{{
            account.home_dir || '—'
          }}</el-descriptions-item>
          <el-descriptions-item :label="t('dashboardCpanel.lastLoginIp')">{{
            account.last_login_ip || '—'
          }}</el-descriptions-item>
          <el-descriptions-item :label="t('dashboardCpanel.lastLoginTime')">{{
            fmtTime(account.last_login_time)
          }}</el-descriptions-item>
          <el-descriptions-item :label="t('dashboardCpanel.sharedIp')">{{
            server.public_ip || '—'
          }}</el-descriptions-item>
          <el-descriptions-item :label="t('dashboardCpanel.os')">{{
            server.os_name_version || server.os_name || '—'
          }}</el-descriptions-item>
          <el-descriptions-item :label="t('dashboardCpanel.webserver')">{{
            server.webserver || '—'
          }}</el-descriptions-item>
          <el-descriptions-item :label="t('dashboardCpanel.server')">{{
            server.host_name || '—'
          }}</el-descriptions-item>
        </el-descriptions>
      </el-card>

      <!-- 使用情况（主格） -->
      <el-card
        shadow="never"
        class="tile tile--main usage-card"
        v-loading="dataLoading && !dataReady"
        :element-loading-text="t('dashboardCpanel.loading')"
      >
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardCpanel.usage') }}</span>
            <el-tag v-if="pkg.name && !packageBound" size="small" type="info" effect="plain">
              {{ t('dashboardCpanel.packageUnboundGlobal') }}
            </el-tag>
          </div>
        </template>

        <!-- 配额四项统一带进度条：原先站点·域名只有文字，看不出逼近上限 -->
        <div class="quota-list">
          <div v-for="q in quotas" :key="q.label" class="quota-item">
            <div class="q-top">
              <span class="q-label">{{ q.label }}</span>
              <span class="q-value"
                >{{ q.used }} <span class="muted">/ {{ q.limit }}</span></span
              >
              <span class="q-pct" :style="{ color: q.color }">{{ q.pctText }}</span>
            </div>
            <div class="q-bar">
              <el-progress
                :percentage="q.pct"
                :color="q.color"
                :stroke-width="6"
                :show-text="false"
              />
            </div>
            <div v-if="q.free" class="q-free muted">{{ q.free }}</div>
          </div>
        </div>

        <!-- 套餐与权限压成一行，不再单独占三行表格 -->
        <div class="spec-line">
          <span class="spec-item">
            <el-icon class="spec-icon"><Icon icon="material-symbols:storefront" /></el-icon>
            {{ t('dashboardCpanel.package') }}：{{
              pkg.name || t('dashboardCpanel.packageUnbound')
            }}
          </span>
          <span class="spec-item">
            <el-icon class="spec-icon"><Icon icon="material-symbols:apps" /></el-icon>
            {{ t('dashboardCpanel.statApps') }}：{{ numOrDash(ready.apps, stats.apps) }}
          </span>
          <span class="spec-item">
            <el-icon class="spec-icon"><Icon icon="material-symbols:terminal" /></el-icon>
            {{ t('dashboardCpanel.sshTerminal') }}：{{ sshText }}
          </span>
          <span class="spec-item">
            <el-icon class="spec-icon"><Icon icon="material-symbols:dns" /></el-icon>
            {{ t('dashboardCpanel.reverseProxy') }}：{{
              pkg.allow_proxy ? t('dashboardCpanel.allow') : t('dashboardCpanel.deny')
            }}
          </span>
        </div>
      </el-card>

      <!-- 需要处理（侧格）：把散在各处的风险汇成行动清单 -->
      <el-card
        shadow="never"
        class="tile tile--minor"
        v-loading="dataLoading && !dataReady"
        :element-loading-text="t('dashboardCpanel.loading')"
      >
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardCpanel.attention') }}</span>
            <el-tag v-if="alerts.length" size="small" type="danger" effect="plain">{{
              alerts.length
            }}</el-tag>
          </div>
        </template>
        <div v-if="alerts.length" class="alert-list">
          <RouterLink v-for="a in alerts" :key="a.text" :to="a.path" class="alert-entry">
            <el-icon class="alert-icon" :style="{ color: a.color }">
              <Icon :icon="a.icon" />
            </el-icon>
            <span class="alert-text">{{ a.text }}</span>
            <el-icon class="nav-entry-arrow">
              <Icon icon="material-symbols:chevron-right-rounded" />
            </el-icon>
          </RouterLink>
        </div>
        <div v-else class="all-good">
          <el-icon class="all-good-icon"><Icon icon="material-symbols:check-circle" /></el-icon>
          <span>{{
            dataReady ? t('dashboardCpanel.attentionOk') : t('dashboardCpanel.loading')
          }}</span>
        </div>
      </el-card>

      <!-- 最近动态（主格，固定高度内部滚动） -->
      <el-card shadow="never" class="tile tile--major activity-card">
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardCpanel.recentActivity') }}</span>
            <el-link type="primary" :underline="false" @click="router.push('/profile')">
              {{ t('dashboardCpanel.viewAllLogs') }}
              <el-icon class="link-arrow"><Icon icon="material-symbols:arrow-forward" /></el-icon>
            </el-link>
          </div>
        </template>
        <div class="act-scroll">
          <el-timeline v-if="activities.length">
            <el-timeline-item
              v-for="(a, i) in activities"
              :key="i"
              :timestamp="fmtTs(a.time)"
              :color="a.color"
              placement="top"
            >
              <div class="act-title">
                <el-icon class="act-icon"><Icon :icon="a.icon" /></el-icon>
                <span>{{ a.title }}</span>
              </div>
              <div v-if="a.sub" class="act-sub muted">{{ a.sub }}</div>
            </el-timeline-item>
          </el-timeline>
          <el-empty v-else :description="t('dashboardCpanel.recentEmpty')" :image-size="60" />
        </div>
      </el-card>

      <!-- 快捷入口：一行紧凑条，与数据卡不争版面 -->
      <el-card shadow="never" class="tile tile--full">
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardCpanel.quickEntries') }}</span>
          </div>
        </template>
        <div class="nav-entries">
          <RouterLink v-for="e in entries" :key="e.path" :to="e.path" class="nav-entry">
            <el-icon class="nav-entry-icon" :style="{ color: e.color }">
              <Icon :icon="e.icon" />
            </el-icon>
            <span class="nav-entry-title">{{ e.title }}</span>
            <el-icon class="nav-entry-arrow">
              <Icon icon="material-symbols:chevron-right-rounded" />
            </el-icon>
          </RouterLink>
        </div>
      </el-card>
    </section>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, onMounted } from 'vue'
import { useI18n } from 'vue-i18n'
import { RouterLink, useRouter } from 'vue-router'
import { Icon, Plus, Refresh } from '@/icons'
import { formatBytes } from '@/utils/fmt'
import { useAutoRefresh } from '@/composables/useAutoRefresh'
import { useUserStore } from '@/stores/user'
import { getSystemInfo, getDashboardCounts } from '@/api/dashboard'
import { getUserInfo, getMyLoginHistory } from '@/api/user'
import type { LoginRecordItem } from '@/api/user'
import { getNotices, getUnreadCount } from '@/api/notice'
import type { NoticeMessage } from '@/api/notice'
import { getCertList } from '@/api/ssl'
import type { SslCertItem } from '@/api/ssl'
import { listAllApps } from '@/api/site'
import { http } from '@/utils/request'

interface ActivityItem {
  time: number
  icon: string
  color: string
  title: string
  sub?: string
}

/** 取数来源：某个接口失败只影响它自己那几张卡，不整页报错 */
type SourceKey = 'account' | 'site' | 'cert' | 'counts' | 'apps' | 'notice' | 'activity'

/** 证书「即将到期」阈值，与 Let's Encrypt 的续期窗口一致 */
const EXPIRING_DAYS = 30
const DAY_SEC = 86400

const { t } = useI18n()
const router = useRouter()
const userStore = useUserStore()

const stats = ref({ total: 0, running: 0, domains: 0, ssl: 0, apps: 0, databases: 0 })
const certs = ref<SslCertItem[]>([])
const unread = ref(0)

const ready = ref<Record<SourceKey, boolean>>({
  account: false,
  site: false,
  cert: false,
  counts: false,
  apps: false,
  notice: false,
  activity: false,
})
const failed = ref<Record<SourceKey, boolean>>({
  account: false,
  site: false,
  cert: false,
  counts: false,
  apps: false,
  notice: false,
  activity: false,
})
const hasFailed = computed(() => Object.values(failed.value).some(Boolean))

/** 未就绪显示占位符，别把「没取到」显示成「真的是 0」 */
function numOrDash(isReady: boolean, value: number) {
  return isReady ? value : '—'
}

// ── 统计卡（站点 / 域名 / 证书 / 数据库，各带一句结论） ────────
const certRisk = computed(() => {
  const now = Date.now() / 1000
  let expired = 0
  let expiring = 0
  for (const c of certs.value) {
    const na = Number(c.not_after) || 0
    if (!na) continue
    if (na < now) expired += 1
    else if (na - now < EXPIRING_DAYS * DAY_SEC) expiring += 1
  }
  return { expired, expiring }
})

const statCards = computed(() => {
  const risk = certRisk.value
  const sslSub = !ready.value.cert
    ? t('dashboardCpanel.loading')
    : risk.expired
      ? t('dashboardCpanel.sslExpired', { n: risk.expired })
      : risk.expiring
        ? t('dashboardCpanel.sslExpiring', { n: risk.expiring })
        : t('dashboardCpanel.sslOk')
  const sslBad = risk.expired > 0 || risk.expiring > 0
  const allStopped = ready.value.site && stats.value.total > 0 && stats.value.running === 0

  return [
    {
      key: 'sites',
      title: t('dashboardCpanel.statSites'),
      value: numOrDash(ready.value.site, stats.value.total),
      sub: ready.value.site
        ? allStopped
          ? t('dashboardCpanel.allStopped')
          : t('dashboardCpanel.runningOf', { n: stats.value.running })
        : t('dashboardCpanel.loading'),
      subColor: allStopped ? 'var(--el-color-danger)' : 'var(--el-text-color-secondary)',
      icon: 'material-symbols:public',
      color: 'var(--el-color-primary)',
      bg: 'var(--el-color-primary-light-9)',
      path: '/site/index',
    },
    {
      key: 'domains',
      title: t('dashboardCpanel.statDomains'),
      value: numOrDash(ready.value.site, stats.value.domains),
      sub: pkg.value.max_domains
        ? t('dashboardCpanel.domainLimit', { n: pkg.value.max_domains })
        : t('dashboardCpanel.noLimit'),
      subColor: 'var(--el-text-color-secondary)',
      icon: 'material-symbols:language',
      color: 'var(--el-color-warning)',
      bg: 'var(--el-color-warning-light-9)',
      path: '/site/index',
    },
    {
      key: 'ssl',
      title: t('dashboardCpanel.statSsl'),
      value: numOrDash(ready.value.cert, certs.value.length),
      sub: sslSub,
      subColor: sslBad ? 'var(--el-color-danger)' : 'var(--el-text-color-secondary)',
      icon: 'material-symbols:lock',
      color: sslBad ? 'var(--el-color-danger)' : 'var(--el-color-success)',
      bg: sslBad ? 'var(--el-color-danger-light-9)' : 'var(--el-color-success-light-9)',
      path: '/ssl-tls/certs',
    },
    {
      key: 'databases',
      title: t('dashboardCpanel.statDatabases'),
      value: numOrDash(ready.value.counts, stats.value.databases),
      sub: t('dashboardCpanel.databaseSub'),
      subColor: 'var(--el-text-color-secondary)',
      icon: 'material-symbols:database',
      color: 'var(--el-color-info)',
      bg: 'var(--el-color-info-light-9)',
      path: '/database/index',
    },
  ]
})

// ── 欢迎横幅 ─────────────────────────────────────────────
const greeting = computed(() => {
  const h = new Date().getHours()
  if (h < 6 || h >= 22) return t('dashboardCpanel.greetNight')
  if (h < 12) return t('dashboardCpanel.greetMorning')
  if (h < 14) return t('dashboardCpanel.greetNoon')
  if (h < 18) return t('dashboardCpanel.greetAfternoon')
  return t('dashboardCpanel.greetEvening')
})

const todayText = computed(() =>
  new Date().toLocaleDateString(undefined, {
    year: 'numeric',
    month: 'long',
    day: 'numeric',
    weekday: 'long',
  }),
)

function goCreateSite() {
  router.push('/site/index')
}

// ── 账户 / 套餐 / 服务器信息 ─────────────────────────────────
const account = ref<Record<string, any>>({})
const server = ref<Record<string, any>>({})
const packageBound = ref(false)
const pkg = ref<Record<string, any>>({})

const fmtTime = (ts?: number) => (ts ? new Date(ts * 1000).toLocaleString() : '—')
const fmtTs = (ts?: number) => (ts ? new Date(ts * 1000).toLocaleString() : '—')

/** 配额着色用主题变量，暗色模式下不会刺眼 */
function usageColor(pct: number): string {
  if (pct >= 90) return 'var(--el-color-danger)'
  if (pct >= 75) return 'var(--el-color-warning)'
  return 'var(--el-color-success)'
}
/** 上限 <=0 视为不限，百分比按 0 处理 */
function usagePct(used: number, limit: number): number {
  if (!limit || limit <= 0) return 0
  return Math.max(0, Math.min(100, Math.round((used / limit) * 100)))
}

const diskUsed = computed(() => Number(account.value.disk_used_bytes) || 0)
const bwUsed = computed(() => Number(account.value.bandwidth_used_bytes) || 0)
const diskQuota = computed(() => (Number(pkg.value.disk_quota_mb) || 0) * 1024 * 1024)
const bwQuota = computed(() => (Number(pkg.value.max_bandwidth_mb) || 0) * 1024 * 1024)
const diskPct = computed(() => usagePct(diskUsed.value, diskQuota.value))
const bwPct = computed(() => usagePct(bwUsed.value, bwQuota.value))

const sshText = computed(() =>
  packageBound.value
    ? pkg.value.allow_ssh
      ? t('dashboardCpanel.allow')
      : t('dashboardCpanel.deny')
    : t('dashboardCpanel.allowUnbound'),
)

/** 配额四项统一「已用 / 上限 + 进度条 + 剩余」 */
const quotas = computed(() => {
  const byteRow = (label: string, used: number, limit: number) => {
    const pct = usagePct(used, limit)
    return {
      label,
      used: used ? formatBytes(used) : '0 B',
      limit: limit > 0 ? formatBytes(limit) : t('dashboardCpanel.noLimit'),
      pct,
      pctText: limit > 0 ? `${pct}%` : t('dashboardCpanel.noLimit'),
      color: limit > 0 ? usageColor(pct) : 'var(--el-text-color-secondary)',
      free:
        limit > 0 && pct >= 75
          ? t('dashboardCpanel.freeOf', { v: formatBytes(Math.max(0, limit - used)) })
          : '',
    }
  }
  const countRow = (label: string, used: number, limitRaw?: number) => {
    const limit = Number(limitRaw) || 0
    const pct = usagePct(used, limit)
    return {
      label,
      used: t('dashboardCpanel.countUnit', { n: used }),
      limit:
        limit > 0 ? t('dashboardCpanel.countUnit', { n: limit }) : t('dashboardCpanel.noLimit'),
      pct,
      pctText: limit > 0 ? `${pct}%` : t('dashboardCpanel.noLimit'),
      color: limit > 0 ? usageColor(pct) : 'var(--el-text-color-secondary)',
      free: '',
    }
  }
  return [
    byteRow(t('dashboardCpanel.diskQuota'), diskUsed.value, diskQuota.value),
    byteRow(t('dashboardCpanel.bandwidth'), bwUsed.value, bwQuota.value),
    countRow(t('dashboardCpanel.siteCount'), stats.value.total, pkg.value.max_sites),
    countRow(t('dashboardCpanel.domainCount'), stats.value.domains, pkg.value.max_domains),
  ]
})

// ── 需要处理：把风险汇成可点进去的行动清单 ────────────────────
const alerts = computed(() => {
  const list: Array<{ text: string; path: string; icon: string; color: string }> = []
  const risk = certRisk.value
  if (ready.value.cert && (risk.expired || risk.expiring)) {
    list.push({
      text: risk.expired
        ? t('dashboardCpanel.sslExpired', { n: risk.expired })
        : t('dashboardCpanel.sslExpiring', { n: risk.expiring }),
      path: '/ssl-tls/certs',
      icon: 'material-symbols:lock',
      color: risk.expired ? 'var(--el-color-danger)' : 'var(--el-color-warning)',
    })
  }
  if (ready.value.site && stats.value.total > 0 && stats.value.running === 0) {
    list.push({
      text: t('dashboardCpanel.allStopped'),
      path: '/site/index',
      icon: 'material-symbols:public',
      color: 'var(--el-color-danger)',
    })
  }
  if (ready.value.account && diskQuota.value > 0 && diskPct.value >= 75) {
    list.push({
      text: t('dashboardCpanel.diskUsedPct', { pct: diskPct.value }),
      path: '/files/index',
      icon: 'material-symbols:storage',
      color: usageColor(diskPct.value),
    })
  }
  if (ready.value.account && bwQuota.value > 0 && bwPct.value >= 75) {
    list.push({
      text: t('dashboardCpanel.bwUsedPct', { pct: bwPct.value }),
      path: '/site/index',
      icon: 'material-symbols:speed',
      color: usageColor(bwPct.value),
    })
  }
  if (ready.value.notice && unread.value > 0) {
    list.push({
      text: t('dashboardCpanel.unreadNotices', { n: unread.value }),
      path: '/messages',
      icon: 'material-symbols:notifications',
      color: 'var(--el-color-primary)',
    })
  }
  return list
})

// ── 快捷入口：只放用户日常真会用的 ───────────────────────────
const entries = computed(() => [
  {
    title: t('dashboardCpanel.itemSite'),
    path: '/site/index',
    icon: 'material-symbols:public',
    color: 'var(--el-color-primary)',
  },
  {
    title: t('dashboardCpanel.itemFiles'),
    path: '/files/index',
    icon: 'material-symbols:folder',
    color: 'var(--el-color-warning)',
  },
  {
    title: t('dashboardCpanel.itemDatabase'),
    path: '/database/index',
    icon: 'material-symbols:database',
    color: 'var(--el-color-info)',
  },
  {
    title: t('dashboardCpanel.statSsl'),
    path: '/ssl-tls/certs',
    icon: 'material-symbols:lock',
    color: 'var(--el-color-success)',
  },
  {
    title: t('dashboardCpanel.itemBackup'),
    path: '/backup/index',
    icon: 'material-symbols:cloud-upload',
    color: 'var(--el-color-primary)',
  },
  {
    title: t('dashboardCpanel.itemTerminal'),
    path: '/terminal/index',
    icon: 'material-symbols:terminal',
    color: 'var(--el-color-info)',
  },
  {
    title: t('dashboardCpanel.itemTeam'),
    path: '/team/index',
    icon: 'material-symbols:group',
    color: 'var(--el-color-warning)',
  },
])

/** 各来源返回 true=取到数据，false=接口异常，由 loadData 记录到 ready/failed */
async function loadAccount() {
  account.value = { ...userStore.userInfo }
  const res = await getUserInfo()
  const d = res?.data as any
  if (res?.code !== 0 || !d) return false
  account.value = { ...account.value, ...d }
  packageBound.value = !!d.package_bound
  pkg.value = d.package || {}
  return true
}

/** 站点列表接口没有分页，这里只为拿 total / running / 域名总数 */
async function loadSites() {
  const res = await http.get<{ code: number; data: any }>('/site/list')
  const d = res?.data as any
  if (res?.code !== 0 || !d) return false
  let domains = 0
  if (Array.isArray(d.rows)) {
    for (const s of d.rows) domains += (s.domains || []).length
  }
  stats.value = { ...stats.value, total: d.total || 0, running: d.running || 0, domains }
  return true
}

async function loadCerts() {
  const res = await getCertList()
  if (res?.code !== 0) return false
  certs.value = Array.isArray(res.data) ? (res.data as SslCertItem[]) : []
  stats.value = { ...stats.value, ssl: certs.value.length }
  return true
}

/** 数据库数走聚合接口：后端一条 SQL 按可见范围统计，比拉列表再数便宜 */
async function loadCounts() {
  const res = await getDashboardCounts()
  if (res?.code !== 0 || !res.data) return false
  stats.value = { ...stats.value, databases: res.data.databases || 0 }
  return true
}

async function loadApps() {
  const payload = (await listAllApps()) as any
  if (payload?.code !== 0) return false
  const d = payload?.data
  const n = Array.isArray(d) ? d.length : Array.isArray(d?.rows) ? d.rows.length : d?.total
  stats.value = { ...stats.value, apps: typeof n === 'number' ? n : 0 }
  return true
}

async function loadUnread() {
  const res = await getUnreadCount()
  if (res?.code !== 0 || !res.data) return false
  unread.value = res.data.unread || 0
  return true
}

// ── 最近动态（登录记录 + 站内信，合并时间线） ──────────────
const activities = ref<ActivityItem[]>([])

async function loadActivity() {
  const [lh, nt] = await Promise.allSettled([
    getMyLoginHistory({ page: 1, page_size: 10 }),
    getNotices({ page: 1, page_size: 10 }),
  ])
  const items: ActivityItem[] = []
  if (lh.status === 'fulfilled' && lh.value?.data) {
    ;(lh.value.data as LoginRecordItem[]).forEach((r) => {
      const ok = r.status === 'success'
      items.push({
        time: r.created_at,
        icon: ok ? 'material-symbols:login' : 'material-symbols:gpp-maybe',
        color: ok ? '#67c23a' : '#f56c6c',
        title:
          r.status === 'success'
            ? t('dashboardCpanel.recentLoginSuccess')
            : r.status === '2fa_failed'
              ? t('dashboardCpanel.recentLogin2faFailed')
              : t('dashboardCpanel.recentLoginFailed'),
        sub: `IP: ${r.ip || '-'}${r.user_agent ? ' · ' + r.user_agent : ''}`,
      })
    })
  }
  if (nt.status === 'fulfilled' && nt.value?.data?.list) {
    ;(nt.value.data.list as NoticeMessage[]).forEach((n) => {
      items.push({
        time: n.created_at,
        icon: 'material-symbols:notifications',
        color: n.is_read ? '#909399' : '#409eff',
        title: n.title,
        sub: n.body,
      })
    })
  }
  items.sort((a, b) => b.time - a.time)
  activities.value = items.slice(0, 10)
  return lh.status === 'fulfilled' || nt.status === 'fulfilled'
}

// ── 刷新编排：服务器信息基本不变只取一次，其余 60s 一轮且彼此并行 ──
const dataLoading = ref(false)
const dataReady = ref(false)
const refreshing = ref(false)

async function loadData() {
  dataLoading.value = true
  const tasks: Array<[SourceKey, () => Promise<unknown>]> = [
    ['account', loadAccount],
    ['site', loadSites],
    ['cert', loadCerts],
    ['counts', loadCounts],
    ['apps', loadApps],
    ['notice', loadUnread],
    ['activity', loadActivity],
  ]
  await Promise.all(
    tasks.map(async ([key, fn]) => {
      try {
        const ok = await fn()
        failed.value[key] = ok === false
        if (ok !== false) ready.value[key] = true
      } catch {
        failed.value[key] = true
      }
    }),
  )
  dataLoading.value = false
  dataReady.value = true
}

async function loadStatic() {
  try {
    const res = await getSystemInfo()
    if (res?.code === 0 && res.data) server.value = res.data
  } catch {
    /* 服务器信息取不到就留空，不影响配额与动态 */
  }
}

onMounted(() => {
  void loadStatic()
})

const { enabled: autoRefresh, lastUpdated, refresh } = useAutoRefresh(loadData, 60)

async function refreshNow() {
  refreshing.value = true
  try {
    await Promise.all([loadStatic(), refresh()])
  } finally {
    refreshing.value = false
  }
}

const updatedText = computed(() =>
  lastUpdated.value
    ? t('dashboardCpanel.lastUpdated', { time: new Date(lastUpdated.value).toLocaleTimeString() })
    : t('dashboardCpanel.loading'),
)
</script>

<style scoped>
/* 外层 .app-main 已有 20px 内边距，这里只留底部呼吸位 */
.cpanel-home {
  padding-bottom: 8px;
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
  color: var(--el-text-color-secondary);
}

.refresh-failed {
  display: flex;
  align-items: center;
  gap: 4px;
  font-size: 12px;
  color: var(--el-color-danger);
}

/* 12 列 bento：窄屏单列，宽屏按信息权重分格，不再是一排等大卡片 */
.bento {
  display: grid;
  grid-template-columns: repeat(12, minmax(0, 1fr));
  gap: 16px;
}
.tile {
  grid-column: span 12;
  border-radius: 10px;
}
.tile--kpi {
  grid-column: span 6;
}
@media (min-width: 992px) {
  .tile--kpi {
    grid-column: span 3;
  }
  .tile--main {
    grid-column: span 8;
  }
  .tile--side {
    grid-column: span 4;
  }
}
@media (min-width: 1200px) {
  .tile--major {
    grid-column: span 7;
  }
  .tile--minor {
    grid-column: span 5;
  }
}
.tile :deep(.el-card__header) {
  padding: 12px 16px;
}
.tile :deep(.el-card__body) {
  padding: 14px 16px;
}

.welcome-actions {
  display: flex;
  align-items: center;
  gap: 8px;
}

/* 欢迎横幅 */
.welcome-card {
  border: none;
  background: linear-gradient(120deg, var(--el-color-primary-light-9), var(--el-bg-color));
}
.welcome {
  display: flex;
  align-items: center;
  gap: 16px;
}
.welcome-avatar {
  flex: none;
  background: var(--el-color-primary);
  color: #fff;
  font-weight: 600;
}
.welcome-main {
  flex: 1;
  min-width: 0;
}
.welcome-greet {
  font-size: 20px;
  font-weight: 600;
  color: var(--el-text-color-primary);
}
.welcome-sub {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-top: 6px;
}
.muted {
  color: var(--el-text-color-secondary);
}

/* KPI 卡可点：给一点可点击反馈 */
.stat-card {
  cursor: pointer;
  transition:
    transform 0.15s ease,
    box-shadow 0.15s ease;
}
.stat-card:hover {
  transform: translateY(-1px);
}

.stat-body {
  display: flex;
  align-items: center;
  gap: 12px;
}

.stat-icon {
  font-size: 22px;
  padding: 8px;
  border-radius: 8px;
}

.stat-value {
  font-size: 22px;
  font-weight: 600;
  line-height: 1.2;
}

.stat-title {
  font-size: 13px;
  color: var(--el-text-color-secondary);
}

/* 副行：数量之外的结论（运行中 / 即将到期 / 不限） */
.stat-sub {
  margin-top: 2px;
  font-size: 12px;
  line-height: 1.3;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.card-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-weight: 600;
}

.tile-title {
  font-size: 14px;
}

/* 使用情况：每项「标签 + 已用/上限 + 百分比」一行，下面跟进度条 */
.quota-item {
  padding: 9px 2px;
  border-bottom: 1px solid var(--el-border-color-lighter);
}
.quota-item:last-child {
  border-bottom: none;
}
.q-top {
  display: flex;
  align-items: baseline;
  gap: 10px;
}
.q-label {
  flex: none;
  width: 76px;
  font-size: 13px;
  color: var(--el-text-color-secondary);
}
.q-value {
  flex: 1;
  min-width: 0;
  font-size: 13px;
  color: var(--el-text-color-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.q-pct {
  flex: none;
  font-size: 12px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}
.q-bar {
  margin-top: 6px;
}
.q-bar :deep(.el-progress-bar__outer) {
  background-color: var(--el-fill-color-light);
  border-radius: 999px;
  overflow: hidden;
}
.q-bar :deep(.el-progress-bar__inner) {
  border-radius: 999px;
}
.q-free {
  margin-top: 3px;
  font-size: 12px;
}

/* 套餐与权限：一行小标签，替掉原先三行表格 */
.spec-line {
  display: flex;
  flex-wrap: wrap;
  gap: 8px 16px;
  margin-top: 12px;
  padding-top: 12px;
  border-top: 1px dashed var(--el-border-color-lighter);
}
.spec-item {
  display: flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.spec-icon {
  font-size: 15px;
  color: var(--el-color-primary);
}

/* 需要处理：风险条目可直接点进对应页面 */
.alert-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.alert-entry {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px;
  border-radius: 8px;
  color: inherit;
  text-decoration: none;
  transition: background-color 0.15s ease;
}
.alert-entry:hover {
  background: var(--el-fill-color-light);
}
.alert-icon {
  flex: none;
  font-size: 18px;
}
.alert-text {
  flex: 1;
  min-width: 0;
  font-size: 13px;
  line-height: 1.4;
}
.all-good {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 14px 6px;
  font-size: 13px;
  color: var(--el-text-color-secondary);
}
.all-good-icon {
  font-size: 20px;
  color: var(--el-color-success);
}

/* 快捷入口：一行紧凑条 */
.nav-entries {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(160px, 1fr));
  gap: 4px;
}
.nav-entry {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px;
  border-radius: 8px;
  color: inherit;
  text-decoration: none;
  transition: background-color 0.15s ease;
}
.nav-entry:hover {
  background: var(--el-fill-color-light);
}
.nav-entry-icon {
  flex: none;
  font-size: 20px;
}
.nav-entry-title {
  flex: 1;
  min-width: 0;
  font-size: 13px;
  font-weight: 500;
  color: var(--el-text-color-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.nav-entry-arrow {
  flex: none;
  font-size: 16px;
  color: var(--el-text-color-secondary);
  opacity: 0;
  transition: opacity 0.15s ease;
}
.nav-entry:hover .nav-entry-arrow {
  opacity: 1;
}

/* 最近动态：固定高度，内部滚动 */
.act-scroll {
  max-height: 320px;
  overflow-y: auto;
  padding-right: 4px;
}
.link-arrow {
  margin-left: 2px;
  font-size: 14px;
}
.act-title {
  display: flex;
  align-items: center;
  gap: 6px;
  font-weight: 500;
  color: var(--el-text-color-primary);
}
.act-icon {
  font-size: 18px;
}
.act-sub {
  margin-top: 2px;
  font-size: 12px;
  word-break: break-all;
}
</style>
