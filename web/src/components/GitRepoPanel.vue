<template>
  <div v-loading="loading" class="git-repo-panel">
    <!-- 打开 / 克隆 / 初始化（独立页面模式） -->
    <div v-if="showOpenBar" class="open-bar">
      <el-input
        v-model="cwdInput"
        :placeholder="t('gitRepo.pathPh')"
        clearable
        style="width: 340px"
        @keyup.enter="openRepo(cwdInput)"
      >
        <template #prepend>{{ t('gitRepo.pathLabel') }}</template>
      </el-input>
      <el-button type="primary" :loading="busy" @click="openRepo(cwdInput)">
        <el-icon><FolderOpened /></el-icon>
        {{ t('gitRepo.open') }}
      </el-button>
      <el-button :loading="busy" @click="openCloneDlg">
        <el-icon><Download /></el-icon>
        {{ t('gitRepo.clone') }}
      </el-button>
      <el-button :loading="busy" @click="doInit">
        <el-icon><Plus /></el-icon>
        {{ t('gitRepo.init') }}
      </el-button>
      <span v-if="recents.length" class="recents">
        <span class="recents-label">{{ t('gitRepo.recent') }}:</span>
        <el-tag
          v-for="r in recents"
          :key="r"
          size="small"
          class="recent-tag"
          :type="r === cwd ? 'primary' : 'info'"
          :effect="r === cwd ? 'dark' : 'plain'"
          @click="openRepo(r)"
        >
          {{ r }}
        </el-tag>
      </span>
    </div>

    <template v-if="cwd && !repoError">
      <!-- 概览 -->
      <el-card shadow="never" class="ov-card">
        <div class="ov-head">
          <div class="ov-path">
            <el-icon><FolderOpened /></el-icon>
            <span class="path-text">{{ cwd }}</span>
            <el-tag v-if="repo?.head" size="small" type="success" effect="plain">
              {{ t('gitRepo.head') }} {{ repo?.head?.hash.slice(0, 8) }}
            </el-tag>
          </div>
          <div class="ov-actions">
            <el-select
              v-model="branchInput"
              filterable
              :placeholder="t('gitRepo.branch')"
              size="small"
              style="width: 180px"
              @change="switchTo"
            >
              <el-option v-for="b in localBranches" :key="b.name" :label="b.name" :value="b.name">
                <span>{{ b.name }}</span>
                <el-tag v-if="b.head" size="small" type="success" style="margin-left: 6px">
                  HEAD
                </el-tag>
              </el-option>
            </el-select>
            <el-button size="small" :loading="busy" @click="syncOp('fetch')">
              {{ t('gitRepo.fetch') }}
            </el-button>
            <el-select v-model="pullMode" size="small" style="width: 190px">
              <el-option value="ff-only" :label="t('gitRepo.pullFfOnly')" />
              <el-option value="rebase" :label="t('gitRepo.pullRebase')" />
              <el-option value="merge" :label="t('gitRepo.pullMerge')" />
            </el-select>
            <el-button size="small" :loading="busy" @click="syncOp('pull')">
              {{ t('gitRepo.pull') }}
            </el-button>
            <el-button size="small" type="primary" :loading="busy" @click="syncOp('push')">
              {{ t('gitRepo.push') }}
            </el-button>
            <el-button size="small" :loading="busy" @click="openRepo(cwd)">
              <el-icon><Refresh /></el-icon>
              {{ t('gitRepo.refresh') }}
            </el-button>
          </div>
        </div>
        <el-descriptions :column="4" size="small" border class="ov-desc">
          <el-descriptions-item :label="t('gitRepo.branch')">
            {{ repo?.branch }}
          </el-descriptions-item>
          <el-descriptions-item :label="t('gitRepo.upstream')">
            {{ repo?.upstream || t('gitRepo.noUpstream') }}
            <template v-if="repo?.ahead || repo?.behind">
              <el-tag size="small" type="warning" style="margin-left: 6px">
                {{ t('gitRepo.aheadBehind') }} {{ repo?.ahead }}/{{ repo?.behind }}
              </el-tag>
            </template>
          </el-descriptions-item>
          <el-descriptions-item :label="t('gitRepo.dirty')">
            <el-tag v-if="repo?.dirty" size="small" type="danger">
              {{ repo?.dirty }} {{ t('gitRepo.files') }}
            </el-tag>
            <el-tag v-else size="small" type="success">{{ t('gitRepo.clean') }}</el-tag>
          </el-descriptions-item>
          <el-descriptions-item :label="t('gitRepo.remotes')">
            {{ repo?.remotes?.length || 0 }}
          </el-descriptions-item>
        </el-descriptions>
      </el-card>

      <el-tabs v-model="tab" class="git-tabs">
        <!-- 变更 -->
        <el-tab-pane :label="changeLabel" name="changes">
          <el-card shadow="never">
            <div class="bar">
              <el-button
                size="small"
                :loading="busy"
                :disabled="!picked.length"
                @click="stageOp('add')"
              >
                {{ t('gitRepo.stageSel') }}
              </el-button>
              <el-button
                size="small"
                :loading="busy"
                :disabled="!picked.length"
                @click="stageOp('unstage')"
              >
                {{ t('gitRepo.unstageSel') }}
              </el-button>
              <el-button
                size="small"
                type="danger"
                plain
                :loading="busy"
                :disabled="!picked.length"
                @click="restoreFiles"
              >
                {{ t('gitRepo.restoreSel') }}
              </el-button>
              <span class="spacer" />
              <el-input
                v-model="commitMsg"
                :placeholder="t('gitRepo.commitPh')"
                size="small"
                style="width: 320px"
                @keyup.enter="doCommit"
              />
              <el-button
                size="small"
                type="primary"
                :loading="busy"
                :disabled="!canCommit"
                @click="doCommit"
              >
                {{ t('gitRepo.commit') }}
              </el-button>
              <el-tooltip :content="t('gitRepo.amendTip')" placement="top">
                <el-checkbox v-model="commitAmend">amend</el-checkbox>
              </el-tooltip>
            </div>
            <el-table
              :data="status?.items || []"
              size="small"
              max-height="380"
              @selection-change="picked = $event"
            >
              <el-table-column type="selection" width="42" />
              <el-table-column :label="t('gitRepo.colSt')" width="130">
                <template #default="{ row }">
                  <el-tooltip
                    v-if="row.submodule"
                    :content="row.subDirtyOnly ? t('gitRepo.subDirtyTip') : t('gitRepo.subTip')"
                    placement="top"
                  >
                    <el-tag size="small" :type="stType(row)">{{ stCode(row) }}</el-tag>
                  </el-tooltip>
                  <el-tag v-else size="small" :type="stType(row)">{{ stCode(row) }}</el-tag>
                </template>
              </el-table-column>
              <el-table-column prop="path" :label="t('gitRepo.colFile')" show-overflow-tooltip />
              <el-table-column width="70" align="center">
                <template #default="{ row }">
                  <el-button link type="primary" size="small" @click="showDiff(row.path)">
                    {{ t('gitRepo.diff') }}
                  </el-button>
                </template>
              </el-table-column>
            </el-table>
          </el-card>
        </el-tab-pane>

        <!-- 历史 -->
        <el-tab-pane :label="t('gitRepo.tabLog')" name="log">
          <el-card shadow="never">
            <div v-loading="logLoading">
              <el-timeline v-if="log.length" class="log-tl">
                <el-timeline-item
                  v-for="c in log"
                  :key="c.hash"
                  :timestamp="fmtTs(c.ts)"
                  placement="top"
                  :hollow="true"
                >
                  <div class="log-line">
                    <span class="log-hash">{{ c.short }}</span>
                    <span class="log-msg">{{ c.subject }}</span>
                  </div>
                  <div class="log-author">{{ c.author }}</div>
                  <div class="log-ops">
                    <el-button link size="small" @click="showDiffAt(c.hash)">
                      {{ t('gitRepo.diff') }}
                    </el-button>
                  </div>
                </el-timeline-item>
              </el-timeline>
              <el-empty v-else :description="t('gitRepo.noData')" />
              <div v-if="log.length" class="bar center">
                <el-button size="small" :loading="logLoading" @click="loadLog(logOffset + 50)">
                  {{ t('gitRepo.loadMore') }}
                </el-button>
              </div>
            </div>
          </el-card>
        </el-tab-pane>

        <!-- 分支 -->
        <el-tab-pane :label="t('gitRepo.tabBranches')" name="branch">
          <el-card shadow="never">
            <div class="bar">
              <el-input
                v-model="newBranch"
                :placeholder="t('gitRepo.newBranchPh')"
                size="small"
                style="width: 240px"
              />
              <el-checkbox v-model="checkoutAfterCreate" size="small">
                {{ t('gitRepo.checkoutAfterCreate') }}
              </el-checkbox>
              <el-button size="small" type="primary" :loading="busy" @click="createBranch">
                {{ t('gitRepo.newBranch') }}
              </el-button>
            </div>
            <el-table :data="localBranches" size="small">
              <el-table-column :label="t('gitRepo.colBranch')" min-width="160">
                <template #default="{ row }">
                  <span :class="{ 'cur-branch': row.head }">{{ row.name }}</span>
                  <el-tag v-if="row.head" size="small" type="success" style="margin-left: 6px">
                    HEAD
                  </el-tag>
                </template>
              </el-table-column>
              <el-table-column prop="upstream" :label="t('gitRepo.upstream')" min-width="160">
                <template #default="{ row }">{{ row.upstream || '—' }}</template>
              </el-table-column>
              <el-table-column prop="subject" :label="t('gitRepo.colDesc')" show-overflow-tooltip />
              <el-table-column width="220" align="center">
                <template #default="{ row }">
                  <el-button
                    link
                    size="small"
                    type="primary"
                    :disabled="row.head"
                    @click="switchTo(row.name)"
                  >
                    {{ t('gitRepo.checkout') }}
                  </el-button>
                  <el-button link size="small" @click="renameDlg(row)">
                    {{ t('gitRepo.renameBranch') }}
                  </el-button>
                  <el-button
                    link
                    size="small"
                    type="danger"
                    :disabled="row.head"
                    @click="deleteBranch(row)"
                  >
                    {{ t('gitRepo.deleteBranch') }}
                  </el-button>
                </template>
              </el-table-column>
            </el-table>
          </el-card>
        </el-tab-pane>

        <!-- Stash -->
        <el-tab-pane :label="t('gitRepo.tabStash')" name="stash">
          <el-card shadow="never">
            <div class="bar">
              <el-input
                v-model="stashMsg"
                :placeholder="t('gitRepo.stashSavePh')"
                size="small"
                style="width: 260px"
              />
              <el-button size="small" type="primary" :loading="busy" @click="stashSave">
                {{ t('gitRepo.stashSave') }}
              </el-button>
              <span class="spacer" />
              <el-button size="small" :loading="busy" @click="loadStash">
                <el-icon><Refresh /></el-icon>
                {{ t('gitRepo.refresh') }}
              </el-button>
            </div>
            <el-table :data="stashes" size="small">
              <el-table-column prop="ref" :label="t('gitRepo.colRef')" width="100" />
              <el-table-column
                prop="desc"
                :label="t('gitRepo.colDesc')"
                min-width="240"
                show-overflow-tooltip
              />
              <el-table-column prop="date" :label="t('gitRepo.colDate')" width="180" />
              <el-table-column width="240" align="center">
                <template #default="{ row }">
                  <el-button link size="small" type="primary" @click="stashOp('apply', row)">
                    {{ t('gitRepo.apply') }}
                  </el-button>
                  <el-button link size="small" @click="stashOp('pop', row)">
                    {{ t('gitRepo.pop') }}
                  </el-button>
                  <el-button link size="small" type="danger" @click="stashOp('drop', row)">
                    {{ t('gitRepo.drop') }}
                  </el-button>
                </template>
              </el-table-column>
            </el-table>
          </el-card>
        </el-tab-pane>

        <!-- 设置：远程管理 + SSH 密钥绑定 + 提交签名 -->
        <el-tab-pane :label="t('gitRepo.tabSettings')" name="settings">
          <el-card shadow="never">
            <template #header>{{ t('gitRepo.cardIdentity') }}</template>
            <el-form label-width="150px" size="small">
              <el-form-item :label="t('gitRepo.identityScope')">
                <el-radio-group :model-value="idMode" @change="onIdModeChange">
                  <el-radio value="global">{{ t('gitRepo.useGlobal') }}</el-radio>
                  <el-radio value="local">{{ t('gitRepo.useLocal') }}</el-radio>
                </el-radio-group>
              </el-form-item>
              <el-form-item :label="t('gitRepo.identityName')">
                <el-input
                  :model-value="idName"
                  :disabled="idMode === 'global'"
                  style="width: 320px"
                  @update:model-value="onIdName"
                />
              </el-form-item>
              <el-form-item :label="t('gitRepo.identityEmail')">
                <el-input
                  :model-value="idEmail"
                  :disabled="idMode === 'global'"
                  style="width: 320px"
                  @update:model-value="onIdEmail"
                />
              </el-form-item>
              <el-form-item>
                <el-button type="primary" :loading="busy" @click="saveIdentity">
                  {{ t('gitRepo.save') }}
                </el-button>
                <span class="set-tip">{{ t('gitRepo.identityTip') }}</span>
              </el-form-item>
            </el-form>
          </el-card>

          <el-card shadow="never" class="set-card">
            <template #header>
              <div class="set-head">
                <span>{{ t('gitRepo.cardRemotes') }}</span>
                <el-button size="small" type="primary" plain @click="openAddRemote">
                  <el-icon><Plus /></el-icon>
                  {{ t('gitRepo.addRemote') }}
                </el-button>
              </div>
            </template>
            <el-table :data="repo?.remotes || []" size="small" :empty-text="t('gitRepo.noRemotes')">
              <el-table-column :label="t('gitRepo.colName')" prop="name" width="140" />
              <el-table-column
                :label="t('gitRepo.colUrl')"
                prop="url"
                min-width="220"
                show-overflow-tooltip
              />
              <el-table-column :label="t('gitRepo.colKey')" width="200">
                <template #default="{ row }">
                  <el-select
                    :model-value="row.ssh_key || ''"
                    size="small"
                    :loading="busy"
                    @change="(v: string) => setRemoteKey(row.name, v)"
                  >
                    <el-option :label="t('gitRepo.keySystem')" value="" />
                    <el-option v-for="k in sshKeys" :key="k.name" :label="k.name" :value="k.name" />
                  </el-select>
                </template>
              </el-table-column>
              <el-table-column :label="t('gitRepo.colOps')" width="160" align="right">
                <template #default="{ row }">
                  <el-button size="small" text type="primary" @click="openEditUrl(row)">
                    {{ t('gitRepo.editUrl') }}
                  </el-button>
                  <el-button size="small" text type="danger" @click="removeRemote(row.name)">
                    {{ t('gitRepo.remove') }}
                  </el-button>
                </template>
              </el-table-column>
            </el-table>
          </el-card>

          <el-card shadow="never" class="set-card">
            <template #header>{{ t('gitRepo.cardSsh') }}</template>
            <el-form label-width="150px" size="small">
              <el-form-item :label="t('gitRepo.defaultKey')">
                <div>
                  <el-select
                    :model-value="repo?.default_key || ''"
                    style="width: 240px"
                    :loading="busy"
                    @change="setDefaultKey"
                  >
                    <el-option :label="t('gitRepo.keySystem')" value="" />
                    <el-option v-for="k in sshKeys" :key="k.name" :label="k.name" :value="k.name" />
                  </el-select>
                  <div class="set-tip">{{ t('gitRepo.defaultKeyTip') }}</div>
                </div>
              </el-form-item>
              <el-form-item :label="t('gitRepo.signLabel')">
                <div>
                  <el-select
                    :model-value="repo?.sign?.enabled ? repo.sign.key || 'default' : ''"
                    style="width: 240px"
                    :loading="busy"
                    @change="setSign"
                  >
                    <el-option :label="t('gitRepo.signOff')" value="" />
                    <el-option :label="t('gitRepo.keySystem')" value="default" />
                    <el-option v-for="k in sshKeys" :key="k.name" :label="k.name" :value="k.name" />
                  </el-select>
                  <div class="set-tip">{{ t('gitRepo.signTip') }}</div>
                </div>
              </el-form-item>
            </el-form>
          </el-card>
        </el-tab-pane>
      </el-tabs>
    </template>

    <!-- 独立页：尚未打开仓库 -->
    <el-empty v-else-if="!loading && showOpenBar" :description="t('gitRepo.notOpen')" />

    <!-- 嵌入态：目录还不是仓库 → 就地初始化 / 克隆 -->
    <el-empty v-else-if="!loading" :description="t('gitRepo.notRepo')">
      <el-button type="primary" :loading="busy" @click="doInit">
        <el-icon><Plus /></el-icon>
        {{ t('gitRepo.initHere') }}
      </el-button>
      <el-button :loading="busy" @click="openCloneDlg">
        <el-icon><Download /></el-icon>
        {{ t('gitRepo.cloneHere') }}
      </el-button>
    </el-empty>

    <!-- diff 弹窗：按文件分块 + 逐行语法高亮 -->
    <el-dialog v-model="diffDlg" :title="diffTitle" width="860px" destroy-on-close append-to-body>
      <div v-if="diffFiles.length" class="diff-wrap">
        <div v-for="(f, fi) in diffFiles" :key="fi" class="diff-file">
          <div v-if="f.name" class="diff-file-head">{{ f.name }}</div>
          <pre class="diff-pre"><span
            v-for="(l, li) in f.lines"
            :key="li"
            :class="l.cls"
          >{{ l.text || ' ' }}</span></pre>
        </div>
      </div>
      <div v-else class="diff-empty">{{ t('gitRepo.noDiff') }}</div>
    </el-dialog>

    <!-- 重命名分支弹窗 -->
    <el-dialog
      v-model="renameDlgShow"
      :title="t('gitRepo.renameBranch')"
      width="420px"
      append-to-body
    >
      <el-input v-model="renameTo" :placeholder="t('gitRepo.newBranchPh')" />
      <template #footer>
        <el-button @click="renameDlgShow = false">{{ t('gitRepo.cancel') }}</el-button>
        <el-button type="primary" :loading="busy" @click="doRenameBranch">
          {{ t('gitRepo.ok') }}
        </el-button>
      </template>
    </el-dialog>

    <!-- 克隆弹窗 -->
    <el-dialog v-model="cloneDlg" :title="t('gitRepo.clone')" width="460px" append-to-body>
      <el-form label-position="top">
        <el-form-item v-if="showOpenBar" :label="t('gitRepo.cloneDir')">
          <el-input v-model="cloneDir" :placeholder="t('gitRepo.cloneDirPh')" />
        </el-form-item>
        <el-form-item :label="t('gitRepo.cloneUrl')">
          <el-input v-model="cloneUrl" :placeholder="t('gitRepo.cloneUrlPh')" />
        </el-form-item>
        <el-form-item :label="t('gitRepo.cloneKey')">
          <el-select v-model="cloneKey" style="width: 100%">
            <el-option :label="t('gitRepo.keySystem')" value="" />
            <el-option v-for="k in sshKeys" :key="k.name" :label="k.name" :value="k.name" />
          </el-select>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="cloneDlg = false">{{ t('gitRepo.cancel') }}</el-button>
        <el-button type="primary" :loading="busy" @click="doClone">
          {{ t('gitRepo.cloneBtn') }}
        </el-button>
      </template>
    </el-dialog>

    <!-- 添加 / 编辑远程弹窗 -->
    <el-dialog
      v-model="remoteDlg"
      :title="remoteEdit ? t('gitRepo.editUrl') : t('gitRepo.addRemote')"
      width="460px"
      append-to-body
    >
      <el-form label-position="top">
        <el-form-item :label="t('gitRepo.remoteName')">
          <el-input v-model="remoteName" :disabled="remoteEdit" placeholder="origin" />
        </el-form-item>
        <el-form-item :label="t('gitRepo.remoteUrl')">
          <el-input v-model="remoteUrl" placeholder="git@github.com:user/repo.git" />
        </el-form-item>
        <el-form-item v-if="!remoteEdit" :label="t('gitRepo.colKey')">
          <el-select v-model="remoteKey" style="width: 100%">
            <el-option :label="t('gitRepo.keySystem')" value="" />
            <el-option v-for="k in sshKeys" :key="k.name" :label="k.name" :value="k.name" />
          </el-select>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="remoteDlg = false">{{ t('gitRepo.cancel') }}</el-button>
        <el-button type="primary" :loading="busy" @click="saveRemote">
          {{ t('gitRepo.ok') }}
        </el-button>
      </template>
    </el-dialog>
  </div>
</template>

<script setup lang="ts">
/**
 * 内置 Git 仓库面板：概览 / 变更 / 历史 / 分支 / stash 五个视图。
 * 独立页（开发 → Git 仓库）带打开栏；文件管理器右键、编辑器工具栏以嵌入态复用
 * （show-open-bar=false，initial-cwd 指定目录；目录还不是仓库时就地 init / clone）。
 * 接口与 zapd /git/* 一一对应：读 = git:view，写 = git:write（后端落审计）。
 */
import { computed, onMounted, ref, watch } from 'vue'
import { Download, FolderOpened, Plus, Refresh } from '@element-plus/icons-vue'
import { ElMessage, ElMessageBox } from 'element-plus'
import { useI18n } from 'vue-i18n'
import {
  gitBranch,
  gitBranches,
  gitCommit,
  gitDiff,
  gitLog,
  gitRemote,
  gitRepo,
  gitSetup,
  gitStage,
  gitStashList,
  gitStashOp,
  gitStatus,
  gitSync,
  type GitBranchItem,
  type GitBranchesInfo,
  type GitLogItem,
  type GitRemoteItem,
  type GitRepoInfo,
  type GitStashItem,
  type GitStatusItem,
} from '@/api/git'
import { getUserSshKeys, type UserSshKey } from '@/api/terminal'

const props = withDefaults(
  defineProps<{
    /** 嵌入态：挂载后自动打开的仓库目录 */
    initialCwd?: string
    /** 是否显示顶部打开栏（独立页 true；弹窗嵌入 false） */
    showOpenBar?: boolean
  }>(),
  { initialCwd: '', showOpenBar: true },
)

const { t } = useI18n()

const RECENT_KEY = 'zap.git.recent'

const cwd = ref('')
const cwdInput = ref('')
const repoError = ref(false)
const loading = ref(false)
const busy = ref(false)
const tab = ref('changes')

const repo = ref<GitRepoInfo | null>(null)
const status = ref<{ items: GitStatusItem[] } | null>(null)
const branchesInfo = ref<GitBranchesInfo | null>(null)
const log = ref<GitLogItem[]>([])
const logOffset = ref(0)
const logLoading = ref(false)
const stashes = ref<GitStashItem[]>([])
const recents = ref<string[]>([])

const picked = ref<GitStatusItem[]>([])
const commitMsg = ref('')
const commitAmend = ref(false)
/** pull 策略：仅快进（缺省）/ 变基 / 合并 */
const pullMode = ref<'ff-only' | 'rebase' | 'merge'>('ff-only')
const branchInput = ref('')
const newBranch = ref('')
const checkoutAfterCreate = ref(true)
const stashMsg = ref('')
const diffDlg = ref(false)
const diffTitle = ref('')
const diffText = ref('')
const renameDlgShow = ref(false)
const renameFrom = ref('')
const renameTo = ref('')
const cloneDlg = ref(false)
const cloneDir = ref('')
const cloneUrl = ref('')
const cloneKey = ref('')

// ── 设置 tab：远程管理 + SSH 密钥 ──
const sshKeys = ref<UserSshKey[]>([])
const remoteDlg = ref(false)
const remoteEdit = ref(false)
const remoteName = ref('')
const remoteUrl = ref('')
const remoteKey = ref('')

const localBranches = computed<GitBranchItem[]>(() => branchesInfo.value?.local || [])

const changeLabel = computed(() => {
  const n = status.value?.items?.length || 0
  return n ? `${t('gitRepo.tabChanges')} (${n})` : t('gitRepo.tabChanges')
})

function fmtTs(ts: number) {
  return new Date(ts * 1000).toLocaleString(undefined, { hour12: false })
}

function loadRecents() {
  try {
    recents.value = JSON.parse(localStorage.getItem(RECENT_KEY) || '[]')
  } catch {
    recents.value = []
  }
}
function pushRecent(p: string) {
  const list = [p, ...recents.value.filter((x) => x !== p)].slice(0, 6)
  recents.value = list
  localStorage.setItem(RECENT_KEY, JSON.stringify(list))
}

async function withBusy<T>(fn: () => Promise<T>): Promise<T | null> {
  busy.value = true
  try {
    return await fn()
  } catch (e) {
    ElMessage.error(String(e))
    return null
  } finally {
    busy.value = false
  }
}

async function openRepo(path: string, quiet = false) {
  const p = (path || '').trim()
  if (!p) return
  cwdInput.value = p
  loading.value = true
  repoError.value = false
  try {
    const res = await gitRepo(p)
    repo.value = res.data as GitRepoInfo
    cwd.value = p
    pushRecent(p)
    branchInput.value = repo.value.branch
    await Promise.all([loadStatus(), loadBranches(), loadLog(0), loadStash()])
  } catch (e) {
    cwd.value = p
    repoError.value = true
    if (!quiet) ElMessage.error(String(e))
  } finally {
    loading.value = false
  }
}

async function loadStatus() {
  const res = await gitStatus(cwd.value)
  status.value = res.data as { items: GitStatusItem[] }
}
async function loadBranches() {
  const res = await gitBranches(cwd.value)
  branchesInfo.value = res.data as GitBranchesInfo
  if (branchesInfo.value.current) branchInput.value = branchesInfo.value.current
}
async function loadLog(offset: number) {
  logLoading.value = true
  try {
    const res = await gitLog(cwd.value, { limit: 50, offset })
    const items = (res.data as { items: GitLogItem[] }).items
    log.value = offset === 0 ? items : [...log.value, ...items]
    logOffset.value = offset
  } finally {
    logLoading.value = false
  }
}
async function loadStash() {
  const res = await gitStashList(cwd.value)
  stashes.value = (res.data as { items: GitStashItem[] }).items
}

async function doInit() {
  const p = (props.showOpenBar ? cwdInput.value : cwd.value).trim()
  if (!p) return
  try {
    await ElMessageBox.confirm(t('gitRepo.initConfirm', { cwd: p }), t('gitRepo.init'), {
      type: 'warning',
    })
  } catch {
    return
  }
  const res = await withBusy(() => gitSetup(p, 'init'))
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    await openRepo(p, !props.showOpenBar)
  }
}

function openCloneDlg() {
  if (!props.showOpenBar) cloneDir.value = cwd.value
  cloneDlg.value = true
}

async function doClone() {
  const dir = (props.showOpenBar ? cloneDir.value : cwd.value).trim()
  const url = cloneUrl.value.trim()
  if (!dir || !url) return
  const res = await withBusy(() => gitSetup(dir, 'clone', url, cloneKey.value || undefined))
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    cloneDlg.value = false
    cloneUrl.value = ''
    await openRepo((res.data as { root: string }).root, !props.showOpenBar)
  }
}

async function stageOp(op: 'add' | 'unstage' | 'restore') {
  const paths = picked.value.map((f) => f.path)
  const res = await withBusy(() => gitStage(cwd.value, op, paths))
  if (res) {
    // 后端检测到 add 后暂存区仍为空（典型：子模块仅内部改动）时给出警告而非成功
    if ((res.data as { nothingStaged?: boolean })?.nothingStaged)
      ElMessage.warning({ message: t('gitRepo.nothingStaged'), duration: 6000 })
    else ElMessage.success(t('gitRepo.opOk'))
    await Promise.all([loadStatus(), loadRepoInfo()])
  }
}

async function restoreFiles() {
  const paths = picked.value.map((f) => f.path)
  try {
    await ElMessageBox.confirm(t('gitRepo.restoreConfirm'), { type: 'warning' })
  } catch {
    return
  }
  await stageOp('restore')
}

async function loadRepoInfo() {
  const res = await gitRepo(cwd.value)
  repo.value = res.data as GitRepoInfo
}

/** 有暂存区更改才允许提交（git commit 只提交暂存内容）；勾选 amend 时无新暂存也允许改写上次提交 */
const canCommit = computed(
  () => commitAmend.value || (status.value?.items || []).some((i) => i.index !== ' '),
)

async function doCommit() {
  const msg = commitMsg.value.trim()
  if (!msg) {
    ElMessage.warning(t('gitRepo.commitPh'))
    return
  }
  if (!canCommit.value) {
    ElMessage.warning(t('gitRepo.needStage'))
    return
  }
  const res = await withBusy(() => gitCommit(cwd.value, msg, commitAmend.value))
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    commitMsg.value = ''
    commitAmend.value = false
    await Promise.all([loadStatus(), loadLog(0), loadBranches(), loadRepoInfo()])
  }
}

async function showDiff(path: string) {
  const res = await withBusy(() => gitDiff(cwd.value, { path }))
  if (res) {
    diffTitle.value = path
    diffText.value = (res.data as { diff: string }).diff
    diffDlg.value = true
  }
}
async function showDiffAt(hash: string) {
  const res = await withBusy(() => gitDiff(cwd.value, { commit: hash }))
  if (res) {
    diffTitle.value = `${hash.slice(0, 8)} · ${t('gitRepo.diff')}`
    diffText.value = (res.data as { diff: string }).diff
    diffDlg.value = true
  }
}

// ── diff 渲染（按文件分块 + 行级高亮）────────────────────────

interface DiffLine {
  cls: string
  text: string
}
interface DiffFile {
  name: string
  lines: DiffLine[]
}

function diffLineCls(l: string): string {
  if (l.startsWith('+++') || l.startsWith('---')) return 'd-file'
  if (l.startsWith('@@')) return 'd-hunk'
  if (l.startsWith('+')) return 'd-add'
  if (l.startsWith('-')) return 'd-del'
  if (
    l.startsWith('diff ') ||
    l.startsWith('index ') ||
    l.startsWith('commit ') ||
    l.startsWith('Author:') ||
    l.startsWith('Date:') ||
    l.startsWith('new file') ||
    l.startsWith('deleted file') ||
    l.startsWith('similarity') ||
    l.startsWith('rename ') ||
    l.startsWith('Binary')
  )
    return 'd-meta'
  return 'd-ctx'
}

/** 每个 `diff --git` 起一个新文件块；提交信息头部归入无名块 */
const diffFiles = computed<DiffFile[]>(() => {
  if (!diffText.value) return []
  const files: DiffFile[] = []
  let cur: DiffFile = { name: '', lines: [] }
  files.push(cur)
  for (const raw of diffText.value.split('\n')) {
    if (raw.startsWith('diff --git ')) {
      const m = / b\/(.+)$/.exec(raw)
      cur = { name: m ? m[1] : raw.slice(11), lines: [] }
      files.push(cur)
    }
    cur.lines.push({ cls: diffLineCls(raw), text: raw })
  }
  return files.filter((f) => f.lines.length)
})

async function syncOp(op: 'fetch' | 'pull' | 'push') {
  const res = await withBusy(() =>
    gitSync(cwd.value, op, op === 'pull' ? { pull_mode: pullMode.value } : undefined),
  )
  if (res) {
    ElMessage.success(`${op} ${t('gitRepo.done')}`)
    await Promise.all([loadRepoInfo(), loadBranches(), loadStatus()])
  }
}

async function switchTo(name: string) {
  const res = await withBusy(() => gitBranch(cwd.value, 'checkout', name))
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    await Promise.all([loadRepoInfo(), loadBranches(), loadStatus()])
  } else {
    branchInput.value = branchesInfo.value?.current || ''
  }
}

async function createBranch() {
  const name = newBranch.value.trim()
  if (!name) return
  const res = await withBusy(() => gitBranch(cwd.value, 'create', name))
  if (res) {
    if (checkoutAfterCreate.value) await withBusy(() => gitBranch(cwd.value, 'checkout', name))
    ElMessage.success(t('gitRepo.opOk'))
    newBranch.value = ''
    await Promise.all([loadRepoInfo(), loadBranches()])
  }
}

function renameDlg(row: GitBranchItem) {
  renameFrom.value = row.name
  renameTo.value = ''
  renameDlgShow.value = true
}
async function doRenameBranch() {
  const to = renameTo.value.trim()
  if (!to) return
  const res = await withBusy(() =>
    gitBranch(cwd.value, 'rename', renameFrom.value, { new_name: to }),
  )
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    renameDlgShow.value = false
    await Promise.all([loadRepoInfo(), loadBranches()])
  }
}

async function deleteBranch(row: GitBranchItem) {
  try {
    await ElMessageBox.confirm(t('gitRepo.deleteConfirm', { name: row.name }), {
      type: 'warning',
    })
  } catch {
    return
  }
  const res = await withBusy(() => gitBranch(cwd.value, 'delete', row.name))
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    await loadBranches()
  }
}

function stashIndex(item: GitStashItem): number {
  const m = /\{(\d+)\}/.exec(item.ref)
  return m ? Number(m[1]) : 0
}

async function stashSave() {
  const res = await withBusy(() =>
    gitStashOp(cwd.value, 'save', stashMsg.value ? { message: stashMsg.value } : undefined),
  )
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    stashMsg.value = ''
    await Promise.all([loadStash(), loadStatus(), loadRepoInfo()])
  }
}

async function stashOp(op: 'pop' | 'apply' | 'drop', item: GitStashItem) {
  if (op === 'drop') {
    try {
      await ElMessageBox.confirm(t('gitRepo.dropConfirm', { ref: item.ref }), { type: 'warning' })
    } catch {
      return
    }
  }
  const res = await withBusy(() => gitStashOp(cwd.value, op, { index: stashIndex(item) }))
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    await Promise.all([loadStash(), loadStatus()])
  }
}

/** 状态标签：porcelain 状态码 → 本地化文案（暂存区 + 工作区两段，混合时拼接） */
function baseStCode(row: GitStatusItem): string {
  if (row.untracked) return t('gitRepo.untracked')
  const i = row.index.trim()
  const w = row.worktree.trim()
  const parts: string[] = []
  if (i)
    parts.push(
      i === 'A'
        ? t('gitRepo.stAdded')
        : i === 'R'
          ? t('gitRepo.stRenamed')
          : i === 'C'
            ? t('gitRepo.stCopied')
            : i === 'D'
              ? t('gitRepo.stDeleted')
              : t('gitRepo.staged'),
    )
  if (w) parts.push(w === 'D' ? t('gitRepo.stDeleted') : t('gitRepo.stModified'))
  return [...new Set(parts)].join('+') || '·'
}
function stCode(row: GitStatusItem): string {
  if (!row.submodule) return baseStCode(row)
  // 子模块：区分「仅内部改动（父仓库无可提交内容）」与「指针已变化」
  return row.subDirtyOnly ? t('gitRepo.subDirty') : `${t('gitRepo.submodule')}·${baseStCode(row)}`
}
function stType(row: GitStatusItem): 'success' | 'warning' | 'danger' | 'info' {
  if (row.subDirtyOnly) return 'info'
  if (row.untracked || row.index.includes('A') || row.index.includes('R')) return 'success'
  const code = row.index + row.worktree
  if (code.includes('D')) return 'danger'
  if (code.includes('M')) return 'warning'
  return 'info'
}

// ── 设置 tab：远程与密钥操作（成功后刷新概览即带回最新绑定）──

async function loadKeys() {
  try {
    const res = await getUserSshKeys()
    sshKeys.value = res.data?.items || []
  } catch {
    sshKeys.value = []
  }
}

function openAddRemote() {
  remoteEdit.value = false
  remoteName.value = ''
  remoteUrl.value = ''
  remoteKey.value = ''
  remoteDlg.value = true
}

function openEditUrl(row: GitRemoteItem) {
  remoteEdit.value = true
  remoteName.value = row.name
  remoteUrl.value = row.url
  remoteDlg.value = true
}

async function saveRemote() {
  const name = remoteName.value.trim()
  const url = remoteUrl.value.trim()
  if (!name || !url) {
    ElMessage.warning(t('gitRepo.remoteNeed'))
    return
  }
  const res = await withBusy(() =>
    remoteEdit.value
      ? gitRemote(cwd.value, 'set_url', { name, url })
      : gitRemote(cwd.value, 'add', { name, url, ssh_key: remoteKey.value || undefined }),
  )
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    remoteDlg.value = false
    await loadRepoInfo()
  }
}

async function removeRemote(name: string) {
  try {
    await ElMessageBox.confirm(t('gitRepo.removeRemoteConfirm', { name }), { type: 'warning' })
  } catch {
    return
  }
  const res = await withBusy(() => gitRemote(cwd.value, 'remove', { name }))
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    await loadRepoInfo()
  }
}

/** 单远程密钥绑定；空 = 清除（回落仓库默认） */
async function setRemoteKey(name: string, key: string) {
  const res = await withBusy(() => gitRemote(cwd.value, 'set_key', { name, ssh_key: key }))
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    await loadRepoInfo()
  }
}

/** 仓库默认密钥；空 = 系统默认 SSH 身份 */
async function setDefaultKey(key: string) {
  const res = await withBusy(() => gitRemote(cwd.value, 'set_key', { ssh_key: key }))
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    await loadRepoInfo()
  }
}

/** 提交签名：空 = 关闭；default = 系统默认密钥；否则 zap_<name> */
async function setSign(key: string) {
  const res = await withBusy(() => gitRemote(cwd.value, 'set_sign', { ssh_key: key }))
  if (res) {
    ElMessage.success(t('gitRepo.opOk'))
    await loadRepoInfo()
  }
}

// ── 提交身份：全局 config vs 仓库本地 config（user.name / user.email）──
const idMode = ref<'global' | 'local'>('global')
/** 本地配置草稿（local 模式下的可编辑值） */
const idDraft = ref({ name: '', email: '' })
/** 有未保存编辑时不被服务端刷新覆盖 */
const idDirty = ref(false)
const idName = computed(() =>
  idMode.value === 'local' ? idDraft.value.name : (repo.value?.identity?.global.name ?? ''),
)
const idEmail = computed(() =>
  idMode.value === 'local' ? idDraft.value.email : (repo.value?.identity?.global.email ?? ''),
)
watch(
  () => repo.value?.identity,
  (v) => {
    if (!v || idDirty.value) return
    const useLocal = !!(v.local.name || v.local.email)
    idMode.value = useLocal ? 'local' : 'global'
    idDraft.value = {
      name: v.local.name || v.global.name,
      email: v.local.email || v.global.email,
    }
  },
  { immediate: true, deep: true },
)
function onIdModeChange(m: 'global' | 'local') {
  idMode.value = m
  idDirty.value = true
}
function onIdName(v: string) {
  idDraft.value.name = v
  idDirty.value = true
}
function onIdEmail(v: string) {
  idDraft.value.email = v
  idDirty.value = true
}
async function saveIdentity() {
  const local = idMode.value === 'local'
  if (local && (!idDraft.value.name.trim() || !idDraft.value.email.trim())) {
    ElMessage.warning(t('gitRepo.identityNeed'))
    return
  }
  const res = await withBusy(() =>
    gitRemote(cwd.value, 'set_identity', {
      name: idDraft.value.name.trim(),
      email: idDraft.value.email.trim(),
      local,
    }),
  )
  if (res) {
    idDirty.value = false
    ElMessage.success(t('gitRepo.opOk'))
    await loadRepoInfo()
  }
}

onMounted(() => {
  loadRecents()
  void loadKeys()
  if (props.initialCwd) void openRepo(props.initialCwd, true)
})
</script>

<style scoped>
.git-repo-panel {
  min-height: 200px;
}
.set-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.set-card {
  margin-top: 12px;
}
.set-tip {
  font-size: 12px;
  color: var(--el-text-color-secondary);
  line-height: 1.6;
  margin-top: 4px;
}
.open-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin-bottom: 12px;
}
.recents {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.recents-label {
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.recent-tag {
  cursor: pointer;
}
.ov-card {
  margin-bottom: 12px;
}
.ov-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  margin-bottom: 10px;
}
.ov-path {
  display: flex;
  align-items: center;
  gap: 6px;
  font-weight: 600;
}
.path-text {
  font-family: var(--el-font-family-mono, monospace);
}
.ov-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.bar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin-bottom: 10px;
}
.bar.center {
  justify-content: center;
}
.spacer {
  flex: 1;
}
.diff-wrap {
  max-height: 62vh;
  overflow: auto;
}
.diff-file {
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 6px;
  overflow: hidden;
  margin-bottom: 10px;
}
.diff-file:last-child {
  margin-bottom: 0;
}
.diff-file-head {
  padding: 6px 10px;
  font-size: 12px;
  font-weight: 600;
  font-family: var(--el-font-family-mono, monospace);
  color: var(--el-text-color-primary);
  background: var(--el-fill-color-light);
  border-bottom: 1px solid var(--el-border-color-lighter);
  word-break: break-all;
}
.diff-pre {
  margin: 0;
  padding: 6px 0;
  font-size: 12px;
  line-height: 1.6;
  font-family: var(--el-font-family-mono, monospace);
  background: var(--el-fill-color-blank);
}
.diff-pre span {
  display: block;
  padding: 0 10px;
  white-space: pre-wrap;
  word-break: break-all;
}
.d-add {
  color: #1a7f37;
  background: rgba(46, 160, 67, 0.12);
}
.d-del {
  color: #cf222e;
  background: rgba(248, 81, 73, 0.12);
}
.d-hunk {
  color: #8250df;
  background: var(--el-fill-color-light);
}
.d-file,
.d-meta {
  color: var(--el-text-color-secondary);
  font-weight: 600;
}
.d-ctx {
  color: var(--el-text-color-regular);
}
.diff-empty {
  color: var(--el-text-color-placeholder);
  font-size: 13px;
  text-align: center;
  padding: 40px 0;
}
.log-line {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.log-hash {
  font-family: var(--el-font-family-mono, monospace);
  color: var(--el-color-primary);
  font-size: 12px;
}
.log-msg {
  font-weight: 500;
}
.log-author {
  font-size: 12px;
  color: var(--el-text-color-secondary);
  margin: 2px 0;
}
.log-ops {
  margin-top: 2px;
}
.cur-branch {
  font-weight: 600;
}
</style>
