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

      <el-alert type="info" :closable="false" show-icon class="tip">
        {{ t('featureCfg.intro') }}
      </el-alert>

      <!-- 读不到状态时不能给一个猜出来的档位：那样「显示为关」和「真的是关」长得一样 -->
      <el-alert v-if="readFailed" type="warning" :closable="false" show-icon class="tip">
        {{ t('featureCfg.loadFailed') }}
        <el-button link type="primary" @click="load">{{ t('featureCfg.retry') }}</el-button>
      </el-alert>

      <div class="feature-row">
        <div class="feature-main">
          <div class="feature-name">
            {{ t('featureCfg.cluster') }}
            <el-tag v-if="!form.manual" size="small" type="info" effect="plain">
              {{ t('featureCfg.auto') }}
            </el-tag>
          </div>
          <div class="feature-desc">{{ t('featureCfg.clusterDesc') }}</div>
          <!-- 自动档位要讲清楚规则，否则「我明明没关，它怎么自己关了」无从解释 -->
          <div v-if="!form.manual" class="feature-auto">{{ t('featureCfg.autoHint') }}</div>
          <!-- 关掉是有代价的：正在被纳管的机器会一起停止监控，这个数必须当场说清楚 -->
          <div v-if="form.nodeCount > 0" class="feature-nodes">
            {{ t('featureCfg.clusterNodes', { n: form.nodeCount }) }}
          </div>
        </div>
        <el-switch
          :model-value="form.enabled"
          :disabled="!loaded || saving || readFailed"
          :loading="saving"
          :aria-label="t('featureCfg.cluster')"
          @change="onToggle"
        />
      </div>

      <el-collapse class="detail">
        <el-collapse-item :title="t('featureCfg.whatItCovers')" name="scope">
          <ul class="scope-list">
            <li>{{ t('featureCfg.scopeMenus') }}</li>
            <li>{{ t('featureCfg.scopeHome') }}</li>
            <li>{{ t('featureCfg.scopeJobs') }}</li>
            <li>{{ t('featureCfg.scopeApi') }}</li>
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
 * 目前只有「集群」。做成开关而不是让用户去「菜单管理」里逐条隐藏，是因为
 * 集群有三个菜单项（目录 + 监控大屏 + 节点管理），逐条点既容易漏，也解释不清
 * 「为什么隐藏了菜单还能直接敲地址进去」——门禁挂在 feature 上时路由一起不注册。
 *
 * 开关即时保存（单项布尔值再配一个「保存」按钮，只会多出一次「改了忘保存」）；
 * 关闭时若还挂着节点会先确认，因为那一瞬间这些机器的监控就停了。
 */
import { onMounted, reactive, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage, ElMessageBox } from 'element-plus'
import { useFeatureStore } from '@/stores/feature'

const { t } = useI18n()
const featureStore = useFeatureStore()

const loaded = ref(false)
const saving = ref(false)
const form = reactive({ enabled: false, manual: false, nodeCount: 0 })

/** 读取失败标记：拿不到状态时开关必须禁用，而不是显示一个猜出来的档位 */
const readFailed = ref(false)

async function load() {
  const ok = await featureStore.reload()
  readFailed.value = !ok
  if (ok) {
    form.enabled = featureStore.clusterEnabled === true
    form.manual = featureStore.clusterManual
    form.nodeCount = featureStore.clusterNodeCount
  }
  loaded.value = true
}

/** 关闭前确认：还有 N 台节点在跑，关掉等于立刻停止对它们的采集与告警 */
async function confirmTurnOff(): Promise<boolean> {
  if (form.nodeCount <= 0) return true
  try {
    await ElMessageBox.confirm(t('featureCfg.clusterTurnOffConfirm', { n: form.nodeCount }), {
      type: 'warning',
      confirmButtonText: t('featureCfg.clusterTurnOff'),
      cancelButtonText: t('common.cancel'),
    })
    return true
  } catch {
    return false
  }
}

async function onToggle(value: string | number | boolean) {
  const next = value === true
  if (next === form.enabled) return
  if (!next && !(await confirmTurnOff())) return

  saving.value = true
  const prev = { ...form }
  form.enabled = next
  try {
    const resp = await featureStore.saveCluster(next)
    if (resp?.code !== 0) throw new Error(resp?.message || '')
    // 后端回了最新状态（含 node_count），以它为准，避免本地推算与库不一致
    if (resp.data) {
      form.enabled = !!resp.data.enabled
      form.manual = !!resp.data.manual
      form.nodeCount = Number(resp.data.node_count) || 0
    }
    ElMessage.success(next ? t('featureCfg.clusterOn') : t('featureCfg.clusterOff'))
    // 侧栏立刻重算：点了开关却看着菜单纹丝不动，只会让人怀疑没保存成功。
    // 动态引入 router 与 stores/user.ts 一致，省得把这个大模块拖进设置页的 chunk。
    const { refreshMenusNow } = await import('@/router')
    await refreshMenusNow()
  } catch (e: any) {
    Object.assign(form, prev)
    ElMessage.error(e?.message || t('featureCfg.saveFailed'))
  } finally {
    saving.value = false
  }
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

.feature-nodes {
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
