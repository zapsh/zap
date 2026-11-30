// SPDX-License-Identifier: AGPL-3.0-only
import { describe, expect, it } from 'vitest'

import { disableUnavailable, type MenuNode } from '../menu-tree'

const tree: MenuNode[] = [
  {
    id: 1,
    name: 'system',
    children: [
      { id: 2, name: 'users' },
      { id: 3, name: 'zap' },
    ],
  },
  { id: 4, name: 'cluster' },
]

describe('菜单授权置灰', () => {
  it('不在可用集合里的节点被禁用，子节点递归处理', () => {
    const out = disableUnavailable(tree, [1, 2])
    expect(out[0].disabled).toBe(false)
    expect(out[0].children?.[0].disabled).toBe(false)
    expect(out[0].children?.[1].disabled).toBe(true)
    expect(out[1].disabled).toBe(true)
  })

  it('不改原树', () => {
    disableUnavailable(tree, [])
    expect(tree[0].children?.[0]).not.toHaveProperty('disabled')
  })

  it('空 children 不被改写成空数组', () => {
    expect(disableUnavailable([{ id: 9, name: 'leaf' }], [9])[0]).not.toHaveProperty('children')
  })
})
