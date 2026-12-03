// SPDX-License-Identifier: AGPL-3.0-only
/**
 * 全网卡速率聚合的口径工具。
 *
 * 采集端每 10s 为**每个网卡**写一行 `received/transmitted`，且入库前已除以
 * 采样窗口（即已经是 B/s 平均速率）。把多网卡求和成"整机速率"时必须剔除
 * 回环与桥接/veth 类虚拟口——同一包会同时计入 docker0 与物理网卡，
 * 直接全加会重复计数。
 */

/** 回环、docker/网桥、veth、libvirt、隧道等虚拟接口（与物理口流量重叠） */
const VIRTUAL_IFACE_RE =
  /^(lo|docker\d*|br-.+|veth.+|virbr\d*(-net)?|vnet\d*|tap\d*|tun\d*|wg\d*)$/i

/** 聚合全网速率时是否计入该网卡 */
export function isAggregatedIface(name: string): boolean {
  return !VIRTUAL_IFACE_RE.test(name || '')
}

export interface NetRatePoint {
  ts: number
  /** 上行 B/s（同桶各物理网卡求和） */
  up: number
  /** 下行 B/s */
  down: number
}

/**
 * 把逐网卡的采样行聚合为按时间桶排序的整机速率序列。
 *
 * `received/transmitted` 已是 B/s，同桶直接求和即可，无需再除采样间隔。
 */
export function aggregateNetPoints(
  rows: Record<string, any>[],
): NetRatePoint[] {
  const byTs = new Map<number, NetRatePoint>()
  for (const el of rows) {
    if (!isAggregatedIface(String(el.name ?? ''))) continue
    const ts = Number(el.created_at)
    if (!Number.isFinite(ts)) continue
    const acc = byTs.get(ts) ?? { ts, up: 0, down: 0 }
    acc.up += Number(el.transmitted) || 0
    acc.down += Number(el.received) || 0
    byTs.set(ts, acc)
  }
  return [...byTs.values()].sort((a, b) => a.ts - b.ts)
}
