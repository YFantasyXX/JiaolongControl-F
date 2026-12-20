<script setup lang="ts">
import {computed, onUnmounted, ref, watch} from 'vue'
import RightSide from '@/components/layout/RightSide.vue'
import TitleBar from '@/components/layout/TitleBar.vue'
import useStore, {HomeCardType} from '@/stores'

const store = useStore()

const SIDEBAR_KEY = 'jl-sidebar-collapsed'
const collapsed = ref(false)
try {
  collapsed.value = localStorage.getItem(SIDEBAR_KEY) === '1'
} catch {
  /* localStorage 不可用时保持展开 */
}

/**
 * 文字标签是否显示: 与 collapsed 分开, 展开时等侧栏宽度动画 (0.22s) 基本完成再显示文字。
 * 若跟着 !collapsed 立即渲染, 76px 的窄侧栏放不下「系统设置」/「收起侧边栏」,
 * 文字会先逐字换行竖起来再横向恢复。
 */
const showLabels = ref(!collapsed.value)
let labelTimer: ReturnType<typeof setTimeout> | null = null

function clearLabelTimer() {
  if (labelTimer !== null) {
    clearTimeout(labelTimer)
    labelTimer = null
  }
}

watch(collapsed, (v) => {
  try {
    localStorage.setItem(SIDEBAR_KEY, v ? '1' : '0')
  } catch {
    /* 忽略持久化失败 */
  }
  clearLabelTimer()
  if (v) {
    // 收起: 立即隐藏文字, 避免在收窄动画里换行
    showLabels.value = false
  } else {
    // 展开: 等宽度到位后再显示
    labelTimer = setTimeout(() => {
      showLabels.value = true
      labelTimer = null
    }, 200)
  }
})

onUnmounted(clearLabelTimer)

function onClickMenuItem(key: number) {
  store.setPage(key)
}

// “设置”页固定渲染在侧边栏底部，主导航仅显示其余页面（按标题查找，避免依赖固定序号）
const settingsNum =
  HomeCardType.find((item) => item.title === '系统设置')?.num ??
  HomeCardType[HomeCardType.length - 1]?.num ??
  10
// 过滤掉用户隐藏的栏目 (「常规设置 → 界面栏目」里开关, 存 localStorage)
const mainNavItems = computed(() => {
  const hidden = new Set(store.HiddenNav)
  return store.navItems.filter((item) => item.num !== settingsNum && !hidden.has(item.num))
})
</script>

<template>
  <div class="flex flex-col h-screen text-ink overflow-hidden select-none">
    <!-- 极简标题栏 -->
    <TitleBar class="z-50 bg-transparent" />

    <div class="flex flex-1 overflow-hidden">
      <!-- 侧边栏: 可收起为图标条 -->
      <aside
        class="sidebar flex flex-col shadow-10 mt-6 shrink-0"
        :class="collapsed ? 'sidebar-collapsed' : 'sidebar-expanded'"
      >
        <div class="flex-1 px-2 flex flex-col justify-between overflow-y-auto no-scrollbar">
          <!-- 主导航 -->
          <nav class="space-y-1.5">
            <button
              v-for="item in mainNavItems"
              :key="item.num"
              :title="collapsed ? item.title : undefined"
              :class="[
                // 收起态不能切 justify-center: 宽度还在 240 时图标会先居中再跟着收窄滑回左侧,
                // 统一固定 px-5 后, 76px 宽的收起态里 20px 图标 + 左右 20px 恰好仍然居中
                'group w-full flex items-center gap-4 px-5 py-3.5 rounded-[5px] transition duration-300',
                store.SwitchPages === item.num
                  ? 'nav-item-active'
                  : 'hover:bg-ink/[0.03] text-gray-400 hover:text-gray-1000',
              ]"
              @click="onClickMenuItem(item.num)"
            >
              <!-- 图标容器 (选中时在容器上做 drop-shadow: 滤镜先于遮罩执行, 放在遮罩元素自身会被裁掉) -->
              <div
                class="w-5 h-5 flex items-center justify-center relative shrink-0"
                :class="
                  store.SwitchPages === item.num ? 'drop-shadow-[0_0_6px_rgba(59,130,246,0.9)]' : ''
                "
              >
                <!-- 1. 背景氛围炫光 -->
                <span
                  v-if="store.SwitchPages === item.num"
                  class="sidebar-glow absolute w-6 h-6 rounded-full animate-pulse pointer-events-none"
                ></span>

                <!-- 2. 图标本身 (PNG 以 alpha 遮罩 + currentColor 填色: 深色白 / 浅色黑) -->
                <span
                  class="icon-mask icon-silhouette relative z-10 w-full h-full transition duration-300"
                  :class="
                    store.SwitchPages === item.num
                      ? 'opacity-100'
                      : 'opacity-75 group-hover:opacity-100'
                  "
                  :style="{ WebkitMaskImage: `url(${item.icon})`, maskImage: `url(${item.icon})` }"
                ></span>
              </div>
              <span v-if="showLabels" class="font-medium text-[13px] tracking-wide truncate">
                {{ item.title }}
              </span>
            </button>
          </nav>

          <!-- 底部系统设置 + 收起侧边栏 -->
          <div class="pb-4 pt-3 mt-3 space-y-2 border-t border-ink/[0.08]">
            <button
              :title="collapsed ? '系统设置' : undefined"
              :class="[
                // 固定 px-5: 与主导航一致。76px 收起态中 20px 图标 + 左右各 20px 恰好居中;
                // 动画期间内边距不变, 图标不会被 justify-center 甩到中间再往左滑
                'settings-entry w-full flex items-center justify-between rounded-lg transition duration-200 py-3 px-5',
                store.SwitchPages === settingsNum ? 'active' : '',
              ]"
              @click="onClickMenuItem(settingsNum)"
            >
              <div class="flex items-center gap-4">
                <div class="w-5 h-5 flex items-center justify-center relative shrink-0">
                  <!-- 设置图标背景氛围炫光 -->
                  <span
                    v-if="store.SwitchPages === settingsNum"
                    class="sidebar-glow absolute w-6 h-6 rounded-full animate-pulse pointer-events-none"
                  ></span>

                  <!-- 设置图标轮廓发光 -->
                  <icon-settings
                    :class="[
                      'relative z-10 text-[18px] leading-none transition duration-300',
                      store.SwitchPages === settingsNum
                        ? 'text-blue-400 drop-shadow-[0_0_6px_rgba(59,130,246,0.9)]'
                        : '',
                    ]"
                  />
                </div>
                <span
                  v-if="showLabels"
                  class="font-medium text-[13px] tracking-wide whitespace-nowrap"
                  >系统设置</span
                >
              </div>
              <icon-right v-if="showLabels" class="settings-entry-arrow shrink-0" />
            </button>

            <!-- 收起 / 展开 -->
            <button
              class="collapse-btn"
              :title="collapsed ? '展开侧边栏' : '收起侧边栏'"
              @click="collapsed = !collapsed"
            >
              <icon-right class="collapse-icon" :class="{ flipped: collapsed }" />
              <span v-if="showLabels" class="text-[12px] font-medium whitespace-nowrap"
                >收起侧边栏</span
              >
            </button>
          </div>
        </div>
      </aside>

      <!-- 主内容区 -->
      <main class="flex-1 relative overflow-hidden">
        <!-- 主内容背景发光点缀 -->
        <div
          class="absolute top-[-20%] right-[-10%] w-[800px] h-[800px] bg-[radial-gradient(circle_at_center,rgba(138,43,226,0.08),transparent_60%)] pointer-events-none"
        ></div>
        <div
          class="absolute bottom-[-20%] left-[-10%] w-[600px] h-[600px] bg-[radial-gradient(circle_at_center,rgba(59,130,246,0.05),transparent_60%)] pointer-events-none"
        ></div>

        <div class="relative h-full z-10">
          <RightSide />
        </div>
      </main>
    </div>
  </div>
</template>

<style scoped>
.sidebar {
  transition: width 0.22s cubic-bezier(0.4, 0, 0.2, 1);
}

/* 导航选中态底光: 用径向渐变代替 blur 滤镜 (动画只改 opacity, 不每帧重算高斯模糊) */
.sidebar-glow {
  background: radial-gradient(circle, rgba(59, 130, 246, 0.55) 0%, rgba(59, 130, 246, 0) 70%);
  left: 50%;
  top: 50%;
  transform: translate(-50%, -50%);
  will-change: opacity;
}

.sidebar-expanded {
  width: 240px;
}

.sidebar-collapsed {
  width: 76px;
}

/* 底部「系统设置」做成独立描边卡片 + 分隔线:
   它和上面的导航项(如「常规设置」)长得一样时容易被当成重复入口 */
.settings-entry {
  color: color-mix(in srgb, var(--color-text-main) 60%, transparent);
  border: 1px solid color-mix(in srgb, var(--color-text-main) 10%, transparent);
  background: color-mix(in srgb, var(--color-text-main) 2%, transparent);
}

.settings-entry:hover {
  color: var(--color-text-main);
  border-color: color-mix(in srgb, var(--color-text-main) 22%, transparent);
  background: color-mix(in srgb, var(--color-text-main) 6%, transparent);
}

.settings-entry.active {
  color: var(--color-text-main);
  border-color: color-mix(in srgb, #8b5cf6 45%, transparent);
  background: color-mix(in srgb, #8b5cf6 12%, transparent);
}

.settings-entry-arrow {
  opacity: 0.5;
  transition: transform 0.18s ease, opacity 0.18s ease;
}

.settings-entry:hover .settings-entry-arrow,
.settings-entry.active .settings-entry-arrow {
  opacity: 1;
  transform: translateX(2px);
}

.collapse-btn {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 9px 0;
  border-radius: 8px;
  color: color-mix(in srgb, var(--color-text-main) 45%, transparent);
  border: 1px solid color-mix(in srgb, var(--color-text-main) 8%, transparent);
  background: color-mix(in srgb, var(--color-text-main) 2%, transparent);
  transition: color 0.15s ease, border-color 0.15s ease, background-color 0.15s ease;
}

.collapse-btn:hover {
  color: var(--color-text-main);
  border-color: color-mix(in srgb, var(--color-text-main) 20%, transparent);
  background: color-mix(in srgb, var(--color-text-main) 5%, transparent);
}

.collapse-icon {
  transition: transform 0.22s ease;
}

.collapse-icon.flipped {
  transform: rotate(180deg);
}
</style>
