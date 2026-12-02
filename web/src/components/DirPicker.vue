<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <el-dialog
    v-model="visible"
    :title="dialogTitle"
    width="600px"
    append-to-body
    :close-on-click-modal="false"
  >
    <div class="dp-head">
      <el-tag size="small" type="info" effect="plain">HOME</el-tag>
      <code class="dp-home">{{ home || '—' }}</code>
      <!-- 替客户挑目录时说清楚这是谁的家目录，别让人以为在自己机器上转 -->
      <el-tag v-if="ownerScoped" size="small" type="warning" effect="plain">
        {{ t('dirPicker.ownerScoped') }}
      </el-tag>
    </div>

    <div class="dp-toolbar">
      <el-button size="small" :disabled="!home || path === home" @click="fetch(home)">
        {{ t('dirPicker.home') }}
      </el-button>
      <el-button size="small" :disabled="!canGoUp" @click="fetch(parentPath)">
        {{ t('dirPicker.up') }}
      </el-button>
      <el-button size="small" :icon="Refresh" :disabled="!path" @click="fetch(path)">
        {{ t('dirPicker.refresh') }}
      </el-button>
      <el-button
        size="small"
        type="primary"
        plain
        :icon="FolderAdd"
        :loading="busy"
        :disabled="!path || loading"
        @click="openCreate(path)"
      >
        {{ t('dirPicker.create') }}
      </el-button>
    </div>

    <!-- 面包屑：跨层跳转不必一层层点「返回上级」 -->
    <div v-if="crumbs.length > 1" class="dp-crumbs">
      <template v-for="(c, i) in crumbs" :key="c.path">
        <span v-if="i && crumbs[i - 1].path !== '/'" class="dp-crumb-sep">/</span>
        <button
          class="dp-crumb"
          :class="{ 'is-current': i === crumbs.length - 1 }"
          :disabled="loading || i === crumbs.length - 1"
          :title="c.path"
          @click="fetch(c.path)"
        >
          {{ c.label }}
        </button>
      </template>
    </div>

    <el-input
      v-model="pathInput"
      size="small"
      class="dp-path"
      :placeholder="t('dirPicker.pathPlaceholder')"
      @keydown.enter.prevent="jump"
    >
      <template #prefix>
        <el-icon><FolderOpened /></el-icon>
      </template>
    </el-input>

    <el-alert
      v-if="error"
      :title="error"
      type="error"
      :closable="false"
      show-icon
      class="dp-alert"
    />
    <!-- 地址栏里的目录不存在，是这里唯一能在原地补救的失败：部署时经常是先想好目录名再建 -->
    <div v-if="error && missingTarget" class="dp-alert-act">
      <el-button
        size="small"
        :icon="FolderAdd"
        :loading="busy"
        @click="openCreate(parentOf(missingTarget), leafOf(missingTarget))"
      >
        {{ t('dirPicker.createMissing', { path: missingTarget }) }}
      </el-button>
    </div>

    <!-- Git 克隆要求目录为空：站点根目录通常已经有 index.html，提前一句胜过部署失败后再猜 -->
    <el-alert
      v-if="requireEmpty && occupied"
      :title="t('dirPicker.notEmptyWarn')"
      type="warning"
      :closable="false"
      show-icon
      class="dp-alert"
    />

    <div v-loading="loading" class="dp-body">
      <template v-if="dirs.length">
        <div v-for="d in dirs" :key="d.path" class="dp-item" @click="fetch(d.path)">
          <el-icon><FolderOpened /></el-icon>
          <span class="dp-item-name" :title="d.path">{{ d.name }}</span>
          <el-icon
            v-if="d.is_symlink"
            class="dp-link"
            :class="{ 'is-broken': d.broken }"
            :title="d.broken ? t('dirPicker.linkBroken') : t('dirPicker.linkTitle')"
          ><Link /></el-icon>
          <el-button
            class="dp-item-act"
            link
            :icon="Edit"
            :title="t('dirPicker.rename')"
            @click.stop="openRename(d)"
          />
        </div>
      </template>
      <el-empty v-else-if="!loading" :description="t('dirPicker.empty')" :image-size="60">
        <el-button
          size="small"
          :icon="FolderAdd"
          :loading="busy"
          :disabled="!path"
          @click="openCreate(path)"
        >
          {{ t('dirPicker.create') }}
        </el-button>
      </el-empty>
    </div>

    <!-- 调用方可以补一行额外输入（例如打包时的压缩包名称） -->
    <slot name="extra" :path="path" />

    <template #footer>
      <el-button @click="visible = false">{{ t('dirPicker.cancel') }}</el-button>
      <el-button type="primary" :disabled="!path" :loading="confirmLoading" @click="confirm">
        {{ resolvedConfirmText }}
      </el-button>
    </template>
  </el-dialog>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage, ElMessageBox } from 'element-plus'
import { Edit, FolderAdd, FolderOpened, Refresh, Link } from '@/icons'
import { listFiles, mkdir, renameFile, type FileEntry } from '@/api/file'
import { useUserStore } from '@/stores/user'

/**
 * 目录选择窗口（新建站点「选择已有目录」那套交互）：
 * 家目录速览 + 回到首页 / 返回上级 / 刷新 + 可编辑路径 + 子目录列表，
 * 并且能就地新建 / 重命名目录——挑项目目录时常常要先把它建出来。
 *
 * 只用于选目录，不列文件；起始目录由 `startPath` 指定，留空即当前用户家目录。
 * 写操作复用文件管理那套接口（`/system/files/mkdir`、`/system/files/rename`），
 * 家目录沙箱与审计都由后端把关，这里不额外放宽权限。
 *
 * 传 `ownerId` 即「替站点归属用户挑目录」：浏览与写都落在他的家目录里，
 * 新建的目录属主也是他本人（管理员代建会让客户进程写不进去）。
 */
const props = withDefaults(
  defineProps<{
    modelValue: boolean
    title?: string
    /** 打开时的起始目录，留空则落到当前用户家目录 */
    startPath?: string
    confirmText?: string
    /** 确认按钮的 loading，由调用方的实际操作接管 */
    confirmLoading?: boolean
    /**
     * 站点归属用户 id：管理员 / 经销商替客户挑目录时传，浏览与新建 / 重命名都落在
     * 他的家目录里（后端 `scoped_owner` 把关）；留空即当前登录账号自己的目录。
     */
    /**
     * 选中的目录必须是空目录（Git 克隆的要求）：非空时给出提示。
     * 目录里已有 `.git` 视为已克隆过，部署走 fetch + reset，不算非空。
     */
    requireEmpty?: boolean
    ownerId?: number | null
  }>(),
  {
    title: '',
    startPath: '',
    confirmText: '',
    confirmLoading: false,
    requireEmpty: false,
    ownerId: null,
  },
)

/** 标题与确认按钮文案：调用方未指定时回落到内置文案（跟随语言切换） */
const dialogTitle = computed(() => props.title || t('dirPicker.title'))
const resolvedConfirmText = computed(() => props.confirmText || t('dirPicker.confirm'))

const emit = defineEmits<{
  (e: 'update:modelValue', value: boolean): void
  (e: 'confirm', path: string): void
}>()

const { t } = useI18n()

const visible = computed({
  get: () => props.modelValue,
  set: (v) => emit('update:modelValue', v),
})

const userStore = useUserStore()
/** 普通用户出不了家目录（后端白名单兜底），管理员可以一路向上 */
const isAdmin = computed(() => userStore.roles.includes('admin'))
/**
 * 归属用户不是自己时才走「替他浏览 / 写」的通道。
 * 后端也会自己判等，这里判一次是为了让提示语和请求参数都指得准。
 */
const ownerScoped = computed(() => !!props.ownerId && props.ownerId !== userStore.userId)
const scopedUserId = computed(() => (ownerScoped.value ? props.ownerId : null))

const home = ref('')
const path = ref('')
const parentPath = ref('')
const pathInput = ref('')
const dirs = ref<FileEntry[]>([])
const loading = ref(false)
const error = ref('')
/** 新建 / 重命名进行中：两个动作共用一个开关，避免连点出并发写 */
const busy = ref(false)
/** 读取失败且原因是「目录不存在」时记下这个路径，用于就地创建 */
const missingTarget = ref('')
/** 当前目录里已经有别的东西（Git 克隆会失败），由 `fetch` 按实际条目算出来 */
const occupied = ref(false)

const canGoUp = computed(() => {
  const up = parentPath.value
  if (!path.value || !up || up === path.value) return false
  if (isAdmin.value) return true
  return !!home.value && (up === home.value || up.startsWith(`${home.value}/`))
})

/**
 * 面包屑层级：以家目录（自己的或归属用户的）为根，只列根以下的层级；
 * 管理员一路走到家目录以上时，改以 `/` 为根。
 */
const crumbs = computed(() => {
  const cur = path.value
  if (!cur) return []
  const h = home.value
  const inHome = !!h && (cur === h || cur.startsWith(`${h}/`))
  const root = inHome ? h : '/'
  const rest = root === '/' ? cur : cur.slice(root.length)
  const out: { label: string; path: string }[] = [{ label: root, path: root }]
  let acc = root === '/' ? '' : root
  for (const seg of rest.split('/').filter(Boolean)) {
    acc = `${acc}/${seg}`
    out.push({ label: seg, path: acc })
  }
  return out
})

async function fetch(target: string) {
  loading.value = true
  error.value = ''
  missingTarget.value = ''
  try {
    const res = await listFiles(target, scopedUserId.value)
    const data = res.data
    if (data?.home) home.value = data.home
    path.value = data?.current_path || target
    pathInput.value = path.value
    parentPath.value = data?.parent_path || ''
    const all = data?.entries || []
    dirs.value = all.filter((e) => e.is_dir)
    // 已有 `.git` 说明这里克隆过，部署走 fetch + reset，不要求空目录；
    // 其余任何条目（含隐藏文件）都会让 `git clone` 直接失败
    occupied.value = all.length > 0 && !all.some((e) => e.name === '.git')
  } catch (e: any) {
    const msg = e?.message || t('dirPicker.loadFailed')
    error.value = msg
    // 后端把「路径不存在」原样透传（zapexec: 路径不存在: ...）；越权 / 不是目录不给创建入口
    if (/不存在|no such file|does not exist/i.test(msg)) missingTarget.value = target
    dirs.value = []
    occupied.value = false
  } finally {
    loading.value = false
  }
}

/** 地址栏回车：路径没变就只是回填，避免白跑一次请求 */
function jump() {
  const target = pathInput.value.trim()
  if (!target || target === path.value) {
    pathInput.value = path.value
    return
  }
  fetch(target)
}

// ── 目录写操作（新建 / 重命名）──────────────────────────────

function joinPath(base: string, name: string) {
  return `${base.replace(/\/+$/, '')}/${name}`
}

function parentOf(p: string) {
  const t2 = p.replace(/\/+$/, '')
  const i = t2.lastIndexOf('/')
  return i <= 0 ? '/' : t2.slice(0, i)
}

function leafOf(p: string) {
  const t2 = p.replace(/\/+$/, '')
  return t2.slice(t2.lastIndexOf('/') + 1)
}

/**
 * 目录名校验。允许 `a/b` 这种带层级的写法（后端 mkdir 会连中间层一起建），
 * 但 `..` 必须拦：否则「在家目录下新建」会变成「往家目录外面写」。
 * 返回空串表示通过。
 */
function nameError(raw: string): string {
  const name = raw.trim()
  if (!name) return t('dirPicker.nameEmpty')
  if (name.startsWith('/')) return t('dirPicker.nameAbsolute')
  const segs = name.split('/')
  if (segs.some((s) => !s || s === '.' || s === '..')) return t('dirPicker.nameInvalid')
  if (segs.some((s) => s.length > 200)) return t('dirPicker.nameTooLong')
  return ''
}

/** 在 `base` 下新建目录；成功后直接进入新目录——选目录的下一步基本就是「选它」 */
async function openCreate(base: string, preset = '') {
  if (!base) return
  let name = ''
  try {
    const r = await ElMessageBox.prompt(
      t('dirPicker.createIn', { path: base }),
      t('dirPicker.createTitle'),
      {
        inputValue: preset,
        inputPlaceholder: t('dirPicker.createPlaceholder'),
        inputValidator: (v: string) => nameError(String(v ?? '')) || true,
        confirmButtonText: t('dirPicker.createConfirm'),
        cancelButtonText: t('dirPicker.cancel'),
      },
    )
    name = String(r.value ?? '').trim()
  } catch {
    return // 取消
  }
  const target = joinPath(base, name)
  busy.value = true
  try {
    await mkdir(target, scopedUserId.value)
    ElMessage.success(t('dirPicker.created'))
    await fetch(target)
  } catch (e: any) {
    ElMessage.error(e?.message || t('dirPicker.createFailed'))
  } finally {
    busy.value = false
  }
}

/** 重命名列表里的子目录。改名后站点 / 应用配置里仍是旧路径，提示语里说清楚 */
async function openRename(d: FileEntry) {
  let name = ''
  try {
    const r = await ElMessageBox.prompt(
      t('dirPicker.renameHint', { path: d.path }),
      t('dirPicker.renameTitle'),
      {
        inputValue: d.name,
        inputValidator: (v: string) => nameError(String(v ?? '')) || true,
        confirmButtonText: t('dirPicker.renameConfirm'),
        cancelButtonText: t('dirPicker.cancel'),
      },
    )
    name = String(r.value ?? '').trim()
  } catch {
    return // 取消
  }
  if (!name || name === d.name) return
  busy.value = true
  try {
    await renameFile(d.path, joinPath(parentOf(d.path), name), scopedUserId.value)
    ElMessage.success(t('dirPicker.renamed'))
    await fetch(path.value)
  } catch (e: any) {
    ElMessage.error(e?.message || t('dirPicker.renameFailed'))
  } finally {
    busy.value = false
  }
}

function confirm() {
  if (!path.value) return
  emit('confirm', path.value)
}

// 归属用户可能在两次打开之间换人（管理员切了站点），上一轮的 home / path 一律清空重来，
// 否则面包屑的根和「新建目录」的落点会指向上一个个人的家目录
watch(
  () => [props.modelValue, props.ownerId] as const,
  ([open]) => {
    if (!open) return
    home.value = ''
    path.value = ''
    parentPath.value = ''
    dirs.value = []
    error.value = ''
    missingTarget.value = ''
    occupied.value = false
    fetch(props.startPath.trim())
  },
)
</script>

<style scoped lang="scss">
.dp-head {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 10px;
}

.dp-home {
  font-size: 13px;
  color: var(--el-text-color-regular);
  word-break: break-all;
}

.dp-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 8px;
}

.dp-crumbs {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 2px;
  margin-bottom: 6px;
  font-size: 13px;
  line-height: 1.4;
}

.dp-crumb {
  max-width: 45%;
  padding: 2px 5px;
  border: none;
  border-radius: 4px;
  background: none;
  font: inherit;
  font-family: var(--el-font-family);
  color: var(--el-color-primary);
  cursor: pointer;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;

  &:hover:not(:disabled) {
    background: var(--el-fill-color-light);
  }

  &:disabled {
    cursor: default;
  }

  &.is-current {
    color: var(--el-text-color-primary);
    font-weight: 600;
  }
}

.dp-crumb-sep {
  color: var(--el-text-color-placeholder);
}

.dp-path {
  margin-bottom: 8px;
}

.dp-alert {
  margin-bottom: 10px;
}

.dp-alert-act {
  margin: -4px 0 10px;
}

.dp-body {
  min-height: 120px;
  max-height: 46vh;
  overflow-y: auto;
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 6px;
  padding: 6px;
}

.dp-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 10px;
  border-radius: 6px;
  cursor: pointer;
  font-size: 14px;
  color: var(--el-text-color-regular);

  &:hover {
    background: var(--el-fill-color-light);
    color: var(--el-color-primary);
  }

  .el-icon {
    color: var(--el-color-warning);
  }

  /* 重命名是低频操作，平时收着，悬停 / 键盘聚焦时才出现；触屏没有 hover，直接常显 */
  .dp-item-act {
    flex: none;
    margin-left: auto;
    opacity: 0;
    transition: opacity 0.15s;
  }

  &:hover .dp-item-act,
  &:focus-within .dp-item-act {
    opacity: 1;
  }
}

@media (hover: none) {
  .dp-item .dp-item-act {
    opacity: 0.6;
  }
}

.dp-item-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dp-link {
  flex: none;
  color: var(--el-color-primary);

  &.is-broken {
    color: var(--el-color-danger);
  }
}
</style>
