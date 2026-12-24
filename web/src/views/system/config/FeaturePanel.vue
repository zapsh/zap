<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <div class="feature-config">
    <el-card v-loading="!loaded">
      <template #header>
        <div class="card-header">
          <span>{{ t('featureCfg.title') }}</span>
          <span class="sub">{{ t('featureCfg.subtitle') }}</span>
        </div>
      </template>

      <!-- 读不到状态时不能给一个猜出来的档位：那样「显示为关」和「真的是关」长得一样 -->
      <el-alert v-if="readFailed" type="warning" :closable="false" show-icon class="tip">
        {{ t('featureCfg.loadFailed') }}
        <el-button link type="primary" @click="load">{{ t('featureCfg.retry') }}</el-button>
      </el-alert>

      <div class="feature-row">
        <div class="feature-main">
          <div class="feature-name">
            {{ t('featureCfg.cluster') }}
            <el-tag v-if="clusterAuto" size="small" type="info" effect="plain">
              {{ t('featureCfg.auto') }}
            </el-tag>
          </div>
          <div class="feature-desc">{{ t('featureCfg.clusterDesc') }}</div>
          <!-- 自动档位要讲清楚规则，否则「我明明没关，它怎么自己关了」无从解释 -->
          <div v-if="clusterAuto" class="feature-auto">{{ t('featureCfg.autoHint') }}</div>
          <!-- 关掉是有代价的：正在被纳管的机器会一起停止监控，这个数必须当场说清楚 -->
          <div v-if="cluster.count > 0" class="feature-count">
            {{ t('featureCfg.clusterNodes', { n: cluster.count }) }}
          </div>
        </div>
        <el-switch
          :model-value="cluster.enabled"
          :disabled="!loaded || cluster.saving || cluster.failed"
          :loading="cluster.saving"
          :aria-label="t('featureCfg.cluster')"
          @change="clusterSwitch.toggle"
        />
      </div>

      <div class="feature-row">
        <div class="feature-main">
          <div class="feature-name">
            {{ t('featureCfg.reseller') }}
            <el-tag v-if="resellerAuto" size="small" type="info" effect="plain">
              {{ t('featureCfg.auto') }}
            </el-tag>
          </div>
          <div class="feature-desc">{{ t('featureCfg.resellerDesc') }}</div>
          <div v-if="resellerAuto" class="feature-auto">
            {{ t('featureCfg.resellerAutoHint') }}
          </div>
          <!-- 这里的代价不是「停止监控」而是「入口消失」：账号还在，只是侧栏看不见了 -->
          <div v-if="reseller.count > 0" class="feature-count">
            {{ t('featureCfg.resellerTenants', { n: reseller.count }) }}
          </div>
        </div>
        <el-switch
          :model-value="reseller.enabled"
          :disabled="!loaded || reseller.saving || reseller.failed"
          :loading="reseller.saving"
          :aria-label="t('featureCfg.reseller')"
          @change="resellerSwitch.toggle"
        />
      </div>

      <el-collapse class="detail">
        <el-collapse-item :title="t('featureCfg.whatItCovers')" name="scope">
          <ul class="scope-list">
            <li>{{ t('featureCfg.scopeMenus') }}</li>
            <li>{{ t('featureCfg.scopeClusterExtra') }}</li>
            <li>{{ t('featureCfg.scopeResellerExtra') }}</li>
          </ul>
          <div class="scope-note">{{ t('featureCfg.scopeNote') }}</div>
        </el-collapse-item>
      </el-collapse>
    </el-card>
  </div>
</template>

<script setup lang="ts">
// SPDX-License-Identifier: AGPL-3.0-only
/**
 * 「系统设置 → Zap 设置 → 功能开关」：把用不上的整组功能从面板里摘掉。
 *
 * 目前有「集群」与「客户管理」。做成开关而不是让用户去「菜单管理」里逐条隐藏，是因为
 * 它们各是一组菜单（集群：目录 + 监控大屏 + 节点管理；客户管理：目录 + 用户与角色 +
 * 套餐 + 通知模板 + 群发通知 + 账号能力），逐条点既容易漏，也解释不清
 * 「为什么隐藏了菜单还能直接敲地址进去」——门禁挂在 feature 上时路由一起不注册。
 *
 * 开关即时保存（单项布尔值再配一个「保存」按钮，只会多出一次「改了忘保存」）；
 * 关闭时若还挂着节点或客户账号会先确认，因为那一瞬间这些机器 / 账号的入口就没了。
 *
 * 两行的状态、确认、回滚、保存后刷新菜单是同一套流程，差别只在读哪个接口、
 * 提示哪个存量数字，所以抽成 createSwitch 工厂而不是抄两遍。
 */
import { computed, onMounted, reactive, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage, ElMessageBox } from 'element-plus'
import { useFeatureStore } from '@/stores/feature'

const { t } = useI18n()
const featureStore = useFeatureStore()

const loaded = ref(false)

/**
 * 一行的状态。count 是它的存量规模——集群看节点数，客户管理看客户账号数，
 * 都只用于「关掉会波及多少」的提示，生效判定全在后端。
 */
interface Row {
  enabled: boolean
  manual: boolean
  count: number
  /** 本轮没读到真值：禁用这一行的开关，别让人在一个猜出来的档位上做决定 */
  failed: boolean
  saving: boolean
}

const newRow = (): Row => ({
  enabled: false,
  manual: false,
  count: 0,
  failed: false,
  saving: false,
})

const cluster = reactive(newRow())
const reseller = reactive(newRow())

/** 任一行读失败就顶一条警告（带重试，两行一起重读）；禁用只禁到读失败的那一行 */
const readFailed = computed(() => cluster.failed || reseller.failed)

/** 是否显示「自动」标签与自动判定说明：读失败时 manual 还停在默认的 false，不挡掉就是一边报错一边断言档位 */
const clusterAuto = computed(() => !cluster.failed && !cluster.manual)
const resellerAuto = computed(() => !reseller.failed && !reseller.manual)

function createSwitch(cfg: {
  state: Row
  /** 从 store 把这一行的真值搬进本地状态；store 里是 null 就说明没读到 */
  pull: () => void
  save: (enabled: boolean) => Promise<{ code?: number; message?: string }>
  /** 关闭时的确认文案（count > 0 才会问） */
  confirmText: (n: number) => string
  /** 保存成功的提示 */
  savedText: (on: boolean) => string
}) {
  const { state } = cfg

  async function toggle(value: string | number | boolean) {
    const next = value === true
    if (next === state.enabled || state.saving) return
    if (!next && state.count > 0) {
      try {
        await ElMessageBox.confirm(cfg.confirmText(state.count), {
          type: 'warning',
          confirmButtonText: t('featureCfg.turnOffStill'),
          cancelButtonText: t('common.cancel'),
        })
      } catch {
        return // 取消：开关绑的是 :model-value，没提交就不会真的改档位
      }
    }

    state.saving = true
    const prev = { ...state }
    state.enabled = next
    try {
      const resp = await cfg.save(next)
      if (resp?.code !== 0) throw new Error(resp?.message || '')
      // store 已用后端返回值刷新自己，这里以它为准回写，避免本地推算与库不一致
      cfg.pull()
      ElMessage.success(cfg.savedText(state.enabled))
      // 侧栏立刻重算：点了开关却看着菜单纹丝不动，只会让人怀疑没保存成功。
      // 动态引入与 stores/user.ts 一致：router 已被 main.ts 静态引入，此处不为分包，
      // 而是调用时才取模块，规避 store → router → store 的循环依赖。
      const { refreshMenusNow } = await import('@/router')
      await refreshMenusNow()
    } catch (e: any) {
      Object.assign(state, prev)
      ElMessage.error(e?.message || t('featureCfg.saveFailed'))
    } finally {
      state.saving = false
    }
  }

  return { toggle }
}

function pullCluster() {
  cluster.failed = featureStore.clusterEnabled === null
  if (cluster.failed) return
  cluster.enabled = featureStore.clusterEnabled === true
  cluster.manual = featureStore.clusterManual
  cluster.count = featureStore.clusterNodeCount
}

function pullReseller() {
  reseller.failed = featureStore.resellerEnabled === null
  if (reseller.failed) return
  reseller.enabled = featureStore.resellerEnabled === true
  reseller.manual = featureStore.resellerManual
  reseller.count = featureStore.resellerTenantCount
}

const clusterSwitch = createSwitch({
  state: cluster,
  pull: pullCluster,
  save: (on) => featureStore.saveCluster(on),
  // 还有节点时关掉，采集与告警巡检会立刻停：先确认
  confirmText: (n) => t('featureCfg.clusterTurnOffConfirm', { n }),
  savedText: (on) => t(on ? 'featureCfg.clusterOn' : 'featureCfg.clusterOff'),
})

const resellerSwitch = createSwitch({
  state: reseller,
  pull: pullReseller,
  save: (on) => featureStore.saveReseller(on),
  // 还有客户账号时关掉，它们的管理入口会一起消失（账号与套餐数据都留着）
  confirmText: (n) => t('featureCfg.resellerTurnOffConfirm', { n }),
  savedText: (on) => t(on ? 'featureCfg.resellerOn' : 'featureCfg.resellerOff'),
})

async function load() {
  // 两个接口各读各的：一个失败不该把另一个也拖成「不知道」
  await Promise.all([featureStore.reload(), featureStore.reloadReseller()])
  pullCluster()
  pullReseller()
  loaded.value = true
}

onMounted(load)
</script>

<style scoped lang="scss">
.feature-config {
  padding: 4px;
}

.card-header {
  display: flex;
  align-items: baseline;
  gap: 12px;

  .sub {
    font-size: 12px;
    color: var(--el-text-color-secondary);
  }
}

.tip {
  margin-bottom: 16px;
}

.feature-row {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 24px;
  padding: 12px 0;
  border-bottom: 1px solid var(--el-border-color-lighter);
}

.feature-main {
  min-width: 0;
}

.feature-name {
  display: flex;
  align-items: center;
  gap: 8px;
  font-weight: 600;
}

.feature-desc {
  margin-top: 4px;
  font-size: 13px;
  line-height: 1.6;
  color: var(--el-text-color-secondary);
}

.feature-auto {
  margin-top: 4px;
  font-size: 12px;
  color: var(--el-text-color-secondary);
}

.feature-count {
  margin-top: 4px;
  font-size: 13px;
  color: var(--el-color-warning);
}

.detail {
  margin-top: 12px;
  border-top: none;
}

.scope-list {
  margin: 0;
  padding-left: 18px;
  font-size: 13px;
  line-height: 1.9;
  color: var(--el-text-color-secondary);
}

.scope-note {
  margin-top: 8px;
  font-size: 13px;
  color: var(--el-text-color-secondary);
}
</style>
