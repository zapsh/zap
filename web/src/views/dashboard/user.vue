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
            <!-- 数字与标题挤到同一行：三行变两行，卡片更紧凑 -->
            <div class="stat-head">
              <span class="stat-value">{{ c.value }}</span>
              <span class="stat-title">{{ c.title }}</span>
            </div>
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
            {{ t('dashboardCpanel.statApps') }}：{{ numOrDash(ready.counts, counts.apps) }}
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

        <!-- 近 30 天流量：只表趋势。日志未解析过会是空的，给一句话而不是画一张空图 -->
        <div class="trend">
          <div class="trend-head">
            <span class="trend-title">{{
              t('dashboardCpanel.trafficTrend', { d: TRAFFIC_DAYS })
            }}</span>
            <span class="trend-total">{{
              ready.traffic ? formatBytes(trafficTotal) : t('dashboardCpanel.loading')
            }}</span>
          </div>
          <div v-if="trafficBars.length" class="trend-bars">
            <div
              v-for="b in trafficBars"
              :key="b.day"
              class="trend-bar"
              :style="{ height: b.height + '%' }"
              :title="`${b.label} · ${formatBytes(b.bytes)} · ${b.requests}`"
            />
          </div>
          <div v-else-if="ready.traffic" class="trend-empty muted">
            {{ t('dashboardCpanel.trafficEmpty') }}
          </div>
        </div>
      </el-card>

      <!-- 我的站点：哪几个站没在跑一眼看见，就地启停，不必先进列表页 -->
      <el-card
        shadow="never"
        class="tile tile--full sites-card"
        v-loading="dataLoading && !dataReady"
        :element-loading-text="t('dashboardCpanel.loading')"
      >
        <template #header>
          <div class="card-header">
            <span class="tile-title">{{ t('dashboardCpanel.mySites') }}</span>
            <el-link type="primary" :underline="false" @click="router.push('/site/index')">
              {{ t('dashboardCpanel.viewAllSites') }}
              <el-icon class="link-arrow"><Icon icon="material-symbols:arrow-forward" /></el-icon>
            </el-link>
          </div>
        </template>
        <div v-if="sites.length" class="site-list">
          <div v-for="s in sites" :key="s.id" class="site-row">
            <div class="site-name">
              <span class="site-title">{{ s.name || s.domain || `#${s.id}` }}</span>
              <span v-if="s.domain && s.domain !== s.name" class="site-domain muted">{{
                s.domain
              }}</span>
            </div>
            <el-button
              v-if="canManage"
              link
              size="small"
              :type="siteStateTag(s)"
              :loading="siteStateLoading === s.id"
              :title="siteRunState(s) === 'running' ? t('site.clickStop') : t('site.clickStart')"
              class="site-state"
              @click.stop="toggleSite(s)"
            >
              {{ siteStateText(s) }}
            </el-button>
            <el-tag v-else size="small" :type="siteStateTag(s)" effect="plain" class="site-state">
              {{ siteStateText(s) }}
            </el-tag>
            <div class="site-metric">
              <span class="muted">{{ t('dashboardCpanel.siteTrafficMonth') }}</span>
              <span>{{ formatBytes(s.traffic_month_bytes) }}</span>
            </div>
            <div class="site-metric">
              <span class="muted">{{ t('dashboardCpanel.siteDisk') }}</span>
              <span>{{ s.disk_used_bytes ? formatBytes(s.disk_used_bytes) : '—' }}</span>
            </div>
          </div>
        </div>
        <div v-else-if="ready.sites" class="sites-empty muted">
          {{ t('dashboardCpanel.noSites') }}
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
          <span>{{ alertFooter }}</span>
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
import { ElMessage } from 'element-plus'
import { RouterLink, useRouter } from 'vue-router'
import { Icon, Plus, Refresh } from '@/icons'
import { formatBytes } from '@/utils/fmt'
import { useAutoRefresh } from '@/composables/useAutoRefresh'
import { useUserStore } from '@/stores/user'
import {
  getSystemInfo,
  getDashboardCounts,
  getDashboardTraffic,
  getDashboardSites,
  emptyDashboardCounts,
} from '@/api/dashboard'
import type { TrafficPoint, DashboardSite } from '@/api/dashboard'
import { setSiteState, resolveSiteRunState } from '@/api/site'
import { getUserInfo, getMyLoginHistory } from '@/api/user'
import type { LoginRecordItem } from '@/api/user'
import { getNotices } from '@/api/notice'
import type { NoticeMessage } from '@/api/notice'

interface ActivityItem {
  time: number
  icon: string
  color: string
  title: string
  sub?: string
}

/** 取数来源：某个接口失败只影响它自己那几张卡，不整页报错 */
type SourceKey = 'account' | 'counts' | 'traffic' | 'sites' | 'activity'

/** 走势回看天数 */
const TRAFFIC_DAYS = 30
/** 首页站点摘要条数 */
const SITE_LIMIT = 6
/** 超过这个天数没有成功备份就提醒 */
const BACKUP_STALE_DAYS = 7
const DAY_SEC = 86400

const { t } = useI18n()
const router = useRouter()
const userStore = useUserStore()

// 站点 / 域名 / 证书 / 应用 / 数据库 / 未读 / 备份全部来自一个聚合接口
const counts = ref(emptyDashboardCounts())
const traffic = ref<TrafficPoint[]>([])
const sites = ref<DashboardSite[]>([])
/** 只读账号与演示账号可看不可改 */
const canManage = computed(() => !userStore.readOnly && !userStore.roles.includes('demo'))

const ready = ref<Record<SourceKey, boolean>>({
  account: false,
  counts: false,
  traffic: false,
  sites: false,
  activity: false,
})
const failed = ref<Record<SourceKey, boolean>>({
  account: false,
  counts: false,
  traffic: false,
  sites: false,
  activity: false,
})
const hasFailed = computed(() => Object.values(failed.value).some(Boolean))

/** 未就绪显示占位符，别把「没取到」显示成「真的是 0」 */
function numOrDash(isReady: boolean, value: number) {
  return isReady ? value : '—'
}

/** 后端已按 not_after > 0 过滤，这里直接取计数 */
const certRisk = computed(() => ({
  expired: counts.value.certs_expired,
  expiring: counts.value.certs_expiring,
}))

// ── 统计卡（站点 / 域名 / 证书 / 数据库，各带一句结论） ────────
const statCards = computed(() => {
  const c = counts.value
  const ok = ready.value.counts
  const risk = certRisk.value
  const sslSub = !ok
    ? t('dashboardCpanel.loading')
    : !c.certs
      ? t('dashboardCpanel.sslNone')
      : risk.expired
        ? t('dashboardCpanel.sslExpired', { n: risk.expired })
        : risk.expiring
          ? t('dashboardCpanel.sslExpiring', { n: risk.expiring })
          : t('dashboardCpanel.sslOk')
  const sslBad = risk.expired > 0 || risk.expiring > 0
  const allStopped = ok && c.sites > 0 && c.sites_running === 0
  const noSite = ok && c.sites === 0

  return [
    {
      key: 'sites',
      title: t('dashboardCpanel.statSites'),
      value: numOrDash(ok, c.sites),
      sub: !ok
        ? t('dashboardCpanel.loading')
        : allStopped
          ? t('dashboardCpanel.allStopped')
          : t('dashboardCpanel.runningOf', { n: c.sites_running }),
      subColor: allStopped ? 'var(--el-color-danger)' : 'var(--el-text-color-secondary)',
      icon: 'material-symbols:public',
      color: 'var(--el-color-primary)',
      bg: 'var(--el-color-primary-light-9)',
      path: '/site/index',
    },
    {
      key: 'domains',
      title: t('dashboardCpanel.statDomains'),
      value: numOrDash(ok, c.domains),
      sub: noSite
        ? t('dashboardCpanel.domainHintNone')
        : pkg.value.max_domains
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
      value: numOrDash(ok, c.certs),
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
      value: numOrDash(ok, c.databases),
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
    countRow(t('dashboardCpanel.siteCount'), counts.value.sites, pkg.value.max_sites),
    countRow(t('dashboardCpanel.domainCount'), counts.value.domains, pkg.value.max_domains),
  ]
})

// ── 近 30 天流量走势：柱状，只表趋势不标刻度 ──────────────────
const trafficTotal = computed(() => traffic.value.reduce((s, p) => s + (p.bytes || 0), 0))
const trafficBars = computed(() => {
  const max = Math.max(...traffic.value.map((p) => p.bytes || 0), 0)
  return traffic.value.map((p) => ({
    day: p.day,
    label: `${p.day.slice(4, 6)}/${p.day.slice(6, 8)}`,
    // 有量但远小于峰值时至少给 4% 高度，否则看着像 0
    height: max > 0 ? Math.max(4, Math.round(((p.bytes || 0) / max) * 100)) : 0,
    bytes: p.bytes,
    requests: p.requests,
  }))
})

// ── 需要处理：把风险汇成可点进去的行动清单 ────────────────────
const alerts = computed(() => {
  const list: Array<{ text: string; path: string; icon: string; color: string }> = []
  const c = counts.value
  const risk = certRisk.value
  if (ready.value.counts && (risk.expired || risk.expiring)) {
    list.push({
      text: risk.expired
        ? t('dashboardCpanel.sslExpired', { n: risk.expired })
        : t('dashboardCpanel.sslExpiring', { n: risk.expiring }),
      path: '/ssl-tls/certs',
      icon: 'material-symbols:lock',
      color: risk.expired ? 'var(--el-color-danger)' : 'var(--el-color-warning)',
    })
  }
  if (ready.value.counts && c.sites > 0 && c.sites_running === 0) {
    list.push({
      text: t('dashboardCpanel.allStopped'),
      path: '/site/index',
      icon: 'material-symbols:public',
      color: 'var(--el-color-danger)',
    })
  }
  // 备份：从未备份 / 最近一次失败 / 超过 7 天没成功备份
  if (ready.value.counts) {
    if (c.backup_last_status === -1) {
      list.push({
        text: t('dashboardCpanel.backupFailed'),
        path: '/backup/index',
        icon: 'material-symbols:cloud-off',
        color: 'var(--el-color-danger)',
      })
    } else if (!c.backup_last_at) {
      list.push({
        text: t('dashboardCpanel.backupNone'),
        path: '/backup/index',
        icon: 'material-symbols:cloud-upload',
        color: 'var(--el-color-warning)',
      })
    } else if (
      c.backup_last_status === 1 &&
      Date.now() / 1000 - c.backup_last_at > BACKUP_STALE_DAYS * DAY_SEC
    ) {
      list.push({
        text: t('dashboardCpanel.backupStale', { d: BACKUP_STALE_DAYS }),
        path: '/backup/index',
        icon: 'material-symbols:cloud-upload',
        color: 'var(--el-color-warning)',
      })
    }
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
  if (ready.value.counts && c.notices_unread > 0) {
    list.push({
      text: t('dashboardCpanel.unreadNotices', { n: c.notices_unread }),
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

/**
 * 一次取回首页全部计数（站点 / 域名 / 证书到期 / 应用 / 数据库 / 未读 / 备份）。
 *
 * 此前这里要串行打 /site/list（无分页、整表拉回再在前端数域名）、
 * /ssl/cert/list、/site/app/list_all、/user/notices/unread 四个接口。
 */
async function loadCounts() {
  const res = await getDashboardCounts()
  if (res?.code !== 0 || !res.data) return false
  counts.value = { ...emptyDashboardCounts(), ...res.data }
  return true
}

async function loadTraffic() {
  const res = await getDashboardTraffic(TRAFFIC_DAYS)
  if (res?.code !== 0 || !res.data) return false
  traffic.value = Array.isArray(res.data.points) ? res.data.points : []
  return true
}

async function loadSites() {
  const res = await getDashboardSites(SITE_LIMIT)
  if (res?.code !== 0 || !res.data) return false
  sites.value = Array.isArray(res.data.items) ? res.data.items : []
  return true
}

/** 运行状态：库里 run_state 为空的老数据按 status 兜底（与站点列表共用推导） */
function siteRunState(s: DashboardSite) {
  return resolveSiteRunState(s)
}

// 状态文案与站点列表页共用 site.* 词条，避免两处叫法不一致
const siteStateText = (s: DashboardSite) => {
  const v = siteRunState(s)
  return v === 'running'
    ? t('site.stateRunning')
    : v === 'maintenance'
      ? t('site.stateMaintenance')
      : t('site.stateStopped')
}
const siteStateTag = (s: DashboardSite) => {
  const v = siteRunState(s)
  return v === 'running' ? 'success' : v === 'maintenance' ? 'warning' : 'info'
}

const siteStateLoading = ref(0)
/** 点状态标签启停；成功后顺带刷新计数（运行中站点数会变） */
async function toggleSite(s: DashboardSite) {
  if (!canManage.value || siteStateLoading.value) return
  siteStateLoading.value = s.id
  try {
    const next = siteRunState(s) === 'running' ? 'stopped' : 'running'
    const res = await setSiteState(s.id, next)
    if (res?.code === 0) {
      ElMessage.success(res.message || t('site.stateUpdated'))
      await Promise.all([loadSites(), loadCounts()])
    } else {
      ElMessage.error(res?.message || t('dashboardCpanel.siteStateFailed'))
    }
  } catch {
    // 请求异常也要把界面拉回真实状态，否则标签停在点击前的值
    ElMessage.error(t('dashboardCpanel.siteStateFailed'))
    loadSites()
  } finally {
    siteStateLoading.value = 0
  }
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
        color: ok ? 'var(--el-color-success)' : 'var(--el-color-danger)',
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
        color: n.is_read ? 'var(--el-text-color-secondary)' : 'var(--el-color-primary)',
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

/**
 * 风险清单为空时的落款。计数或配额没取到时不能说「一切正常」——
 * 那等于把接口故障翻译成好消息。
 */
const alertFooter = computed(() => {
  if (!dataReady.value) return t('dashboardCpanel.loading')
  if (failed.value.counts || failed.value.account) return t('dashboardCpanel.attentionUnknown')
  return t('dashboardCpanel.attentionOk')
})

async function loadData() {
  dataLoading.value = true
  const tasks: Array<[SourceKey, () => Promise<unknown>]> = [
    ['account', loadAccount],
    ['counts', loadCounts],
    ['traffic', loadTraffic],
    ['sites', loadSites],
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
  /* 尺度分两档：窄屏卡片窄用小档，宽屏一行四张后整档放大，与管理员首页同一套 */
  --stat-gap: 12px;
  --stat-icon-box: 40px;
  --stat-icon-size: 20px;
  --stat-icon-radius: 8px;
  --stat-value-size: 22px;
  --stat-title-size: 13px;
  --stat-sub-size: 12px;

  cursor: pointer;
  transition:
    transform 0.15s ease,
    box-shadow 0.15s ease;
}
.stat-card:hover {
  transform: translateY(-1px);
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

.stat-body {
  display: flex;
  /* 顶对齐而非居中：卡片被网格拉到同行最高那张，居中会让带副标题的卡把图标下推近 10px */
  align-items: flex-start;
  gap: var(--stat-gap);
}

.stat-icon {
  /* 底块尺寸只能写 width/height：el-icon 自带 1em 宽高，全局 border-box 下 padding 撑不开盒子，只会挤掉字形 */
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
}

.stat-title {
  min-width: 0;
  overflow: hidden;
  color: var(--el-text-color-secondary);
  font-size: var(--stat-title-size);
  white-space: nowrap;
  text-overflow: ellipsis;
}

/* 副行：数量之外的结论（运行中 / 即将到期 / 不限） */
.stat-sub {
  margin-top: 2px;
  font-size: var(--stat-sub-size);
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

/* 流量走势：一行柱状，高度按峰值归一 */
.trend {
  margin-top: 14px;
  padding-top: 12px;
  border-top: 1px dashed var(--el-border-color-lighter);
}
.trend-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  margin-bottom: 8px;
}
.trend-title {
  font-size: 13px;
  color: var(--el-text-color-secondary);
}
.trend-total {
  font-size: 13px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  color: var(--el-text-color-primary);
}
.trend-bars {
  display: flex;
  align-items: flex-end;
  gap: 2px;
  height: 46px;
}
.trend-bar {
  flex: 1;
  min-width: 2px;
  border-radius: 2px 2px 0 0;
  background: var(--el-color-primary-light-5);
  transition: background-color 0.15s ease;
}
.trend-bar:hover {
  background: var(--el-color-primary);
}
.trend-empty {
  padding: 10px 0 2px;
  font-size: 12px;
}

/* 我的站点：整行一行站，窄屏折成两列 */
.sites-card :deep(.el-card__body) {
  padding-top: 6px;
  padding-bottom: 8px;
}
.site-list {
  display: flex;
  flex-direction: column;
}
.site-row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 96px 150px 150px;
  align-items: center;
  gap: 14px;
  padding: 9px 8px;
  border-radius: 8px;
  transition: background-color 0.15s ease;
}
.site-row:hover {
  background: var(--el-fill-color-light);
}
.site-row + .site-row {
  border-top: 1px solid var(--el-border-color-lighter);
}
.site-name {
  display: flex;
  flex-direction: column;
  min-width: 0;
  gap: 2px;
}
.site-title {
  overflow: hidden;
  font-size: 13px;
  font-weight: 500;
  color: var(--el-text-color-primary);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.site-domain {
  overflow: hidden;
  font-size: 12px;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.site-state {
  justify-self: start;
  font-size: 12px;
}
.site-metric {
  display: flex;
  align-items: baseline;
  gap: 6px;
  font-size: 13px;
  font-variant-numeric: tabular-nums;
  color: var(--el-text-color-primary);
}
.site-metric .muted {
  font-size: 12px;
}
.sites-empty {
  padding: 12px 6px;
  font-size: 13px;
}

@media (max-width: 992px) {
  .site-row {
    grid-template-columns: minmax(0, 1fr) 88px;
    row-gap: 4px;
  }
  .site-metric {
    grid-column: 2;
    justify-self: end;
  }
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
.nav-entry:hover .nav-entry-arrow,
/* 风险条目用的也是这个箭头，漏写选择器会一直 opacity:0 看不见 */
.alert-entry:hover .nav-entry-arrow {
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
