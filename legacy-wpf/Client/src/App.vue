<script setup lang="ts">
import {onMounted, onUnmounted, watch} from 'vue'
import {useConfigStore} from '@/stores/config'
import {useLocksStore} from '@/stores/locks'
import {useSystemInfoStore} from '@/stores/systemInfo'
import {applyTheme} from '@/theme/theme'
import {timing} from '@/utils/timing'
import {Window} from '@/utils/bridge'

const systemInfoStore = useSystemInfoStore()
const configStore = useConfigStore()
const locksStore = useLocksStore()

let stopPolling: (() => void) | null = null
let pollDelayTimer: ReturnType<typeof setTimeout> | null = null

function hideAppLoader() {
  const loader = document.getElementById('app-loader')
  if (loader) {
    loader.classList.add('fade-out')
    setTimeout(() => {
      loader.remove()
    }, 450)
  }
}

function handleHostMessage(raw: unknown) {
  try {
    const data = typeof raw === 'string' ? JSON.parse(raw) : raw
    if (data && data.type === 'config-changed') {
      configStore.refresh()
    } else if (data && data.type === 'lock-states-changed') {
      locksStore.apply(data)
    }
  } catch {
    // 宿主消息非 JSON 时忽略
  }
}

function onWebViewMessage(e: MessageEvent) {
  handleHostMessage(e.data)
}

const RESIZE_EDGE = 6

/** 无边框窗口边缘拖拽缩放：命中原生 WM_NCLBUTTONDOWN 缩放边框（同步派发到 Rust）。 */
function onWindowEdgeMouseDown(e: MouseEvent) {
  if (e.button !== 0) return
  const w = window.innerWidth
  const h = window.innerHeight
  const left = e.clientX <= RESIZE_EDGE
  const right = e.clientX >= w - RESIZE_EDGE
  const top = e.clientY <= RESIZE_EDGE
  const bottom = e.clientY >= h - RESIZE_EDGE
  if (!left && !right && !top && !bottom) return
  let direction = ''
  if (top && left) direction = 'NorthWest'
  else if (top && right) direction = 'NorthEast'
  else if (bottom && left) direction = 'SouthWest'
  else if (bottom && right) direction = 'SouthEast'
  else if (left) direction = 'West'
  else if (right) direction = 'East'
  else if (top) direction = 'North'
  else if (bottom) direction = 'South'
  if (!direction) return
  e.preventDefault()
  e.stopPropagation()
  Window.ResizeDrag(direction)
}

// 主题跟随配置(含 config-changed 触发的 refresh); 配置拉取失败时保持
// index.html 内联脚本按 localStorage 缓存设置的主题
watch(
  () => configStore.config?.App.Theme,
  (mode) => {
    if (mode) applyTheme(mode)
  },
  {immediate: true},
)

onMounted(() => {
  pollDelayTimer = setTimeout(() => {
    stopPolling = systemInfoStore.startPolling()
  }, 800)
  window.chrome?.webview?.addEventListener('message', onWebViewMessage)
  ;(window as any).__jlcHostEmit = handleHostMessage
  window.addEventListener('mousedown', onWindowEdgeMouseDown, true)
  hideAppLoader()
  timing('App onMounted (loader hidden)')
})

onUnmounted(() => {
  if (pollDelayTimer) {
    clearTimeout(pollDelayTimer)
    pollDelayTimer = null
  }
  stopPolling?.()
  window.chrome?.webview?.removeEventListener('message', onWebViewMessage)
  window.removeEventListener('mousedown', onWindowEdgeMouseDown, true)
  if ((window as any).__jlcHostEmit === handleHostMessage) delete (window as any).__jlcHostEmit
})
</script>

<template>
  <router-view class="app-view"></router-view>
</template>

<style>
body {
  margin: 0;
  overflow: hidden;
  font-family: 'Inter', 'Segoe UI', sans-serif;
}

.app-view {
  user-select: none;
  width: 100vw;
  height: 100vh;
}
</style>
