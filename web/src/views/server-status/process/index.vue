<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import NavPillPanels, { type PillTab } from '@/components/NavPillPanels.vue'
import ProcessesPanel from './ProcessesPanel.vue'
import PortsPanel from './PortsPanel.vue'
import { Cpu, Connection } from '@/icons'

const { t } = useI18n()

/**
 * 进程与端口是同一个问题的两面：「谁在跑」和「开了哪些口」，答案都来自 /proc，
 * 拆成两个菜单会让权限、路由和侧栏各多一项，而用户要找的是同一件事。
 */
const tabs = computed<PillTab[]>(() => [
  { key: 'process', label: t('serverProcess.tabProcess'), icon: Cpu, panel: ProcessesPanel },
  {
    key: 'ports',
    label: t('serverPorts.tabPorts'),
    icon: Connection,
    panel: PortsPanel,
    hint: t('serverPorts.hint'),
  },
])
</script>

<template>
  <NavPillPanels :tabs="tabs" />
</template>
