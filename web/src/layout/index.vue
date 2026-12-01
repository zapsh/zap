<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<template>
  <div class="app-wrapper" :class="{ mobile: device === 'mobile' }">
    <!-- 侧边栏 -->
    <div
      v-if="!sidebar.hide"
      class="sidebar-container"
      :class="{ 'hide-sidebar': !sidebar.opened }"
    >
      <Sidebar />
    </div>

    <!-- 遮罩层 -->
    <div
      v-if="device === 'mobile' && sidebar.opened"
      class="sidebar-mask"
      @click="appStore.closeSidebar(false)"
    ></div>

    <!-- 主要内容区 -->
    <div class="main-container" :class="{ 'hide-sidebar': !sidebar.opened || sidebar.hide }">
      <!-- 顶部导航栏（含标签导航，见 components/Navbar.vue / TagsView.vue） -->
      <div class="navbar-container">
        <Navbar />
      </div>

      <!-- 主要内容区 -->
      <div class="app-main">
        <router-view v-slot="{ Component }">
          <transition name="fade-transform" mode="out-in">
            <keep-alive :include="cachedViews">
              <component :is="Component" :key="route.path" />
            </keep-alive>
          </transition>
        </router-view>
        <Footer />
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, watch, onBeforeUnmount } from 'vue'
import { useRoute } from 'vue-router'
import { useAppStore } from '@/stores/app'
import { useTagsStore } from '@/stores/tags'
import Navbar from './components/Navbar.vue'
import Sidebar from './components/Sidebar.vue'
import Footer from './components/Footer.vue'

const route = useRoute()
const appStore = useAppStore()
const tagsStore = useTagsStore()

// 从store获取状态
const sidebar = computed(() => ({
  opened: appStore.sidebar.opened,
  hide: false,
}))
const device = computed(() => appStore.device)
const forcePc = computed(() => appStore.forcePc)

// 缓存的路由视图 = 当前打开的标签（关掉标签即丢弃缓存；终端 / 文件管理的标签一直开着，
// 所以切走再回来实例还在，见 stores/tags.ts）
const cachedViews = computed(() => tagsStore.cachedNames)

// 每次导航同步标签栏：换主分类时只关「当前页」标签，存活页面标签保留，见 stores/tags.ts
// （immediate：首屏直达深层地址时也要把当前页补成标签）
watch(
  () => route.path,
  () => tagsStore.sync(route),
  { immediate: true },
)

// 监听设备类型变化
const watchDeviceWidth = () => {
  const WIDTH = 992
  const isMobile = () => {
    const rect = document.body.getBoundingClientRect()
    return rect.width - 1 < WIDTH
  }

  // 强制 PC 模式：把布局视口设成 PC 宽度（请求桌面版网站的机制），浏览器按桌面宽度
  // 排版（el-col 断点 / 卡片列数都按 PC 算），内容可缩放；关闭时恢复成设备宽度
  const MOBILE_VIEWPORT = 'width=device-width, initial-scale=1.0'
  const DESKTOP_VIEWPORT = 'width=1366, initial-scale=1.0'
  const setViewport = (content: string) => {
    const meta = document.head.querySelector('meta[name="viewport"]')
    if (meta) meta.setAttribute('content', content)
  }

  const resizeHandler = () => {
    if (forcePc.value) {
      // 按 PC 宽度渲染：布局视口拉到 1200，侧栏常驻，整页以桌面比例呈现（手机上会缩小显示、可双指缩放）
      setViewport(DESKTOP_VIEWPORT)
      appStore.toggleDevice('desktop')
      appStore.openSidebar()
      return
    }
    setViewport(MOBILE_VIEWPORT)
    if (isMobile()) {
      appStore.toggleDevice('mobile')
      appStore.closeSidebar(true)
    } else {
      appStore.toggleDevice('desktop')
    }
  }

  window.addEventListener('resize', resizeHandler)
  // 初始检查
  resizeHandler()

  // 偏好切换强制 PC 模式时即时应用（无需刷新）
  watch(forcePc, resizeHandler)

  // 组件卸载时移除事件监听
  onBeforeUnmount(() => {
    window.removeEventListener('resize', resizeHandler)
  })
}

watchDeviceWidth()
</script>

<style scoped>
.app-wrapper {
  position: relative;
  height: 100%;
  width: 100%;
}

.sidebar-container {
  position: fixed;
  top: 0;
  left: 0;
  bottom: 0;
  width: 210px;
  height: 100%;
  background-color: #001529;
  /* 浅色侧栏：深蓝 + 浅阴影，经典 Element Plus admin 风格 */
  box-shadow: 2px 0 8px rgba(0, 21, 41, 0.08);
  transition: width 0.3s;
  z-index: 1001;
  overflow: hidden;
}

/* 深色模式：保持品牌深蓝 #001529 不变（与右侧深蓝色板一体），
   仅把浅色阴影换成更柔和的深色阴影，蓝色光晕保持低调 */
html.dark .sidebar-container {
  background-color: #001529;
  box-shadow: 2px 0 8px rgba(0, 21, 41, 0.4);
}

.sidebar-container.hide-sidebar {
  width: 64px !important;
}

.main-container {
  min-height: 100%;
  margin-left: 210px;
  position: relative;
  transition: margin-left 0.3s;
}

.main-container.hide-sidebar {
  margin-left: 64px;
}

.navbar-container {
  height: 50px;
  overflow: hidden;
  position: relative;
  /* 顶栏恒为深色（品牌 + 标签），与侧栏 #001529 连成一体 */
  background: #001529;
}

.app-main {
  min-height: calc(100vh - 50px);
  padding: 10px;
  position: relative;
  overflow: hidden;
  background-color: var(--el-bg-color-page);
  /* 需要铺满视口的页面（终端等）取这个可用高度，别各自再算一遍 100vh 减法：
     顶栏 50 + 上下内边距 20 + 页脚 50。终端原先写的是 -84px-20px，页脚按 34 估的，
     结果底部被裁掉一截、页面还能上下滚 16px。布局尺寸变了改这一处就够。 */
  --app-content-height: calc(100vh - 120px);
}

/* 遮罩层 */
.sidebar-mask {
  position: fixed;
  top: 0;
  left: 0;
  width: 100%;
  height: 100%;
  background-color: rgba(0, 0, 0, 0.5);
  z-index: 1000;
}

/* 移动端适配 */
.mobile .sidebar-container {
  transition: transform 0.3s;
  width: 210px !important;
}

.mobile .main-container {
  margin-left: 0;
}

.mobile .sidebar-container.hide-sidebar {
  transform: translate3d(-210px, 0, 0);
}

/* 过渡动画 */
.fade-transform-enter-active,
.fade-transform-leave-active {
  transition: all 0.3s;
}

.fade-transform-enter-from {
  opacity: 0;
  transform: translateX(-30px);
}

.fade-transform-leave-to {
  opacity: 0;
  transform: translateX(30px);
}
</style>
