<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <div class="custom-page">
    <!-- 左侧包目录树 -->
    <div class="custom-sidebar">
      <div class="sidebar-header">
        <span class="sidebar-title">{{ t('appstore.customTitle') }}</span>
        <div class="header-actions">
          <el-button type="primary" size="small" :icon="Plus" @click="openNewPkg">
            {{ t('appstore.customNewPkg') }}
          </el-button>
          <el-button size="small" :icon="Upload" @click="uploadVisible = true">
            {{ t('appstore.customUpload') }}
          </el-button>
        </div>
      </div>
      <el-scrollbar class="sidebar-tree">
        <el-tree
          :data="treeData"
          node-key="path"
          :props="treeProps"
          :expand-on-click-node="false"
          default-expand-all
          highlight-current
          @node-click="handleNodeClick"
          @node-contextmenu="handleContextMenu"
        >
          <template #default="{ data }">
            <span class="tree-node">
              <el-icon v-if="data.type === 'dir'" color="#e6a23c"><Folder /></el-icon>
              <el-icon v-else color="#409eff"><Document /></el-icon>
              <span class="tree-label">{{ data.name }}</span>
            </span>
          </template>
        </el-tree>
      </el-scrollbar>
      <div class="sidebar-tip">
        <el-icon><InfoFilled /></el-icon>
        <span>{{ t('appstore.customTip') }}</span>
      </div>
    </div>

    <!-- 右侧编辑器 -->
    <div class="editor-main">
      <div class="editor-toolbar">
        <span class="editor-path">{{ currentPath || t('appstore.customSelectOrNew') }}</span>
        <div class="toolbar-actions">
          <el-button
            size="small"
            type="primary"
            :disabled="!dirty || !currentPath"
            @click="handleSave"
          >
            {{ t('appstore.customSave') }}
          </el-button>
        </div>
      </div>
      <CodeEditor
        v-model="content"
        class="editor-area"
        :lang="editorLang"
        :readonly="!currentPath"
        :placeholder="t('appstore.customEditorPlaceholder')"
      />
    </div>

    <!-- 树右键菜单：新建文件夹 / 新建文件 / 删除 -->
    <div
      v-show="ctxMenu.visible"
      class="ctx-menu"
      :style="{ top: `${ctxMenu.y}px`, left: `${ctxMenu.x}px` }"
      @contextmenu.prevent
    >
      <div class="ctx-item" @click.stop="handleCtxMkdir">
        <el-icon><Folder /></el-icon>
        <span>{{ t('appstore.customNewFolder') }}</span>
      </div>
      <div class="ctx-item" @click.stop="handleCtxNewFile">
        <el-icon><Document /></el-icon>
        <span>{{ t('appstore.customNewFile') }}</span>
      </div>
      <div class="ctx-item ctx-item-danger" @click.stop="handleCtxDelete">
        <el-icon><Delete /></el-icon>
        <span>{{ t('appstore.customDelete') }}</span>
      </div>
    </div>

    <!-- 新建包：分类 + 包名 → 生成 app.yaml / install.sh 脚手架 -->
    <el-dialog
      v-model="newPkgVisible"
      :title="t('appstore.customPkgDialogTitle')"
      width="420px"
      append-to-body
      destroy-on-close
    >
      <el-form label-width="80px" @submit.prevent>
        <el-form-item :label="t('appstore.customCatLabel')" required>
          <el-select v-model="newPkgForm.cat" :placeholder="t('appstore.customCatPh')">
            <el-option
              v-for="c in CATS"
              :key="c"
              :label="t(`appstore.${CAT_KEY[c]}`)"
              :value="c"
            />
          </el-select>
        </el-form-item>
        <el-form-item :label="t('appstore.customNameLabel')" required>
          <el-input
            v-model="newPkgForm.name"
            :placeholder="t('appstore.customNamePh')"
            maxlength="64"
          />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="newPkgVisible = false">{{ t('common.cancel') }}</el-button>
        <el-button type="primary" :loading="creating" @click="handleCreatePkg">
          {{ t('common.confirm') }}
        </el-button>
      </template>
    </el-dialog>

    <!-- 上传源码包导入 -->
    <el-dialog
      v-model="uploadVisible"
      :title="t('appstore.customUploadTitle')"
      width="440px"
      append-to-body
      destroy-on-close
    >
      <div class="upload-tip">{{ t('appstore.customUploadTip') }}</div>
      <el-upload
        :auto-upload="false"
        :limit="1"
        accept=".tar.gz,.tgz,.zip"
        :on-change="(f: UploadFile) => (uploadFile = (f.raw as File) || null)"
        :on-remove="() => (uploadFile = null)"
      >
        <el-button size="small">{{ t('appstore.storeUploadPick') }}</el-button>
      </el-upload>
      <template #footer>
        <el-button @click="uploadVisible = false">{{ t('common.cancel') }}</el-button>
        <el-button type="primary" :loading="uploading" @click="handleUpload">
          {{ t('appstore.customUploadBtn') }}
        </el-button>
      </template>
    </el-dialog>
  </div>
</template>

<script setup lang="ts">
import { ref, computed, onMounted, onBeforeUnmount } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage, ElMessageBox, type UploadFile } from 'element-plus'
import { Plus, Folder, Document, InfoFilled, Delete, Upload } from '@/icons'
import {
  getCustomTree,
  readCustomFile,
  writeCustomFile,
  mkdirCustom,
  deleteCustom,
  uploadCustom,
  type CustomTreeNode,
} from '@/api/appstore'
import CodeEditor from '@/components/CodeEditor.vue'
import { langFromPath } from '@/utils/editorLang'

const { t } = useI18n()
const emit = defineEmits<{ (e: 'changed'): void }>()

const treeData = ref<CustomTreeNode[]>([])
const treeProps = { label: 'name', children: 'children' }
const currentPath = ref('')
const content = ref('')
const originalContent = ref('')
const dirty = computed(() => content.value !== originalContent.value)
const editorLang = computed(() => (currentPath.value ? langFromPath(currentPath.value) : 'text'))

async function loadTree() {
  try {
    const resp = await getCustomTree()
    const tree = resp.data?.tree
    treeData.value = tree && tree.children ? tree.children : []
  } catch {
    // ignore
  }
}

function handleNodeClick(data: CustomTreeNode) {
  if (data.type !== 'file') return
  openFile(data.path)
}

async function openFile(path: string) {
  if (dirty.value && currentPath.value !== path) {
    try {
      await ElMessageBox.confirm(t('appstore.customUnsavedSwitch'), t('appstore.customNotice'), {
        type: 'warning',
      })
    } catch {
      return
    }
  }
  try {
    const resp = await readCustomFile(path)
    currentPath.value = path
    content.value = resp.data?.content || ''
    originalContent.value = content.value
  } catch (e: any) {
    ElMessage.error(e.message || t('appstore.customReadFailed'))
  }
}

async function handleSave() {
  if (!currentPath.value) return
  try {
    await writeCustomFile({ path: currentPath.value, content: content.value })
    originalContent.value = content.value
    ElMessage.success(t('appstore.customSaved'))
    emit('changed')
  } catch (e: any) {
    ElMessage.error(e.message || t('appstore.customSaveFailed'))
  }
}

// ── 右键菜单：新建文件夹 / 新建文件 / 删除 ────────────────────
const ctxMenu = ref<{ visible: boolean; x: number; y: number; node: CustomTreeNode | null }>({
  visible: false,
  x: 0,
  y: 0,
  node: null,
})

function handleContextMenu(e: MouseEvent, data: CustomTreeNode) {
  e.preventDefault()
  ctxMenu.value = { visible: true, x: e.clientX, y: e.clientY, node: data }
}

function closeCtxMenu() {
  ctxMenu.value.visible = false
}

/** 右键节点下的相对前缀：目录节点取其 path，文件节点取其父目录 */
function ctxDirPrefix(): string {
  const node = ctxMenu.value.node
  if (!node) return ''
  if (node.type === 'dir') return node.path
  const idx = node.path.lastIndexOf('/')
  return idx > 0 ? node.path.slice(0, idx) : ''
}

const NAME_RE = /^[A-Za-z0-9_-]{1,64}$/

async function handleCtxMkdir() {
  const prefix = ctxDirPrefix()
  closeCtxMenu()
  try {
    const { value } = await ElMessageBox.prompt(
      t('appstore.customFolderPrompt', { dir: prefix || '/' }),
      t('appstore.customNewFolder'),
      {
        inputPlaceholder: t('appstore.customNamePh'),
        inputValidator: (v: string) => {
          const name = v.trim()
          if (!NAME_RE.test(name)) return t('appstore.customNameInvalid')
          return true
        },
      },
    )
    const path = prefix ? `${prefix}/${value.trim()}` : value.trim()
    await mkdirCustom({ path })
    ElMessage.success(t('appstore.customMkdirOk'))
    await loadTree()
  } catch (e: any) {
    if (e !== 'cancel') ElMessage.error(e.message || t('appstore.customCreateFailed'))
  }
}

async function handleCtxNewFile() {
  const prefix = ctxDirPrefix()
  closeCtxMenu()
  try {
    const { value } = await ElMessageBox.prompt(
      t('appstore.customFilePrompt', { dir: prefix || '/' }),
      t('appstore.customNewFile'),
      {
        inputPlaceholder: 'install.sh',
        inputValidator: (v: string) => {
          const name = v.trim()
          if (!NAME_RE.test(name) && !/^[A-Za-z0-9_.-]{1,64}$/.test(name)) {
            return t('appstore.customNameInvalid')
          }
          return true
        },
      },
    )
    const path = prefix ? `${prefix}/${value.trim()}` : value.trim()
    await writeCustomFile({ path, content: '' })
    await loadTree()
    await openFile(path)
  } catch (e: any) {
    if (e !== 'cancel') ElMessage.error(e.message || t('appstore.customCreateFailed'))
  }
}

async function handleCtxDelete() {
  const node = ctxMenu.value.node
  closeCtxMenu()
  if (!node) return
  const isDir = node.type === 'dir'
  try {
    await ElMessageBox.confirm(
      t(isDir ? 'appstore.customDeleteDirConfirm' : 'appstore.customDeleteFileConfirm', {
        name: node.name,
      }),
      t('appstore.customDeleteTitle'),
      { type: 'warning' },
    )
  } catch {
    return
  }
  try {
    await deleteCustom({ path: node.path })
    ElMessage.success(t('appstore.customDeleted'))
    if (currentPath.value === node.path || currentPath.value.startsWith(`${node.path}/`)) {
      currentPath.value = ''
      content.value = ''
      originalContent.value = ''
    }
    await loadTree()
    emit('changed')
  } catch (e: any) {
    ElMessage.error(e.message || t('appstore.customDeleteFailed'))
  }
}

// ── 新建包脚手架 ────────────────────────────────────────────
// 固定分类：与商店页（AppStorePackages）的分类筛选保持一致
const CAT_KEY: Record<string, string> = {
  infra: 'catInfra',
  application: 'catApplication',
  webapps: 'catWebapps',
  database: 'catDatabase',
  library: 'catLibrary',
  plugins: 'catPlugins',
  tools: 'catTools',
}
const CATS = Object.keys(CAT_KEY)

const newPkgVisible = ref(false)
const creating = ref(false)
const newPkgForm = ref({ cat: 'library', name: '' })

function openNewPkg() {
  newPkgForm.value = { cat: 'library', name: '' }
  newPkgVisible.value = true
}

function appYamlTemplate(cat: string, name: string): string {
  return [
    `name: ${name}`,
    `title: ${name}`,
    `category: ${cat}`,
    'description: ',
    'version: ["1.0.0"]',
    'scripts:',
    '  install: install.sh',
    '',
  ].join('\n')
}

function installShTemplate(name: string): string {
  return [
    '#!/bin/sh',
    `# ${name} 安装脚本：由 zapexec 以 root 执行。可用环境变量：`,
    '#   ZAP_PATH     面板安装根（如 /usr/local/zap）',
    '#   APP_NAME     包名（app.yaml 的 name）',
    '#   PKG_SRC_PATH 本包源码目录（custom/<分类>/<包名>）',
    'set -e',
    '',
    'echo "安装 $APP_NAME ..."',
    '',
  ].join('\n')
}

async function handleCreatePkg() {
  const cat = newPkgForm.value.cat.trim()
  const name = newPkgForm.value.name.trim()
  if (!CATS.includes(cat)) {
    ElMessage.warning(t('appstore.customCatRequired'))
    return
  }
  if (!NAME_RE.test(name)) {
    ElMessage.warning(t('appstore.customNameInvalid'))
    return
  }
  creating.value = true
  try {
    const dir = `${cat}/${name}`
    await mkdirCustom({ path: dir })
    await writeCustomFile({ path: `${dir}/app.yaml`, content: appYamlTemplate(cat, name) })
    await writeCustomFile({ path: `${dir}/install.sh`, content: installShTemplate(name) })
    newPkgVisible.value = false
    ElMessage.success(t('appstore.customPkgCreated'))
    await loadTree()
    await openFile(`${dir}/app.yaml`)
    emit('changed')
  } catch (e: any) {
    ElMessage.error(e.message || t('appstore.customCreateFailed'))
  } finally {
    creating.value = false
  }
}

// ── 上传源码包导入 ──────────────────────────────────────────
const uploadVisible = ref(false)
const uploading = ref(false)
const uploadFile = ref<File | null>(null)

async function handleUpload() {
  if (!uploadFile.value) {
    ElMessage.warning(t('appstore.storeUploadNeedFile'))
    return
  }
  uploading.value = true
  try {
    const form = new FormData()
    form.append('file', uploadFile.value)
    const resp = await uploadCustom(form)
    ElMessage.success(resp.message || t('appstore.customUploadOk'))
    uploadVisible.value = false
    uploadFile.value = null
    await loadTree()
    emit('changed')
  } catch (e: any) {
    ElMessage.error(e.message || t('appstore.customUploadFailed'))
  } finally {
    uploading.value = false
  }
}

// Ctrl/Cmd + S 保存当前文件
function onKeydown(e: KeyboardEvent) {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
    if (!currentPath.value || !dirty.value) return
    e.preventDefault()
    void handleSave()
  }
}

onMounted(() => {
  loadTree()
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('click', closeCtxMenu)
  window.addEventListener('resize', closeCtxMenu)
})

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('click', closeCtxMenu)
  window.removeEventListener('resize', closeCtxMenu)
})
</script>

<style scoped>
.custom-page {
  display: flex;
  height: calc(100vh - 260px);
  min-height: 420px;
  background: var(--el-bg-color);
  border-radius: 4px;
  overflow: hidden;
}

.custom-sidebar {
  width: 300px;
  min-width: 300px;
  border-right: 1px solid var(--el-border-color-lighter);
  display: flex;
  flex-direction: column;
  background: var(--el-bg-color-page);
}

.sidebar-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 12px 16px;
  border-bottom: 1px solid var(--el-border-color-lighter);
}

.sidebar-title {
  font-size: 14px;
  font-weight: 600;
  color: var(--el-text-color-primary);
  white-space: nowrap;
}

.header-actions {
  display: flex;
  gap: 6px;
}

.sidebar-tree {
  flex: 1;
  padding: 8px;
}

.tree-node {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 13px;
}

.tree-label {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.sidebar-tip {
  display: flex;
  align-items: flex-start;
  gap: 6px;
  padding: 10px 12px;
  border-top: 1px solid var(--el-border-color-lighter);
  font-size: 11px;
  color: var(--el-text-color-secondary);
  line-height: 1.5;
  background: var(--el-fill-color-light);
}

.sidebar-tip .el-icon {
  margin-top: 2px;
  flex-shrink: 0;
}

.editor-main {
  flex: 1;
  display: flex;
  flex-direction: column;
  min-width: 0;
}

.editor-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 10px 16px;
  border-bottom: 1px solid var(--el-border-color-lighter);
}

.editor-path {
  font-size: 13px;
  color: var(--el-color-primary);
  font-family: monospace;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.toolbar-actions {
  display: flex;
  gap: 8px;
  flex-shrink: 0;
}

.editor-area {
  flex: 1;
  min-height: 0;
  border-top: 1px solid var(--el-border-color-lighter);
  background: var(--el-bg-color);
}

.ctx-menu {
  position: fixed;
  z-index: 3000;
  min-width: 140px;
  padding: 4px 0;
  background: var(--el-bg-color-overlay);
  border: 1px solid var(--el-border-color-light);
  border-radius: 4px;
  box-shadow: var(--el-box-shadow-light);
}

.ctx-item {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 14px;
  font-size: 13px;
  color: var(--el-text-color-regular);
  cursor: pointer;
}

.ctx-item:hover {
  background: var(--el-fill-color-light);
}

.ctx-item-danger {
  color: var(--el-color-danger);
}

.ctx-item-danger:hover {
  background: var(--el-color-danger-light-9);
}

.upload-tip {
  margin-bottom: 12px;
  font-size: 12px;
  color: var(--el-text-color-secondary);
  line-height: 1.6;
}
</style>
