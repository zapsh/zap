<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <el-dialog
    v-model="visible"
    :title="editing ? t('site.appWizardTitleEdit') : t('site.appWizardTitle')"
    width="780px"
    :close-on-click-modal="false"
    @closed="onClosed"
  >
    <el-steps :active="step" finish-status="success" simple class="wz-steps">
      <el-step v-for="(title, i) in stepTitles" :key="title" :title="title" @click="gotoStep(i)" />
    </el-steps>

    <!-- ── 1. 运行时 ───────────────────────────────── -->
    <el-form v-show="step === 0" label-width="120px">
      <el-form-item :label="t('site.appTarget')">
        <el-radio-group v-model="form.target" :disabled="editing">
          <el-radio value="site">{{ t('site.appTargetSite') }}</el-radio>
          <el-radio value="domain">{{ t('site.appTargetDomain') }}</el-radio>
        </el-radio-group>
      </el-form-item>
      <el-form-item v-if="form.target === 'site'" :label="t('site.appPickSite')" required>
        <el-select
          v-model="siteIdModel"
          filterable
          style="width: 100%"
          :placeholder="sites.length ? t('site.appPickSitePh') : t('site.appNoSite')"
        >
          <el-option v-for="s in sites" :key="s.id" :value="s.id" :label="s.name" />
        </el-select>
        <div v-if="!sites.length" class="wz-tip">{{ t('site.appNoSiteTip') }}</div>
      </el-form-item>
      <template v-else>
        <el-form-item :label="t('site.appDomain')" required>
          <el-input v-model="form.domain" placeholder="app.example.com" style="width: 100%" />
          <div class="wz-tip">{{ t('site.appDomainHint') }}</div>
        </el-form-item>
      </template>
      <el-form-item :label="t('site.appMount')">
        <div class="mount-row">
          <el-select v-model="form.match_mode" class="mount-mode">
            <el-option value="" label="/path" />
            <el-option value="exact" label="= /path" />
            <el-option value="prefer" label="^~ /path" />
          </el-select>
          <el-input v-model="form.mount_path" placeholder="/" class="mount-path" />
        </div>
        <div v-if="mountHasPrefix && !meta.isStatic" class="mount-switch">
          <el-switch v-model="form.strip_prefix" size="small" />
          <span>{{ t('site.appStripPrefix') }}</span>
          <el-tooltip :content="t('site.locStripPrefixTip')" placement="top">
            <span class="mount-switch-hint">?</span>
          </el-tooltip>
        </div>
        <div class="wz-tip">
          {{ meta.isStatic ? t('site.appMountStaticTip') : t('site.appMountTip') }}
        </div>
      </el-form-item>
      <el-form-item :label="t('site.appName')" required>
        <el-input v-model="form.name" :placeholder="t('site.appNamePh')" style="width: 100%" />
        <div class="wz-tip">{{ t('site.appNameTip') }}</div>
        <div v-if="!isAdmin" class="wz-tip">
          {{ t('site.appNamePrefixHint', { prefix: namePreviewPrefix }) }}
        </div>
      </el-form-item>
      <el-form-item :label="t('site.appType')" required>
        <!-- 选型卡片：光看名字判断不了「我的应用该选哪个」，每个类型带一行「怎么跑起来」 -->
        <div class="wz-types">
          <div
            v-for="opt in typeOptions"
            :key="opt.value"
            class="wz-type"
            :class="{ 'is-active': form.app_type === opt.value }"
            @click="form.app_type = opt.value"
          >
            <el-radio :model-value="form.app_type" :value="opt.value">
              {{ opt.label ?? t(opt.labelKey || '') }}
            </el-radio>
            <div class="wz-type-desc">{{ t(opt.descKey) }}</div>
          </div>
        </div>
      </el-form-item>
      <el-form-item v-if="meta.versioned" :label="t('site.appVersion')">
        <el-select v-model="form.runtime_version" style="width: 260px">
          <el-option value="" :label="t('site.appVersionDefault')" />
          <el-option v-for="v in versions" :key="v" :value="v" :label="versionLabel(v)" />
        </el-select>
        <span v-if="!versions.length" class="wz-tip-inline">{{ t('site.appVersionNone') }}</span>
      </el-form-item>
    </el-form>

    <!-- ── 2. 代码 ─────────────────────────────────── -->
    <el-form v-show="step === 1" label-width="120px">
      <el-form-item :label="t('site.appWorkdir')" required>
        <div class="wz-row">
          <el-input v-model="form.workdir" :placeholder="t('site.appWorkdirPh')" />
          <el-button :icon="Folder" @click="dirVisible = true">{{ t('site.appPickDir') }}</el-button>
        </div>
        <div class="wz-tip">{{ t('site.appWorkdirTip') }}</div>
        <!-- 站点根目录一般已经有文件，直接当 Git 工作目录必然失败，先把话说在前面 -->
        <div v-if="form.use_git" class="wz-tip">{{ t('site.appWorkdirGitTip') }}</div>
      </el-form-item>
      <el-form-item :label="t('site.appUseGit')">
        <el-switch v-model="form.use_git" />
        <span class="wz-tip-inline">{{ t('site.appUseGitHint') }}</span>
      </el-form-item>
      <template v-if="form.use_git">
        <el-form-item :label="t('site.appRepoUrl')" required>
          <el-input v-model="form.repo_url" placeholder="https://github.com/user/repo.git" style="width: 100%" />
          <div class="wz-tip">{{ t('site.appRepoUrlHint') }}</div>
        </el-form-item>
        <el-form-item :label="t('site.appBranch')">
          <el-input v-model="form.branch" :placeholder="t('site.appBranchPh')" style="width: 100%" />
        </el-form-item>
        <el-form-item :label="t('site.appGitSubdir')">
          <el-input v-model="form.git_subdir" :placeholder="t('site.appGitSubdirPh')" style="width: 100%" />
        </el-form-item>
        <el-form-item v-if="meta.isStatic" :label="t('site.appBuildOutput')">
          <el-input v-model="form.build_output" :placeholder="t('site.appBuildOutputPh')" style="width: 100%" />
          <div class="wz-tip">{{ t('site.appBuildOutputHint') }}</div>
        </el-form-item>
        <el-form-item :label="t('site.appGitDepth')">
          <el-input-number v-model="form.git_depth" :min="0" :max="50" style="width: 130px" />
          <span class="wz-tip-inline">{{ t('site.appGitDepthHint') }}</span>
        </el-form-item>
      </template>
      <el-form-item v-if="meta.needsEntry" :label="t('site.appEntry')">
        <el-input v-model="form.entry" :placeholder="meta.entryPh" style="width: 100%" />
        <div class="wz-tip">{{ t('site.appEntryHint') }}</div>
      </el-form-item>
      <el-form-item v-if="meta.needsVenv" :label="t('site.appCreateVenv')">
        <el-switch v-model="form.create_venv" />
        <span class="wz-tip-inline">{{ t('site.appCreateVenvHint') }}</span>
      </el-form-item>
      <el-form-item v-if="meta.hasDeps" :label="t('site.appInstallDeps')">
        <el-switch v-model="form.install_deps" />
        <span class="wz-tip-inline">{{ t('site.appInstallDepsTip') }}</span>
      </el-form-item>
      <!-- 探测只能覆盖「仓库里写了什么」，覆盖不了「这台机器上装了什么」和 monorepo 这类结构差异，
           所以留一条自定义命令：填了就直接照办，不用再等面板加规则 -->
      <el-form-item v-if="meta.hasDeps" :label="t('site.appDepsCmd')">
        <el-input v-model="form.deps_cmd" :placeholder="meta.depsPh" style="width: 100%" />
        <div class="wz-tip">{{ t('site.appDepsCmdHint') }}</div>
      </el-form-item>
    </el-form>

    <!-- ── 3. 运行 ─────────────────────────────────── -->
    <el-form v-show="step === 2" label-width="120px">
      <el-form-item :label="t('site.appBuildCmd')">
        <el-input v-model="form.build_cmd" :placeholder="meta.buildPh" style="width: 100%" />
        <div class="wz-tip">{{ t('site.appBuildCmdHint') }}</div>
      </el-form-item>
      <el-form-item
        v-if="!meta.isStatic"
        :label="t('site.appStartCmd')"
        :required="meta.needsCommand"
      >
        <el-input
          v-model="form.command"
          :placeholder="meta.commandPh || t('site.appStartCmdPh')"
          style="width: 100%"
        />
        <div class="wz-tip">
          {{ meta.needsCommand ? t('site.appStartCmdRequiredTip') : t('site.appStartCmdHint') }}
        </div>
      </el-form-item>
      <el-form-item v-if="!meta.isStatic" :label="t('site.appPort')">
        <div class="wz-row">
          <el-switch v-model="form.auto_port" :active-text="t('site.appAutoPort')" />
          <el-input-number
            v-if="!form.auto_port"
            v-model="form.port"
            :min="0"
            :max="65535"
            :disabled="form.auto_port"
          />
        </div>
        <div class="wz-tip">
          {{ portRangeText || t('site.appPortEnv') }}
        </div>
      </el-form-item>
      <el-form-item :label="t('site.appEnvVars')">
        <el-input
          v-model="form.env"
          type="textarea"
          :rows="5"
          placeholder="DEBUG=false&#10;DATABASE_URL=sqlite:///app.db"
        />
        <div class="wz-tip">
          {{ meta.isStatic ? t('site.appEnvVarsStaticHint') : t('site.appEnvVarsHint') }}
        </div>
      </el-form-item>
      <!-- 静态站点没有常驻进程（产物由 nginx 直接发文件），自启开关无从谈起 -->
      <el-form-item v-if="!meta.isStatic" :label="t('site.appAutostart')">
        <el-switch v-model="form.autostart" />
      </el-form-item>
    </el-form>

    <!-- ── 4. 访问与确认 ───────────────────────────── -->
    <div v-show="step === 3" class="wz-summary">
      <el-descriptions :column="1" border size="small">
        <el-descriptions-item :label="t('site.appName')">{{ form.name }}</el-descriptions-item>
        <el-descriptions-item :label="t('site.appType')">
          {{ appTypeLabel(form.app_type, t) }}
          <span v-if="form.runtime_version"> · {{ versionLabel(form.runtime_version) }}</span>
        </el-descriptions-item>
        <el-descriptions-item :label="t('site.appWorkdir')">{{ form.workdir }}</el-descriptions-item>
        <el-descriptions-item v-if="meta.needsEntry" :label="t('site.appEntry')">
          {{ form.entry || '-' }}
        </el-descriptions-item>
        <el-descriptions-item v-if="form.use_git && form.repo_url" :label="t('site.appRepoUrl')">
          {{ form.repo_url }}
          <span v-if="form.branch" class="wz-dim">@{{ form.branch }}</span>
        </el-descriptions-item>
        <el-descriptions-item :label="t('site.appTarget')">
          <span v-if="form.target === 'site'">
            {{ siteNameOf(form.site_id) }}
          </span>
          <span v-else>
            {{ form.domain }} <span class="wz-dim">（{{ t('site.appDomainHintShort') }}）</span>
          </span>
        </el-descriptions-item>
        <el-descriptions-item :label="t('site.appMount')">
          {{ (form.mount_path.trim() || '/') || '/' }}
          <span v-if="form.target === 'site' && (form.mount_path.trim() || '/') !== '/'">
            {{ meta.isStatic ? t('site.appMountStaticAt') : t('site.appMountAt') }}
          </span>
        </el-descriptions-item>
        <el-descriptions-item v-if="!meta.isStatic" :label="t('site.appPort')">
          {{ form.auto_port ? t('site.appAutoPort') : form.port || '-' }}
        </el-descriptions-item>
        <el-descriptions-item v-if="form.deps_cmd.trim()" :label="t('site.appDepsCmd')">
          {{ form.deps_cmd.trim() }}
        </el-descriptions-item>
        <el-descriptions-item v-if="form.build_cmd" :label="t('site.appBuildCmd')">
          {{ form.build_cmd }}
        </el-descriptions-item>
        <el-descriptions-item v-if="form.command" :label="t('site.appStartCmd')">
          {{ form.command }}
        </el-descriptions-item>
      </el-descriptions>
      <!-- 点「部署」前说清会依次做什么：通用型不装依赖、静态型不起进程，都是容易踩空的地方 -->
      <div class="wz-note">{{ t('site.appPlan', { plan: deployPlan }) }}</div>
      <div class="wz-note">{{ t('site.appRunAsHint') }}</div>
    </div>

    <template #footer>
      <el-button @click="visible = false">{{ t('common.cancel') }}</el-button>
      <el-button v-if="step > 0" @click="step -= 1">{{ t('site.wizardPrev') }}</el-button>
      <el-button v-if="step < 3" type="primary" @click="next">{{ t('site.wizardNext') }}</el-button>
      <el-button v-else type="primary" :loading="saving" @click="submit">
        {{ t('site.appDeploy') }}
      </el-button>
    </template>

    <!-- 部署是后台长任务：提交后在此实时查看 git 拉取 / 安装 / 构建进度 -->
    <AppStoreLogDrawer ref="logDrawer" :simple="true" :stoppable="true" />
  </el-dialog>

  <!-- 项目目录：复用全局目录选择组件 -->
  <DirPicker
    v-model="dirVisible"
    :title="t('site.appPickDir')"
    :start-path="dirStartPath"
    :owner-id="dirOwnerId"
    :require-empty="form.use_git"
    @confirm="onDirPick"
  />
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ElMessage } from 'element-plus'
import { Folder } from '@/icons'
import { http } from '@/utils/request'
import DirPicker from '@/components/DirPicker.vue'
import AppStoreLogDrawer from '@/components/AppStoreLogDrawer.vue'
import { deploySiteApp, getAppRuntimes } from '@/api/site'
import { appTypeLabel, appTypeMeta, appTypeOptions } from '@/utils/appTypeMeta'

const props = defineProps<{
  modelValue: boolean
  /** 从站点进入时预填；0 = 由向导自己决定（选站点或填域名） */
  siteId?: number
  /** 编辑（重新部署）已有应用时的预填数据 */
  initial?: Record<string, unknown> | null
  /** 当前操作者是否 admin（admin 部署的应用名不带用户名前缀） */
  isAdmin?: boolean
}>()
const emit = defineEmits<{
  (e: 'update:modelValue', v: boolean): void
  (e: 'done'): void
}>()

const { t } = useI18n()

interface SiteOption {
  id: number
  name: string
  /** 站点归属的 unix 用户名：非 admin 部署时用它做应用名前缀 */
  owner?: string
  /** 站点归属用户 id：目录选择器据此浏览 / 建到他的家目录 */
  userId?: number
  /** 站点文档根目录：选已有站点时自动作为项目目录（workdir）默认值 */
  web_root?: string
}

const visible = computed({
  get: () => props.modelValue,
  set: (v) => emit('update:modelValue', v),
})

const step = ref(0)
const saving = ref(false)
const logDrawer = ref<InstanceType<typeof AppStoreLogDrawer> | null>(null)
const dirVisible = ref(false)
const sites = ref<SiteOption[]>([])

/** 没有可选站点时不回显 0（el-select 会把无匹配的 modelValue 原样显示出来） */
const siteIdModel = computed({
  get: () => (sites.value.length ? form.value.site_id || null : null),
  set: (v: number | null) => {
    form.value.site_id = v ?? 0
  },
})
/** 探测结果：`types` 是套餐允许的类型清单，版本数组按描述表的 `runtimeKey` 取 */
const runtimes = ref<{
  python: string[]
  nodejs: string[]
  types: string[]
  port_min: number
  port_max: number
}>({
  python: [],
  nodejs: [],
  types: [],
  port_min: 0,
  port_max: 0,
})

const form = ref({
  target: 'site' as 'site' | 'domain',
  site_id: 0,
  domain: '',
  /** 站点上用哪个前缀反代这个应用，默认 / */
  mount_path: '/',
  match_mode: '',
  /** 剥掉挂载前缀再转发：挂 /njs 时后端只监听 / 也能正常访问 */
  strip_prefix: false,
  name: '',
  app_type: 'python',
  runtime_version: '',
  workdir: '',
  entry: '',
  create_venv: true,
  install_deps: true,
  /** 自定义依赖安装命令：空 = 执行端按 packageManager / 锁文件探测 */
  deps_cmd: '',
  build_cmd: '',
  command: '',
  auto_port: true,
  port: 0,
  env: '',
  autostart: true,
  // git 部署（公开仓库）
  use_git: false,
  repo_url: '',
  branch: '',
  git_subdir: '',
  build_output: '',
  git_depth: 0,
})

/** 当前选中站点的文档根目录（选「已有站点」时用于自动回填项目目录） */
const selectedSiteWebRoot = computed(() => {
  const s = sites.value.find((x) => x.id === form.value.site_id)
  return s?.web_root || ''
})
/**
 * 目录选择器的起始路径：优先用已填的项目目录，其次选中的站点文档根，
 * 都为空时留空——DirPicker 会落回当前用户家目录（home）。
 */
const dirStartPath = computed(() => form.value.workdir.trim() || selectedSiteWebRoot.value || '')
/**
 * 目录选择器的归属用户：选已有站点时用该站点的归属用户，于是管理员 / 经销商
 * 给客户部署时，浏览与新建都落在客户的家目录里（否则起始路径一进对方 home 就被沙箱拒掉）。
 * 填新域名（站点还没建、归属未定）时留空，落回当前账号自己的家目录。
 */
const dirOwnerId = computed(() => {
  const s = sites.value.find((x) => x.id === form.value.site_id)
  return s?.userId ? s.userId : null
})

/**
 * 选「已有站点」时自动把项目目录（workdir）设为该站点的文档根，省去手动挑目录。
 * 编辑模式保留已回填的 workdir；非 site 目标（新建反代站点）不自动设置。
 */
function applySiteWorkdir() {
  if (props.initial) return
  if (form.value.target !== 'site' || !form.value.site_id) return
  const s = sites.value.find((x) => x.id === form.value.site_id)
  if (s?.web_root) form.value.workdir = s.web_root
}
watch(() => form.value.site_id, applySiteWorkdir)
watch(() => form.value.target, applySiteWorkdir)

const editing = computed(() => !!props.initial)
// admin 部署不加前缀；其余角色后端会自动补「站点归属用户-」前缀（预览用）
const isAdmin = computed(() => !!(props as any)?.isAdmin)
const namePreviewPrefix = computed(() => {
  const s = sites.value.find((x) => x.id === form.value.site_id)
  return s?.owner ? `${s.owner}-` : 'user-'
})
/** 当前类型的差异全从描述表拿：模板只认 meta，组件本身不认具体类型 */
const meta = computed(() => appTypeMeta(form.value.app_type))
const typeOptions = computed(() => appTypeOptions(runtimes.value.types))

const versions = computed(() => {
  const key = meta.value.runtimeKey
  if (!key) return []
  return (runtimes.value as unknown as Record<string, string[]>)[key] || []
})

const portRangeText = computed(() => {
  const { port_min: lo, port_max: hi } = runtimes.value
  if (lo > 0 && hi > 0) {
    return `${t('site.appPortRangeHint', { min: lo, max: hi })} · ${t('site.appPortEnv')}`
  }
  return ''
})

function versionLabel(v: string) {
  const prefix = meta.value.versionPrefix
  return prefix ? `${prefix} ${v}` : v
}

/** 步骤标题：模板按这个循环，步骤条可点回退也用它的下标 */
const stepTitles = computed(() => [
  t('site.stepRuntime'),
  t('site.stepCode'),
  // 静态型这一步没有「运行」可言：只有构建命令和产物目录
  meta.value.isStatic ? t('site.stepBuild') : t('site.stepRun'),
  t('site.stepAccess'),
])

/** 步骤条只许往回跳：往前跳会绕过「下一步」的必填校验 */
function gotoStep(i: number) {
  if (i < step.value) step.value = i
}

/** 确认页的执行计划：会不会装依赖、会不会构建，点「部署」前就该看见，而不是在部署日志里才发现没跑 */
const deployPlan = computed(() => {
  const steps: string[] = []
  if (form.value.use_git) steps.push(t('site.planGit'))
  if (meta.value.hasDeps && (form.value.install_deps || form.value.deps_cmd.trim())) {
    steps.push(form.value.deps_cmd.trim() ? t('site.planDepsCustom') : t('site.planDeps'))
  }
  if (form.value.build_cmd.trim()) steps.push(t('site.planBuild'))
  steps.push(meta.value.isStatic ? t('site.planStatic') : t('site.planStart'))
  return steps.join(' → ')
})

function siteNameOf(id: number) {
  return sites.value.find((s) => s.id === id)?.name || `#${id}`
}
function onDirPick(p: string) {
  form.value.workdir = p
  dirVisible.value = false
}

async function loadMeta() {
  try {
    const res = await http.get<{ code: number; data: { rows: any[] } }>('/site/list')
    sites.value = (res.data?.rows || []).map((r) => ({
      id: r.id,
      name: r.name,
      owner: r.owner_username || '',
      userId: Number(r.user_id) || 0,
      web_root: r.web_root || '',
    }))
  } catch {
    sites.value = []
  }
  try {
    const res = await getAppRuntimes()
    const d = (res as any)?.data || {}
    runtimes.value = {
      python: d.python || [],
      nodejs: d.nodejs || [],
      types: d.types || [],
      port_min: d.port_min || 0,
      port_max: d.port_max || 0,
    }
    // 套餐限制了类型时，落到第一个允许的类型
    if (runtimes.value.types.length && !runtimes.value.types.includes(form.value.app_type)) {
      form.value.app_type = runtimes.value.types[0]
    }
  } catch {
    /* 探测失败就退回描述表里的全部类型 */
  }
}

function next() {
  if (step.value === 0) {
    if (!form.value.name.trim()) {
      ElMessage.warning(t('site.appNameRequired'))
      return
    }
    if (form.value.target === 'site' && !form.value.site_id) {
      ElMessage.warning(t('site.appPickSite'))
      return
    }
    if (form.value.target === 'domain' && !form.value.domain.trim()) {
      ElMessage.warning(t('site.appDomainRequired'))
      return
    }
  }
  if (step.value === 1) {
    if (!form.value.workdir.trim() && !form.value.use_git) {
      ElMessage.warning(t('site.appWorkdirRequired'))
      return
    }
    // 勾了 Git 却没填仓库地址，要等到后端报错才知道，中间还白跑一次目录校验
    if (form.value.use_git && !form.value.repo_url.trim()) {
      ElMessage.warning(t('site.appRepoUrlRequired'))
      return
    }
  }
  if (step.value === 2) {
    // 通用型的启动命令后端也是必填，在这里拦住比让它跑完 clone / 装依赖再失败省得多
    if (meta.value.needsCommand && !form.value.command.trim()) {
      ElMessage.warning(t('site.appCommandRequired'))
      return
    }
    const { port_min: lo, port_max: hi } = runtimes.value
    if (
      !meta.value.isStatic &&
      !form.value.auto_port &&
      lo > 0 &&
      hi > 0 &&
      (form.value.port < lo || form.value.port > hi)
    ) {
      ElMessage.warning(t('site.appPortOutOfRange', { min: lo, max: hi }))
      return
    }
  }
  step.value += 1
}

async function submit() {
  saving.value = true
  try {
    const res = await deploySiteApp({
      site_id: form.value.target === 'site' ? form.value.site_id : 0,
      name: form.value.name.trim(),
      app_type: form.value.app_type,
      runtime_version: form.value.runtime_version,
      build_cmd: form.value.build_cmd.trim(),
      create_venv: form.value.create_venv,
      workdir: form.value.workdir.trim(),
      // 当前类型用不上入口就别把「切类型前的残留值」带过去：通用型拿 entry 兜底启动命令，
      // 带个旧入口进去，用户只填了启动命令也会看到一条莫名其妙的相对路径生效
      entry: meta.value.needsEntry ? form.value.entry.trim() : '',
      command: form.value.command.trim(),
      // 静态型没有反代目标，端口纯属占位：别让它在套餐端口段里白占一个空闲端口
      port: meta.value.isStatic || form.value.auto_port ? 0 : form.value.port,
      auto_port: !meta.value.isStatic && form.value.auto_port,
      env: form.value.env,
      // 静态型不起 systemd 服务，存成自启只会让列表里的状态看着像坏了
      autostart: meta.value.isStatic ? false : form.value.autostart,
      // 填了自定义依赖命令就等于要装依赖：别让「开关没拨」把用户写的命令静默吞掉。
      // 类型切换后的残留值也别带过去：通用型不装依赖，构建命令已经覆盖了这件事
      install_deps: meta.value.hasDeps && (form.value.install_deps || !!form.value.deps_cmd.trim()),
      deps_cmd: meta.value.hasDeps ? form.value.deps_cmd.trim() : '',
      domain: form.value.target === 'domain' ? form.value.domain.trim() : '',
      mount_path: form.value.mount_path.trim() || '/',
      match_mode: form.value.match_mode,
      strip_prefix: form.value.strip_prefix,
      repo_url: form.value.use_git ? form.value.repo_url.trim() : '',
      branch: form.value.use_git ? form.value.branch.trim() : '',
      git_subdir: form.value.use_git ? form.value.git_subdir.trim() : '',
      git_depth: form.value.use_git ? form.value.git_depth : 0,
      build_output: meta.value.isStatic ? form.value.build_output.trim() : '',
    })
    const d = (res as any)?.data
    // 部署会改站点配置（自动挂载反代 + 同步）：通知站点面板刷新
    window.dispatchEvent(new CustomEvent('zap:sites-changed'))
    // 部署是后台长任务：关闭向导并打开任务日志抽屉，实时查看 git 拉取 / 安装 / 构建进度
    const taskId = d?.task_id
    if (taskId) {
      ElMessage.success(t('site.appDeployStarted'))
      visible.value = false
      emit('done')
      logDrawer.value?.openDrawer(
        taskId,
        t('site.appDeployTaskTitle', { name: form.value.name }),
      )
      return
    }
    ElMessage.success(
      d?.name ? t('site.appDeployOk', { name: d.name }) : t('site.appDeploySubmitted'),
    )
    if (d?.mounted) {
      ElMessage.info(t('site.appMounted', { path: d.mounted, port: d.port }))
    } else if (d?.synced === false) {
      ElMessage.warning(t('site.appSyncFailed'))
    }
    visible.value = false
    emit('done')
  } catch (e: any) {
    // 后端带原因（端口被占、venv 创建失败…）就显示原因，别只弹一句「系统错误」
    ElMessage.error(e?.message || t('site.appDeployFailed'))
  } finally {
    saving.value = false
  }
}

function onClosed() {
  step.value = 0
}

// 有挂载前缀（非 `/`）时才显示「剥离前缀」开关
const mountHasPrefix = computed(() => {
  const p = form.value.mount_path.trim() || '/'
  return p !== '/'
})

// 挂载点从 `/` 改成子路径时默认勾上（用户手动改过之后不再自动动它）
watch(
  () => form.value.mount_path,
  (v, old) => {
    const cur = (v || '').trim() || '/'
    const prev = (old || '').trim() || '/'
    if (cur !== '/' && prev === '/') form.value.strip_prefix = true
    if (cur === '/') form.value.strip_prefix = false
  },
)

watch(visible, (v) => {
  if (!v) return
  loadMeta().then(() => {
    // 打开时按入口预填
    if (props.siteId) {
      form.value.target = 'site'
      form.value.site_id = props.siteId
      const s = sites.value.find((x) => x.id === props.siteId)
      if (s && !form.value.workdir) form.value.workdir = ''
    } else if (!props.initial) {
      // 独立部署：默认落在第一个站点上，用户可切到「新建反代站点」
      if (!form.value.site_id && sites.value.length) form.value.site_id = sites.value[0].id
    }
    if (props.initial) {
      const i = props.initial as any
      form.value.target = i.site_id ? 'site' : 'domain'
      form.value.site_id = i.site_id || 0
      form.value.domain = i.domain || ''
      form.value.name = i.name || ''
      form.value.app_type = i.app_type || 'python'
      form.value.runtime_version = i.runtime_version || ''
      form.value.mount_path = i.mount_path || '/'
      form.value.match_mode = i.match_mode || ''
      form.value.strip_prefix =
        i.strip_prefix ?? (form.value.mount_path.trim() || '/') !== '/'
      form.value.workdir = i.workdir || ''
      form.value.entry = i.entry || ''
      form.value.build_cmd = i.build_cmd || ''
      form.value.command = i.command || ''
      form.value.port = i.port || 0
      form.value.auto_port = false
      form.value.env = i.env || ''
      form.value.create_venv = i.create_venv !== false
      form.value.install_deps = i.install_deps !== false
      form.value.deps_cmd = i.deps_cmd || ''
      // git 部署元数据回显
      form.value.repo_url = i.repo_url || ''
      form.value.branch = i.branch || ''
      form.value.git_subdir = i.git_subdir || ''
      form.value.build_output = i.build_output || ''
      form.value.git_depth = i.git_depth || 0
      form.value.use_git = !!(i.repo_url || i.use_git)
    }
  })
})
</script>

<style scoped>
.wz-steps {
  margin-bottom: 20px;
}
.wz-row {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
}
.wz-tip {
  margin-top: 4px;
  font-size: 12px;
  line-height: 1.5;
  color: var(--el-text-color-secondary);
}
.wz-tip-inline {
  margin-left: 8px;
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.wz-summary {
  padding: 2px 4px;
}
.wz-note {
  margin-top: 12px;
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.wz-dim {
  color: var(--el-text-color-secondary);
}

.mount-row {
  display: flex;
  gap: 8px;
  width: 100%;
}

.mount-mode {
  width: 110px;
}

.mount-path {
  flex: 1;
}

.mount-switch {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 6px;
  font-size: 12px;
  color: #606266;
}

.mount-switch-hint {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 14px;
  height: 14px;
  border-radius: 50%;
  border: 1px solid #c0c4cc;
  font-size: 10px;
  cursor: default;
}

/* 类型选型卡片：标题带一行说明，整块可点，选中态用主色描边 */
.wz-types {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(280px, 1fr));
  gap: 8px;
  width: 100%;
}
.wz-type {
  border: 1px solid var(--el-border-color);
  border-radius: 6px;
  padding: 6px 10px;
  cursor: pointer;
}
.wz-type.is-active {
  border-color: var(--el-color-primary);
  background: var(--el-color-primary-light-9);
}
.wz-type .el-radio {
  height: auto;
  margin-right: 0;
}
.wz-type-desc {
  margin-top: 2px;
  font-size: 12px;
  line-height: 1.5;
  color: var(--el-text-color-secondary);
}

/* 步骤条能点回已填过的步骤（往前仍走「下一步」的校验） */
.wz-steps :deep(.el-step__head),
.wz-steps :deep(.el-step__title) {
  cursor: pointer;
}
</style>
