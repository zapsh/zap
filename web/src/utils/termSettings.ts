// SPDX-License-Identifier: AGPL-3.0-only
/**
 * 终端显示设置（字号 / 回滚行数 / 字体栈）的读写。
 * 终端页和录制回放面板共用，localStorage key 只在这里定义一份，免得两边各存各的。
 */

const KEY_FONT_SIZE = 'zap_terminal_font_size'
const KEY_SCROLLBACK = 'zap_terminal_scrollback'
const KEY_FONT_FAMILY = 'zap_terminal_font_family'

/**
 * 字体栈原先写死 `Menlo, Monaco, "Courier New", monospace`：前两个基本只有 macOS 有，
 * Linux 上直接掉到 Courier New（字形窄、0/O 和 l/1 都不好认）。这里按可用性逐级回落，
 * 主流编程字体的名字都排在前面，装了就用自己的，没装也不会掉进 Courier New。
 */
export const FONT_STACKS: { id: string; label: string; stack: string }[] = [
  {
    id: 'coding',
    label: 'JetBrains / Fira / Cascadia',
    stack:
      "'JetBrains Mono', 'Fira Code', 'Cascadia Code', 'Source Code Pro', Menlo, Monaco, " +
      "'DejaVu Sans Mono', 'Liberation Mono', Consolas, monospace",
  },
  {
    id: 'system',
    label: 'System Mono',
    stack:
      "ui-monospace, SFMono-Regular, Menlo, Monaco, 'DejaVu Sans Mono', 'Liberation Mono', Consolas, monospace",
  },
  { id: 'courier', label: 'Courier New', stack: "'Courier New', monospace" },
]

export const FONT_SIZE_MIN = 10
export const FONT_SIZE_MAX = 24
/** 只给这几档，避免手输一个 100 万把内存吃穿 */
export const SCROLLBACKS = [1000, 5000, 10000, 50000]

const DEFAULT_FONT_SIZE = 14
const DEFAULT_SCROLLBACK = 5000
const DEFAULT_FONT_ID = 'coding'

function readNumber(key: string, fallback: number, allowed?: number[]) {
  const raw = Number(localStorage.getItem(key))
  if (!Number.isFinite(raw) || raw <= 0) return fallback
  return allowed && !allowed.includes(raw) ? fallback : raw
}

export function loadFontSize(): number {
  const v = readNumber(KEY_FONT_SIZE, DEFAULT_FONT_SIZE)
  return Math.min(FONT_SIZE_MAX, Math.max(FONT_SIZE_MIN, Math.round(v)))
}

export function saveFontSize(v: number) {
  localStorage.setItem(KEY_FONT_SIZE, String(v))
}

export function loadScrollback(): number {
  return readNumber(KEY_SCROLLBACK, DEFAULT_SCROLLBACK, SCROLLBACKS)
}

export function saveScrollback(v: number) {
  localStorage.setItem(KEY_SCROLLBACK, String(v))
}

export function loadFontId(): string {
  const id = localStorage.getItem(KEY_FONT_FAMILY)
  return FONT_STACKS.some((f) => f.id === id) ? id! : DEFAULT_FONT_ID
}

export function saveFontId(id: string) {
  localStorage.setItem(KEY_FONT_FAMILY, id)
}

/** 取字体栈；传了未知 id（比如旧版本存下来的）回落到第一档 */
export function fontStack(id: string): string {
  return FONT_STACKS.find((f) => f.id === id)?.stack ?? FONT_STACKS[0].stack
}
