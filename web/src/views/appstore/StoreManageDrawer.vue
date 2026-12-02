<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <el-drawer v-model="visible" :title="t('appstore.storeTitle')" size="520px" destroy-on-close>
    <div class="store-intro">{{ t('appstore.storeSub') }}</div>

    <!-- 当前商店源状态 -->
    <div v-loading="loading">
      <el-descriptions :column="1" border size="small" class="store-desc">
        <el-descriptions-item :label="t('appstore.storeRef')">
          {{ status.ref || '-' }}
        </el-descriptions-item>
        <el-descriptions-item :label="t('appstore.storeDigest')">
          <span class="digest" :title="status.content_digest">{{
            status.content_digest ? status.content_digest.slice(0, 16) + '…' : '-'
          }}</span>
        </el-descriptions-item>
        <el-descriptions-item :label="t('appstore.storePackages')">
          {{ status.packages }}
          <el-tag v-if="!status.exists" size="small" type="danger" effect="plain">{{
            t('appstore.tagDirMissing')
          }}</el-tag>
        </el-descriptions-item>
        <el-descriptions-item :label="t('appstore.storeChannel')">
          {{ status.source || '-' }}
        </el-descriptions-item>
        <el-descriptions-item :label="t('appstore.storeUpdatedAt')">
          {{ fmtTime(status.updated_at) }}
        </el-descriptions-item>
        <el-descriptions-item v-if="status.last_error" :label="t('appstore.storeLastError')">
          <span class="store-error">{{ status.last_error }}</span>
        </el-descriptions-item>
      </el-descriptions>

      <!-- 检查更新 / 同步 -->
      <div class="store-actions">
        <el-button
          type="primary"
          plain
          :icon="Refresh"
          :disabled="!isAdmin"
          @click="handleCheck"
          >{{ t('appstore.storeCheck') }}</el-button
        >
        <el-button type="primary" :icon="Download" :disabled="!isAdmin" @click="handleSync">{{
          t('appstore.storeSync')
        }}</el-button>
        <el-button :icon="Upload" :disabled="!isAdmin" @click="uploadVisible = true">{{
          t('appstore.storeUploadTitle')
        }}</el-button>
      </div>
      <el-input
        v-model="syncRef"
        class="store-ref-input"
        size="small"
        :placeholder="t('appstore.storeRefPlaceholder')"
        :disabled="!isAdmin"
        maxlength="64"
        clearable
      />
    </div>

    <!-- 上传源码包（离线 / 私有分发） -->
    <el-dialog
      v-model="uploadVisible"
      :title="t('appstore.storeUploadTitle')"
      width="440px"
      append-to-body
      destroy-on-close
    >
      <div class="store-intro">{{ t('appstore.storeUploadTip') }}</div>
      <el-form label-width="90px" @submit.prevent>
        <el-form-item :label="t('appstore.storeUploadFile')" required>
          <el-upload
            :auto-upload="false"
            :limit="1"
            accept=".tar.gz,.tgz,.zip"
            :on-change="onFileChange"
            :on-remove="() => (uploadFile = null)"
          >
            <el-button size="small">{{ t('appstore.storeUploadPick') }}</el-button>
          </el-upload>
        </el-form-item>
        <el-form-item :label="t('appstore.storeUploadRef')">
          <el-input v-model="uploadForm.ref" placeholder="v1.2.3（可留空）" maxlength="64" />
        </el-form-item>
        <el-form-item :label="t('appstore.storeUploadDigest')">
          <el-input v-model="uploadForm.digest" placeholder="sha256（可留空）" maxlength="64" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="uploadVisible = false">{{ t('common.cancel') }}</el-button>
        <el-button type="primary" :loading="uploading" @click="handleUpload">{{
          t('appstore.storeUploadBtn')
        }}</el-button>
      </template>
    </el-dialog>

    <template #footer>
      <div class="drawer-footer">
        <el-button @click="visible = false">{{ t('common.close') }}</el-button>
      </div>
    </template>
  </el-drawer>
</template>

<script setup lang="ts">
/**
 * 商店源管理抽屉：官方包单一源（GitHub 源码包 + mirrors.zap.cn / mirrors.zap.sh 通道）。
 *
 * 展示 store.yaml 状态（ref / 内容摘要 / 包数 / 来源通道 / 上次失败原因），
 * 提供 检查更新、立即同步（可指定 ref）、上传源码包 三个入口；
 * 异步任务日志交给父级日志抽屉，操作后 emit changed 让商店页重载包列表。
 */
import { computed, ref } from 'vue'
import { ElMessage, ElMessageBox, type UploadFile } from 'element-plus'
import { useI18n } from 'vue-i18n'
import { Download, Refresh, Upload } from '@/icons'
import { useUserStore } from '@/stores/user'
import {
  checkStore,
  getStoreStatus,
  syncStore,
  uploadStore,
  type StoreStatus,
} from '@/api/appstore'

const emit = defineEmits<{
  /** 同步 / 上传会改变包列表，父级据此重载 */
  (e: 'changed'): void
  /** 检查 / 同步是异步任务，把日志交给父级的日志抽屉 */
  (e: 'log', runId: string, title: string): void
}>()

const { t } = useI18n()
const userStore = useUserStore()
const isAdmin = computed(() => userStore.roles.includes('admin'))

defineOptions({ name: 'StoreManageDrawer' })

const visible = ref(false)
const loading = ref(false)
const status = ref<StoreStatus>({
  ref: '',
  content_digest: '',
  packages: 0,
  source: '',
  updated_at: 0,
  last_error: '',
  exists: false,
})
const syncRef = ref('')

const uploadVisible = ref(false)
const uploading = ref(false)
const uploadFile = ref<File | null>(null)
const uploadForm = ref({ ref: '', digest: '' })

async function loadStatus() {
  loading.value = true
  try {
    const resp = await getStoreStatus()
    status.value = { ...status.value, ...(resp.data || {}) }
  } catch (e: any) {
    ElMessage.error(e.message || t('appstore.storeLoadFailed'))
  } finally {
    loading.value = false
  }
}

function open() {
  visible.value = true
  loadStatus()
}

async function handleCheck() {
  try {
    const resp = await checkStore()
    ElMessage.success(t('appstore.storeCheckStarted'))
    emit('log', resp.data.task_id, t('appstore.storeCheckLogTitle'))
    setTimeout(loadStatus, 3000)
  } catch (e: any) {
    ElMessage.error(e.message || t('appstore.storeOpFailed'))
  }
}

async function handleSync() {
  try {
    await ElMessageBox.confirm(t('appstore.storeSyncConfirm'), t('appstore.storeSync'), {
      type: 'warning',
    })
  } catch {
    return
  }
  try {
    const resp = await syncStore({ ref_name: syncRef.value.trim() || undefined })
    ElMessage.success(t('appstore.storeSyncStarted'))
    emit('log', resp.data.task_id, t('appstore.storeSyncLogTitle'))
    setTimeout(() => {
      loadStatus()
      emit('changed')
    }, 3000)
  } catch (e: any) {
    ElMessage.error(e.message || t('appstore.storeOpFailed'))
  }
}

function onFileChange(file: UploadFile) {
  uploadFile.value = (file.raw as File) || null
}

async function handleUpload() {
  if (!uploadFile.value) {
    ElMessage.warning(t('appstore.storeUploadNeedFile'))
    return
  }
  uploading.value = true
  try {
    const form = new FormData()
    form.append('file', uploadFile.value)
    if (uploadForm.value.ref.trim()) form.append('ref', uploadForm.value.ref.trim())
    if (uploadForm.value.digest.trim()) form.append('digest', uploadForm.value.digest.trim())
    const resp = await uploadStore(form)
    ElMessage.success(resp.message || t('appstore.storeUploadOk'))
    uploadVisible.value = false
    uploadFile.value = null
    uploadForm.value = { ref: '', digest: '' }
    loadStatus()
    emit('changed')
  } catch (e: any) {
    ElMessage.error(e.message || t('appstore.storeUploadFailed'))
  } finally {
    uploading.value = false
  }
}

function fmtTime(ts: number | null | undefined): string {
  if (!ts) return '-'
  const d = new Date(ts * 1000)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`
}

defineExpose({ open })
</script>

<style scoped>
.store-intro {
  font-size: 12px;
  color: var(--el-text-color-secondary);
  line-height: 1.6;
  margin-bottom: 12px;
}

.store-desc {
  margin-bottom: 14px;
}

.digest {
  font-family: var(--el-font-family-mono, monospace);
  font-size: 12px;
}

.store-error {
  color: var(--el-color-danger);
  word-break: break-all;
}

.store-actions {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}

.store-ref-input {
  margin-top: 10px;
}

.drawer-footer {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
</style>
