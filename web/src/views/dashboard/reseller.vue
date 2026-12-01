<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <div class="cpanel-home">
    <!-- 欢迎横幅 -->
    <el-card shadow="never" class="welcome-card">
      <div class="welcome">
        <el-avatar :size="56" :src="account.avatar || undefined" class="welcome-avatar">
          {{ (account.nickname || account.username || '?').slice(0, 1).toUpperCase() }}
        </el-avatar>
        <div class="welcome-main">
          <div class="welcome-greet">
            {{ greeting }}，{{ account.nickname || account.username || t('dashboardCpanel.guest') }}
          </div>
          <div class="welcome-sub">
            <el-tag size="small" type="warning" effect="light">{{
              t('dashboardReseller.roleTag')
            }}</el-tag>
            <el-tag v-if="pkg.name" size="small" type="primary" effect="light">{{
              pkg.name
            }}</el-tag>
            <span class="muted">{{ todayText }}</span>
            <span v-if="hasFailed" class="updated-text refresh-failed">
              <el-icon><Icon icon="material-symbols:error-outline" /></el-icon>
              {{ t('dashboardCpanel.refreshFailed') }}
            </span>
            <span v-else class="muted updated-text">{{ updatedText }}</span>
          </div>
        </div>
        <div class="welcome-actions">
          <el-switch
            v-model="autoRefresh"
            size="small"
            :active-text="t('dashboardCpanel.autoRefresh')"
          />
          <el-button
            text
            bg
            :icon="Refresh"
            :loading="refreshing"
            :title="t('dashboardCpanel.refresh')"
            @click="refreshNow()"
          />
          <el-button v-if="customersEntry" type="primary" :icon="Plus" @click="goCustomers()">
            {{ t('dashboardReseller.manageCustomers') }}
          </el-button>
        </div>
      </div>
    </el-card>

    <!-- 统计卡片 -->
    <el-row :gutter="16" class="stat-row">
      <el-col v-for="c in statCards" :key="c.key" :xs="12" :sm="8" :lg="c.span">
        <el-card shadow="hover" class="stat-card">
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
      </el-col>
    </el-row>

    <!-- 客户数上限提示：没取到数之前不显示，否则「0 / 上限 50」是在骗人 -->
    <div
      v-if="capHint"
      class="cap-hint"
      :class="{
        'cap-hint--warn': capNear && !capReached,
        'cap-hint--danger': capReached,
      }"
    >
      <el-icon><Icon icon="material-symbols:group" /></el-icon>
      <span>{{
        t('dashboardReseller.customerCap', { used: counts.users, max: account.max_users })
      }}</span>
      <span v-if="capReached" class="cap-strong">
        {{ t('dashboardReseller.customerCapReached') }}
      </span>
    </div>

    <!-- 常规信息 + 使用情况 -->
    <el-row :gutter="16" class="info-row">
      <!-- 常规信息 -->
      <el-col :xs="24" :sm="10">
        <el-card shadow="hover" class="info-card">
          <template #header>
            <div class="card-header">
              <span>{{ t('dashboardCpanel.generalInfo') }}</span>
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
      </el-col>

      <!-- 使用情况 -->
      <el-col :xs="24" :sm="14">
        <el-card shadow="hover" class="info-card usage-card">
          <template #header>
            <div class="card-header">
              <span>{{ t('dashboardCpanel.usage') }}</span>
              <el-tag v-if="pkg.name && !packageBound" size="small" type="info" effect="plain">
                {{ t('dashboardCpanel.packageUnboundGlobal') }}
              </el-tag>
            </div>
          </template>

          <!-- 规格表：标签 / 数值 / 进度条 / 百分比 四列对齐，仅磁盘·流量带进度条 -->
          <div class="usage-list">
            <div class="usage-item">
              <span class="u-label">{{ t('dashboardCpanel.package') }}</span>
              <span class="u-value">{{ pkg.name || t('dashboardCpanel.packageUnbound') }}</span>
            </div>
            <div class="usage-item">
              <span class="u-label">{{ t('dashboardCpanel.diskQuota') }}</span>
              <span class="u-value">
                {{ account.disk_used_bytes ? formatBytes(account.disk_used_bytes) : '0 B' }}
                <span class="muted"> / {{ fmtMb(pkg.disk_quota_mb) }}</span>
              </span>
              <div class="u-bar">
                <el-progress
                  :percentage="diskPct"
                  :color="diskColor"
                  :stroke-width="7"
                  :show-text="false"
                />
              </div>
              <span class="u-pct" :style="{ color: diskColor }">{{
                pkg.disk_quota_mb > 0 ? diskPct + '%' : t('dashboardCpanel.noLimit')
              }}</span>
            </div>
            <div class="usage-item">
              <span class="u-label">{{ t('dashboardCpanel.bandwidth') }}</span>
              <span class="u-value">
                {{
                  account.bandwidth_used_bytes ? formatBytes(account.bandwidth_used_bytes) : '0 B'
                }}
                <span class="muted"> / {{ fmtMb(pkg.max_bandwidth_mb) }}</span>
              </span>
              <div class="u-bar">
                <el-progress
                  :percentage="bwPct"
                  :color="bwColor"
                  :stroke-width="7"
                  :show-text="false"
                />
              </div>
              <span class="u-pct" :style="{ color: bwColor }">{{
                pkg.max_bandwidth_mb > 0 ? bwPct + '%' : t('dashboardCpanel.noLimit')
              }}</span>
            </div>
            <div class="usage-item">
              <span class="u-label">{{ t('dashboardCpanel.siteCount') }}</span>
              <span class="u-value">
                {{ t('dashboardCpanel.countUnit', { n: counts.sites }) }}
                <span class="muted">{{
                  t('dashboardCpanel.siteLimit', { n: fmtLimit(pkg.max_sites) })
                }}</span>
              </span>
            </div>
            <div class="usage-item">
              <span class="u-label">{{ t('dashboardCpanel.domainCount') }}</span>
              <span class="u-value">
                <span class="muted">{{
                  t('dashboardCpanel.domainLimit', { n: fmtLimit(pkg.max_domains) })
                }}</span>
              </span>
            </div>
            <div class="usage-item">
              <span class="u-label">{{ t('dashboardCpanel.sshTerminal') }}</span>
              <span class="u-value">{{
                packageBound
                  ? pkg.allow_ssh
                    ? t('dashboardCpanel.allow')
                    : t('dashboardCpanel.deny')
                  : t('dashboardCpanel.allowUnbound')
              }}</span>
            </div>
            <div class="usage-item">
              <span class="u-label">{{ t('dashboardCpanel.reverseProxy') }}</span>
              <span class="u-value">{{
                pkg.allow_proxy ? t('dashboardCpanel.allow') : t('dashboardCpanel.deny')
              }}</span>
            </div>
          </div>
        </el-card>
      </el-col>
    </el-row>

    <!-- 需要处理：链接只指向 reseller 真能进的路径（/ssl-tls 对该角色未开放） -->
    <el-card shadow="hover" class="alert-card" v-loading="!firstDone">
      <template #header>
        <div class="card-header">
          <span>{{ t('dashboardCpanel.attention') }}</span>
          <el-tag v-if="alerts.length" size="small" type="danger" effect="plain">
            {{ alerts.length }}
          </el-tag>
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

    <!-- 客户概览 -->
    <el-card shadow="hover" class="customer-card">
      <template #header>
        <div class="card-header">
          <span>{{ t('dashboardReseller.customerOverview') }}</span>
          <el-button
            v-if="customersEntry"
            link
            type="primary"
            :icon="ArrowRight"
            @click="goCustomers()"
          >
            {{ t('dashboardCpanel.viewAll') }}
          </el-button>
        </div>
      </template>
      <el-table
        :data="customers"
        size="default"
        v-loading="!firstDone"
        :empty-text="customerEmptyText"
      >
        <el-table-column :label="t('dashboardReseller.colUser')" min-width="160">
          <template #default="{ row }">
            <div class="cell-user">
              <!-- 点名字进客户管理页并按用户名筛好，比只有表头一个出口顺手；
                   功能关掉后进不去，就只留个名字 -->
              <el-link
                v-if="customersEntry"
                type="primary"
                :underline="false"
                @click="goCustomers(row.username)"
              >
                <span class="cell-name">{{ row.nickname || row.username }}</span>
              </el-link>
              <span v-else class="cell-name">{{ row.nickname || row.username }}</span>
              <span class="muted">@{{ row.username }}</span>
            </div>
          </template>
        </el-table-column>
        <el-table-column :label="t('dashboardReseller.colPackage')" min-width="120">
          <template #default="{ row }">
            <el-tag v-if="row.package_name" size="small" effect="plain">{{
              row.package_name
            }}</el-tag>
            <span v-else class="muted">{{ t('dashboardReseller.noPackage') }}</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('dashboardReseller.colStatus')" width="100">
          <template #default="{ row }">
            <el-tag :type="statusMeta(row.status).type" size="small" effect="light">
              {{ statusMeta(row.status).label }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column :label="t('dashboardReseller.colDisk')" min-width="140">
          <template #default="{ row }">
            {{ row.disk_used_bytes ? formatBytes(row.disk_used_bytes) : '0 B' }}
          </template>
        </el-table-column>
        <el-table-column :label="t('dashboardReseller.colLastLogin')" min-width="160">
          <template #default="{ row }">
            <span class="muted">{{ fmtTime(row.last_login_time) }}</span>
          </template>
        </el-table-column>
      </el-table>
    </el-card>
  </div>
</template>

<script setup lang="ts">
import { onMounted, ref, computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import { Icon, Plus, ArrowRight, Refresh } from '@/icons'
import { formatBytes } from '@/utils/fmt'
import { useAutoRefresh } from '@/composables/useAutoRefresh'
import { useUserStore } from '@/stores/user'
import { usePermissionStore } from '@/stores/permission'
import { useUserStatus } from '@/utils/userStatus'
import {
  getSystemInfo,
  getDashboardCounts,
  getDashboardCustomers,
  emptyDashboardCounts,
} from '@/api/dashboard'
import type { DashboardCounts, DashboardCustomer } from '@/api/dashboard'
import { getUserInfo } from '@/api/user'

const { t } = useI18n()
const { meta: statusMeta } = useUserStatus()
const router = useRouter()
const permissionStore = usePermissionStore()
const userStore = useUserStore()

// ── 数据来源就绪状态 ───────────────────────────────────────
// 首页是聚合视图：任一接口挂了都不该整页报错，但「没取到」绝不能显示成「真的是 0」。
type SourceKey = 'account' | 'counts' | 'customers'
const ready = ref<Record<SourceKey, boolean>>({ account: false, counts: false, customers: false })
const failed = ref<Record<SourceKey, boolean>>({
  account: false,
  counts: false,
  customers: false,
})
const hasFailed = computed(() => Object.values(failed.value).some(Boolean))
/** 第一轮加载是否结束（决定卡片是转圈还是显示空态） */
const firstDone = ref(false)

/** 未就绪显示占位符，别把「没取到」显示成「0」 */
function numOrDash(isReady: boolean, value: number) {
  return isReady ? value : '—'
}

// ── 账号 / 套餐：客户上限与配额都来自这里 ────────────────────
const account = ref<Record<string, any>>({})
const server = ref<Record<string, any>>({})
const packageBound = ref(false)
const pkg = ref<Record<string, any>>({})

// ── 统计卡片（经销商：名下客户 / 站点总数 / 数据库总数） ──
const counts = ref<DashboardCounts>(emptyDashboardCounts())

/** 客户数上限：<=0 表示不限 */
const customerCap = computed(() => Number(account.value.max_users) || 0)
const capReached = computed(() => customerCap.value > 0 && counts.value.users >= customerCap.value)
const capNear = computed(
  () => customerCap.value > 0 && counts.value.users >= Math.ceil(customerCap.value * 0.9),
)
/** 上限提示得两个数都取到才说得上话，否则「0 / 上限 50」是假信息 */
const capHint = computed(() => customerCap.value > 0 && ready.value.account && ready.value.counts)

const statCards = computed(() => {
  const c = counts.value
  const ok = ready.value.counts
  const stopped = c.sites - c.sites_running
  // 过期与即将到期任一存在就把卡片转红，和站长首页同一套判断
  const certBad = c.certs_expired > 0 || c.certs_expiring > 0
  return [
    {
      key: 'customers',
      title: t('dashboardReseller.statCustomers'),
      value: numOrDash(ok, c.users),
      sub: !ok
        ? t('dashboardCpanel.loading')
        : customerCap.value > 0
          ? t('dashboardReseller.capLeft', { n: Math.max(0, customerCap.value - c.users) })
          : t('dashboardCpanel.noLimit'),
      subColor: capReached.value
        ? 'var(--el-color-danger)'
        : capNear.value
          ? 'var(--el-color-warning)'
          : 'var(--el-text-color-secondary)',
      icon: 'material-symbols:group',
      color: 'var(--el-color-primary)',
      bg: 'var(--el-color-primary-light-9)',
      span: 6,
    },
    {
      key: 'sites',
      title: t('dashboardCpanel.statSites'),
      value: numOrDash(ok, c.sites),
      // 客户站点被自动停（超配额 / 被禁用）是经销商最该第一时间看见的事
      sub: !ok
        ? t('dashboardCpanel.loading')
        : !c.sites
          ? t('dashboardCpanel.noSites')
          : stopped > 0
            ? t('dashboardReseller.sitesStopped', { n: stopped })
            : t('dashboardReseller.sitesAllRunning', { n: c.sites }),
      subColor:
        ok && c.sites > 0 && c.sites_running === 0
          ? 'var(--el-color-danger)'
          : stopped > 0
            ? 'var(--el-color-warning)'
            : 'var(--el-text-color-secondary)',
      icon: 'material-symbols:public',
      color: 'var(--el-color-success)',
      bg: 'var(--el-color-success-light-9)',
      span: 6,
    },
    {
      key: 'certs',
      title: t('dashboardCpanel.statSsl'),
      value: numOrDash(ok, c.certs),
      // 名下客户的证书过期，经销商往往是最后一个知道的：这里直接给结论，不用去翻列表
      sub: !ok
        ? t('dashboardCpanel.loading')
        : !c.certs
          ? t('dashboardCpanel.sslNone')
          : c.certs_expired > 0
            ? t('dashboardCpanel.sslExpired', { n: c.certs_expired })
            : c.certs_expiring > 0
              ? t('dashboardCpanel.sslExpiring', { n: c.certs_expiring })
              : t('dashboardCpanel.sslOk'),
      subColor: certBad ? 'var(--el-color-danger)' : 'var(--el-text-color-secondary)',
      icon: 'material-symbols:lock',
      color: certBad ? 'var(--el-color-danger)' : 'var(--el-color-success)',
      bg: certBad ? 'var(--el-color-danger-light-9)' : 'var(--el-color-success-light-9)',
      span: 6,
    },
    {
      key: 'databases',
      title: t('dashboardCpanel.statDatabases'),
      value: numOrDash(ok, c.databases),
      sub: ok ? t('dashboardReseller.dbsIncludeCustomers') : t('dashboardCpanel.loading'),
      subColor: 'var(--el-text-color-secondary)',
      icon: 'material-symbols:database',
      color: 'var(--el-color-warning)',
      bg: 'var(--el-color-warning-light-9)',
      span: 6,
    },
  ]
})

// ── 客户概览 ─────────────────────────────────────────────
const customers = ref<DashboardCustomer[]>([])
const CUSTOMER_LIMIT = 6

const customerEmptyText = computed(() =>
  failed.value.customers
    ? t('dashboardReseller.customerFailed')
    : t('dashboardReseller.customerEmpty'),
)

/**
 * 「客户管理」功能关掉后这条路由压根没注册（菜单是动态路由的唯一来源），点进去只有 404。
 * 首页面板按角色选，reseller 用户又读不到开关状态（那个接口只给管理员），于是拿菜单树自查：
 * 判据与侧栏同源，不会出现「侧栏已经没了、首页还在给入口」。
 */
const customersEntry = computed(() =>
  permissionStore.menus.some((m) => m.name === 'reseller-users'),
)

// reseller 的客户管理路由（父路由重定向到 /reseller/users/index）
function goCustomers(username?: string) {
  router.push(username ? { path: '/reseller/users', query: { username } } : '/reseller/users')
}

/** 后端已按 owner_id 收敛并倒序取前 N，前端不再整表拉回自己排序 */
async function loadCustomers() {
  const res = await getDashboardCustomers(CUSTOMER_LIMIT)
  if (res?.code !== 0 || !res.data) return false
  customers.value = Array.isArray(res.data.items) ? res.data.items : []
  return true
}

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

// ── 常规信息 + 使用情况 ─────────────────────────────────────
const fmtTime = (ts: number) => (ts ? new Date(ts * 1000).toLocaleString() : '—')
/** 数值上限展示：<=0 表示不限 */
const fmtLimit = (v?: number) =>
  !Number(v) ? t('dashboardCpanel.noLimit') : t('dashboardCpanel.countUnit', { n: v })
/** MB 容量展示：>= 1024 换算成 GB */
const fmtMb = (v?: number) => {
  const mb = Number(v) || 0
  if (mb <= 0) return t('dashboardCpanel.noLimit')
  return mb >= 1024 ? `${(mb / 1024).toFixed(1).replace(/\.0$/, '')} GB` : `${mb} MB`
}

/** 磁盘用量百分比（配额 0 = 不限，按 0 处理） */
const diskPct = computed(() => {
  const quotaMb = Number(pkg.value.disk_quota_mb) || 0
  const used = Number(account.value.disk_used_bytes) || 0
  if (!quotaMb) return 0
  const pct = (used / (quotaMb * 1024 * 1024)) * 100
  return Math.max(0, Math.min(100, Math.round(pct)))
})
/** 本月流量百分比 */
const bwPct = computed(() => {
  const quotaMb = Number(pkg.value.max_bandwidth_mb) || 0
  const used = Number(account.value.bandwidth_used_bytes) || 0
  if (!quotaMb) return 0
  const pct = (used / (quotaMb * 1024 * 1024)) * 100
  return Math.max(0, Math.min(100, Math.round(pct)))
})
/** 用量着色：>=90 危险 / >=75 警告 / 其余正常（走主题变量，深色模式不发白） */
function usageColor(pct: number): string {
  if (pct >= 90) return 'var(--el-color-danger)'
  if (pct >= 75) return 'var(--el-color-warning)'
  return 'var(--el-color-success)'
}
const diskColor = computed(() => usageColor(diskPct.value))
const bwColor = computed(() => usageColor(bwPct.value))

async function loadAccount() {
  // 本地已有信息先铺上，接口挂了也不至于整块空白
  account.value = { ...userStore.userInfo }
  const res = await getUserInfo()
  if (res?.code !== 0 || !res.data) return false
  const d = res.data as any
  account.value = { ...account.value, ...d }
  packageBound.value = !!d.package_bound
  pkg.value = d.package || {}
  return true
}

async function loadServer() {
  const res = await getSystemInfo()
  if (res?.code !== 0 || !res.data) return false
  server.value = res.data
  return true
}

async function loadCounts() {
  const res = await getDashboardCounts()
  if (res?.code !== 0 || !res.data) return false
  counts.value = { ...counts.value, ...res.data }
  return true
}

// ── 需要处理 ───────────────────────────────────────────────
const DAY_SEC = 86400
/** 超过这个天数没有成功备份就提醒一次 */
const BACKUP_STALE_DAYS = 7

/**
 * 风险清单。这些字段 `/dashboard/counts` 早就返回了，之前全被丢掉。
 *
 * 链接只放 reseller 真能进的路径：`/ssl-tls` 的 `meta.roles` 是 `admin,user`，
 * 所以「客户证书过期」这条先不上——数字统计里含客户证书，点进去却是 404 更糟。
 * 「客户额度用满」同理要过 customersEntry：管理员把客户管理功能关掉后那条路由也不在了。
 */
const alerts = computed(() => {
  const list: Array<{ text: string; path: string; icon: string; color: string }> = []
  const c = counts.value
  if (customersEntry.value && capHint.value && capReached.value) {
    list.push({
      text: t('dashboardReseller.customerCapReached'),
      path: '/reseller/users',
      icon: 'material-symbols:group',
      color: 'var(--el-color-danger)',
    })
  }
  if (ready.value.counts && c.sites > 0 && c.sites_running === 0) {
    list.push({
      text: t('dashboardCpanel.allStopped'),
      path: '/site/index',
      icon: 'material-symbols:public-off',
      color: 'var(--el-color-danger)',
    })
  } else if (ready.value.counts && c.sites - c.sites_running > 0) {
    list.push({
      text: t('dashboardReseller.sitesStopped', { n: c.sites - c.sites_running }),
      path: '/site/index',
      icon: 'material-symbols:public-off',
      color: 'var(--el-color-warning)',
    })
  }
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
  if (ready.value.account && diskPct.value >= 75) {
    list.push({
      text: t('dashboardCpanel.diskUsedPct', { pct: diskPct.value }),
      path: '/files/index',
      icon: 'material-symbols:storage',
      color: usageColor(diskPct.value),
    })
  }
  if (ready.value.account && bwPct.value >= 75) {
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

/**
 * 空清单的落款。计数没取到时不能说「一切正常」——那等于把故障说成好消息。
 */
const alertFooter = computed(() => {
  if (!firstDone.value) return t('dashboardCpanel.loading')
  if (failed.value.counts || failed.value.account) return t('dashboardCpanel.attentionUnknown')
  return t('dashboardCpanel.attentionOk')
})

// ── 刷新编排 ───────────────────────────────────────────────
const refreshing = ref(false)

async function loadData() {
  const tasks: Array<[SourceKey, () => Promise<unknown>]> = [
    ['account', loadAccount],
    ['counts', loadCounts],
    ['customers', loadCustomers],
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
  firstDone.value = true
}

/** 服务器信息几个月才变一次，只在挂载时取一次，不进轮询 */
async function loadStatic() {
  try {
    await loadServer()
  } catch {
    /* 取不到就留空，不影响客户与配额 */
  }
}

onMounted(() => {
  void loadStatic()
})

// 客户数 / 配额是动态数据：60s 自动补一轮，切走标签页时由 composable 停表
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

.welcome-actions {
  display: flex;
  align-items: center;
  gap: 8px;
}

.updated-text {
  font-size: 12px;
}
/* 取数失败要说得出来，不能只留一个旧时间戳 */
.refresh-failed {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  color: var(--el-color-danger);
}

/* 欢迎横幅 */
.welcome-card {
  margin-bottom: 16px;
  border: none;
  background: linear-gradient(120deg, var(--el-color-warning-light-9), var(--el-bg-color));
}
.welcome {
  display: flex;
  align-items: center;
  gap: 16px;
}
.welcome-avatar {
  flex: none;
  background: var(--el-color-warning);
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
  flex-wrap: wrap;
}
.muted {
  color: var(--el-text-color-secondary);
}

.stat-row {
  margin-bottom: 16px;
}

.cap-hint {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: -6px 0 16px;
  padding: 8px 12px;
  font-size: 13px;
  color: var(--el-text-color-secondary);
  background: var(--el-color-warning-light-9);
  border: 1px solid var(--el-color-warning-light-5);
  border-radius: 8px;
}
.cap-hint .el-icon {
  font-size: 16px;
  color: var(--el-color-warning);
}
/* 接近上限转警告、已触顶转危险，光靠一句灰字看不出严重性 */
.cap-hint--warn {
  background: var(--el-color-warning-light-9);
  border-color: var(--el-color-warning-light-5);
}
.cap-hint--danger {
  color: var(--el-color-danger);
  background: var(--el-color-danger-light-9);
  border-color: var(--el-color-danger-light-5);
}
.cap-hint--danger .el-icon {
  color: var(--el-color-danger);
}
.cap-strong {
  font-weight: 600;
}

.stat-card {
  /* 尺度分两档：窄屏卡片窄用小档，宽屏一行四张后整档放大，与管理员首页同一套 */
  --stat-gap: 12px;
  --stat-icon-box: 40px;
  --stat-icon-size: 20px;
  --stat-icon-radius: 8px;
  --stat-value-size: 22px;
  --stat-title-size: 13px;
  --stat-sub-size: 12px;

  box-shadow: 0 1px 4px rgba(0, 0, 0, 0.06) !important;
}
.stat-card :deep(.el-card__body) {
  padding: 12px 16px;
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

/* 数字与标题同一行、baseline 对齐：卡片由三行压成两行，带不带副标题都同高 */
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
/* 一句结论：站点是否全在跑、客户还能不能再建 */
.stat-sub {
  margin-top: 2px;
  font-size: var(--stat-sub-size);
  line-height: 1.3;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.info-row {
  margin-bottom: 8px;
}

.info-card {
  margin-bottom: 16px;
}

.info-card :deep(.el-card__header) {
  padding: 12px 16px;
}

.card-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-weight: 600;
}

/* 使用情况：规格表网格（标签/数值/进度条/百分比 四列对齐） */
.usage-list {
  display: flex;
  flex-direction: column;
}
.usage-item {
  display: grid;
  grid-template-columns: 84px minmax(0, 1fr) 180px 40px;
  align-items: center;
  column-gap: 14px;
  padding: 11px 2px;
  border-bottom: 1px solid var(--el-border-color-lighter);
}
.usage-item:last-child {
  border-bottom: none;
}
.u-label {
  font-size: 13px;
  color: var(--el-text-color-secondary);
  white-space: nowrap;
}
.u-value {
  font-size: 13px;
  color: var(--el-text-color-primary);
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.u-bar {
  min-width: 0;
}
/* 进度条本体：细圆角轨道 + 圆角端点 + 轻微内阴影，更精致 */
.u-bar :deep(.el-progress-bar__outer) {
  background-color: var(--el-fill-color-light);
  border-radius: 999px;
  overflow: hidden;
}
.u-bar :deep(.el-progress-bar__inner) {
  border-radius: 999px;
  box-shadow: 0 0 4px rgba(0, 0, 0, 0.08) inset;
}
.u-pct {
  font-size: 12px;
  font-weight: 600;
  text-align: right;
  font-variant-numeric: tabular-nums;
}

/* 需要处理：风险条目可直接点进对应页面 */
.alert-card {
  margin-bottom: 16px;
}
.alert-card :deep(.el-card__header) {
  padding: 12px 16px;
}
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
.nav-entry-arrow {
  flex: none;
  font-size: 16px;
  color: var(--el-text-color-secondary);
  opacity: 0;
  transition: opacity 0.15s ease;
}
.alert-entry:hover .nav-entry-arrow {
  opacity: 1;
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

/* 客户概览 */
.customer-card {
  margin-bottom: 16px;
}
.cell-user {
  display: flex;
  flex-direction: column;
  line-height: 1.3;
}
.cell-name {
  font-weight: 500;
  color: var(--el-text-color-primary);
}
/* 名字本身是入口，悬停给下划线，别让人以为整格都能点 */
.cell-user :deep(.el-link:hover .cell-name) {
  text-decoration: underline;
}
</style>
