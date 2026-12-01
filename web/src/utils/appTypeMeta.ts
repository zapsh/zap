// SPDX-License-Identifier: AGPL-3.0-only
/**
 * 应用类型描述表：部署向导里「这个类型要填什么、给用户看什么」的唯一来源。
 *
 * 为什么要抽出来：这些差异原先散在向导组件的 6 个 if 链和 2 个 watch 里，加一个类型要
 * 同时改选型列表、版本下拉、入口框、依赖开关、占位符、预填逻辑，漏一处就是「选了没反应」。
 * 现在向导只读这张表。
 *
 * 新增一个类型 = `zap_proto::APP_TYPES` 加一项 + 执行端补「依赖准备 / 默认命令」分支 +
 * 这里加一条。表里没有的类型不会从选项里消失，会按 `fallbackMeta` 渲染（标题用原值、
 * 要求填启动命令），所以后端先上、前端后补描述也不会把用户挡在门外。
 *
 * 文案分工：要翻译的说明放 i18n key；命令示例（`main.py`、`npm run build`）是字面量，
 * 就写在这里——它们跟语言无关，抄进二十来份 locale 文件只会让中英两份互相漂移。
 */

export interface AppTypeMeta {
  /** 与后端 `APP_TYPES` 一致的类型值 */
  value: string
  /** 专有名词标题（Python / Node.js），与 labelKey 二选一 */
  label?: string
  /** 需要翻译的标题 i18n key */
  labelKey?: string
  /** 一句话说明这个类型怎么跑起来（i18n key） */
  descKey: string
  /** 要选运行时版本（面板管理的 python / nodejs 多版本） */
  versioned: boolean
  /** 版本清单在探测结果里的键（`python` / `nodejs`）；没有就是单版本类型 */
  runtimeKey?: string
  /** 版本选项的显示前缀，专有名词不翻译 */
  versionPrefix?: string
  /** 要填入口文件 */
  needsEntry: boolean
  /** 提供「自动建虚拟环境」选项（python 的 .venv） */
  needsVenv: boolean
  /** 部署时跑依赖安装（pip / npm） */
  hasDeps: boolean
  /** 静态型：只出产物目录，不托管进程、不占端口 */
  isStatic: boolean
  /** 启动命令必填（面板不知道怎么起它，得用户说） */
  needsCommand: boolean
  /** 入口框占位符（命令示例，不翻译） */
  entryPh?: string
  /** 编译命令占位符 */
  buildPh?: string
  /** 自定义依赖命令占位符；留空 = 执行端按 packageManager / 锁文件探测 */
  depsPh?: string
  /** 启动命令占位符 */
  commandPh?: string
}

const META: AppTypeMeta[] = [
  {
    value: 'python',
    label: 'Python',
    descKey: 'site.appTypeDescPython',
    versioned: true,
    runtimeKey: 'python',
    versionPrefix: 'Python',
    needsEntry: true,
    needsVenv: true,
    hasDeps: true,
    isStatic: false,
    needsCommand: false,
    entryPh: 'main.py / wsgi:app',
    buildPh: 'alembic upgrade head',
    depsPh: 'uv pip install -r requirements-prod.txt',
  },
  {
    value: 'nodejs',
    label: 'Node.js',
    descKey: 'site.appTypeDescNodejs',
    versioned: true,
    runtimeKey: 'nodejs',
    versionPrefix: 'Node.js',
    needsEntry: true,
    needsVenv: false,
    hasDeps: true,
    isStatic: false,
    needsCommand: false,
    entryPh: 'server.js',
    buildPh: 'npm run build',
    depsPh: 'pnpm install --prod / npx yarn install --frozen-lockfile',
  },
  {
    value: 'static',
    labelKey: 'site.appTypeStatic',
    descKey: 'site.appTypeDescStatic',
    versioned: false,
    needsEntry: false,
    needsVenv: false,
    hasDeps: true,
    isStatic: true,
    needsCommand: false,
    buildPh: 'npm run build',
    depsPh: 'npx pnpm@latest install',
  },
  {
    value: 'generic',
    labelKey: 'site.appTypeGeneric',
    descKey: 'site.appTypeDescGeneric',
    versioned: false,
    needsEntry: false,
    needsVenv: false,
    hasDeps: false,
    isStatic: false,
    needsCommand: true,
    // 编译型语言（Go / Rust 等）都从这里走：面板不再替每种语言猜工具链和产物位置，
    // 构建阶段会把常见工具链目录并进 PATH，产物路径当启动命令填即可
    buildPh: 'cargo build --release / go build -o bin/app .',
    commandPh: './bin/app / java -jar app.jar',
  },
]

/** 全部类型描述：套餐编辑里的可勾选项用它，免得手写一份清单跟后端脱节 */
export const ALL_APP_TYPES: AppTypeMeta[] = META

/** 后端没下发清单时的兜底顺序 */
export const APP_TYPE_ORDER = META.map((m) => m.value)

/** 表里没有的类型：标题用原值、要求填启动命令——面板不认识它，只能听用户的 */
function fallbackMeta(value: string): AppTypeMeta {
  return {
    value,
    label: value,
    descKey: 'site.appTypeDescOther',
    versioned: false,
    needsEntry: false,
    needsVenv: false,
    hasDeps: false,
    isStatic: false,
    needsCommand: true,
  }
}

export function appTypeMeta(value: string): AppTypeMeta {
  return META.find((m) => m.value === value) || fallbackMeta(value)
}

/**
 * 向导上的类型选项：以后端下发的清单为准（顺序、取舍都跟着它），
 * 清单为空（不限）时退回本表的顺序。
 */
export function appTypeOptions(allowed: string[]): AppTypeMeta[] {
  return (allowed.length ? allowed : APP_TYPE_ORDER).map(appTypeMeta)
}

/** 类型标题：应用管理列表的标签与套餐勾选也用它，免得两处各写一份映射 */
export function appTypeLabel(value: string, t: (key: string) => string): string {
  const m = appTypeMeta(value)
  return m.label ?? (m.labelKey ? t(m.labelKey) : value)
}
