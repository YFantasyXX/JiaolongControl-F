<script lang="ts" setup>
import {computed, onMounted} from 'vue'
import {Message} from '@arco-design/web-vue'
import {type CommandResult, Osd} from '@/utils/bridge'
import {useLocksStore} from '@/stores/locks'
import useStore from '@/stores'
import SettingToggle from '@/components/common/SettingToggle.vue'
import LogoLight from './Settings/components/LogoLight.vue'
import GPUDirectConnection from './Settings/components/GPUDirectConnection.vue'

// ===== 界面栏目: 只开关显示, 顺序固定不可调 =====
// 主页 / 常规设置(本页) / 系统设置 为固定入口, 不可关闭, 不列在列表里
const navStore = useStore()
const FIXED_NAV_TITLES = new Set(['主页', '常规设置', '系统设置'])
/** 可调整的栏目 (排除固定入口, 顺序固定) */
const adjustableNavItems = computed(() =>
  navStore.navItems.filter((item) => !FIXED_NAV_TITLES.has(item.title)),
)
const hiddenNav = computed(() => new Set(navStore.HiddenNav))
function onToggleNav(num: number, value: string | number | boolean) {
  navStore.setNavVisible(num, !!value)
}

// ===== 锁定控制: 直接切换四项锁定状态 =====
// 状态来自 locks store: C# 检测到变化 (原生热键/EC 事件/轮询) 会实时推送, 按钮即时响应
type LockKey = 'CapsLock' | 'NumLock' | 'FnLock' | 'TouchpadLock'
const locksStore = useLocksStore()
const locks = computed(() => locksStore.locks)
const lockItems: Array<{ key: LockKey; label: string; hint: string }> = [
  { key: 'CapsLock', label: '大写键锁定', hint: '模拟系统按键切换' },
  { key: 'NumLock', label: '数字键锁定', hint: '模拟系统按键切换' },
  { key: 'FnLock', label: '功能键锁定', hint: '经 EC 写入切换' },
  { key: 'TouchpadLock', label: '触摸板锁定', hint: '经 EC 写入切换' },
]

async function refreshLocks() {
  try {
    const res = await Osd.GetLockStates()
    if (res.Success && res.Data) {
      locksStore.apply(res.Data)
    }
  } catch (e) {
    console.warn('读取锁定状态失败', e)
  }
}

function lockStateText(key: LockKey) {
  const v = locks.value?.[key]
  if (v === null || v === undefined) return '未知'
  return v ? '已开启' : '已关闭'
}

const lockSetters: Record<LockKey, (v: boolean) => Promise<CommandResult<void>>> = {
  CapsLock: Osd.SetCapsLock,
  NumLock: Osd.SetNumLock,
  FnLock: Osd.SetFnLock,
  TouchpadLock: Osd.SetTouchpadLock,
}

async function toggleLock(key: LockKey) {
  const cur = locks.value?.[key]
  if (cur === null || cur === undefined) {
    Message.warning('该锁定状态读取失败, 无法切换')
    return
  }
  try {
    const res = await lockSetters[key](!cur)
    if (!res.Success) Message.error(res.Message)
  } catch {
    Message.error('设置失败')
  }
  // 状态刷新由 C# 的 lock-states-changed 推送完成 (模拟按键约 120ms 防抖后推送)
}

onMounted(() => {
  refreshLocks()
})
</script>

<template>
  <div class="h-full overflow-y-auto text-ink p-6 no-scrollbar">
    <div class="max-w-[1300px] mx-auto">
      <!-- 头部标题: 通栏显示, 下方左右两列顶部齐平 -->
      <div>
        <h1 class="text-2xl font-bold tracking-wide">常规设置</h1>
        <p class="text-[13px] text-gray-500 mt-1">设备快捷控制与常用开关</p>
      </div>

      <div class="flex flex-col lg:flex-row gap-6 pt-6">
        <!-- ==================== 左列: 界面栏目 + 锁定控制与设备开关 ==================== -->
        <div class="flex-1 space-y-6">
          <!-- 界面栏目开关: 关掉的栏目不出现在左侧导航栏 -->
          <div class="panel-card space-y-3">
            <div class="flex items-center justify-between gap-3">
              <h3
                class="text-xs font-black text-sky-400 uppercase tracking-widest border-l-4 border-sky-500 pl-2.5"
              >
                界面栏目
              </h3>
              <span class="text-[10px] text-gray-500">关闭后不在侧边栏显示</span>
            </div>
            <div class="rounded-xl border border-ink/[0.08] bg-ink/[0.02] overflow-hidden">
              <div
                v-for="item in adjustableNavItems"
                :key="item.num"
                class="flex items-center justify-between gap-2 px-3 py-2 border-b last:border-b-0 border-ink/[0.06] hover:bg-ink/[0.04] transition-colors"
              >
                <span class="flex items-center gap-2.5 min-w-0">
                  <!-- 统一用 alpha 遮罩 + currentColor 上色: 原图颜色不一致, 直接 img 会有的暗有的亮 -->
                  <span
                    class="icon-mask icon-silhouette w-4 h-4 opacity-70 shrink-0"
                    :style="{
                      WebkitMaskImage: `url(${item.icon})`,
                      maskImage: `url(${item.icon})`,
                    }"
                  ></span>
                  <span class="text-xs font-medium text-ink/90 truncate">{{ item.title }}</span>
                </span>
                <a-switch
                  size="small"
                  :model-value="!hiddenNav.has(item.num)"
                  @change="(v: string | number | boolean) => onToggleNav(item.num, v)"
                />
              </div>
            </div>
            <p class="text-[10px] text-gray-600 leading-relaxed">
              开关控制栏目是否在侧边栏显示。顺序固定；主页、常规设置、系统设置为固定入口，始终保留。
            </p>
          </div>

          <div
            class="panel-card space-y-4"
          >
            <h3
              class="text-xs font-black text-emerald-400 uppercase tracking-widest border-l-4 border-emerald-500 pl-2.5"
            >
              锁定控制
            </h3>
            <div class="grid grid-cols-2 gap-2">
              <button
                v-for="item in lockItems"
                :key="item.key"
                :class="
                  locks?.[item.key]
                    ? '!bg-emerald-600/20 !text-emerald-400 !border-emerald-500/30 hover:!bg-emerald-600/30'
                    : '!bg-ink/[0.04] !text-muted !border-ink/[0.08] hover:!text-ink'
                "
                class="px-3 py-2.5 rounded-lg text-xs font-semibold border transition cursor-pointer text-left"
                @click="toggleLock(item.key)"
              >
                <div>{{ item.label }}</div>
                <div class="text-[10px] opacity-70 font-normal mt-0.5">
                  {{ item.hint }} · {{ lockStateText(item.key) }}
                </div>
              </button>
            </div>
            <p class="text-[10px] text-gray-600 leading-relaxed">
              点击切换状态并同步弹出 OSD 提示；功能键/触摸板锁定经 EC 写入，若机型不支持则显示未知
            </p>
          </div>

          <LogoLight />
          <GPUDirectConnection />
          <SettingToggle
            config-path="Fan.FanCurveMerge"
            description="启用后，软件将在【风扇曲线】页面中将所有风扇的曲线合并为一条曲线，方便用户统一调整风扇转速"
            title="风扇曲线合并"
          />
        </div>

        <!-- ==================== 右列: 说明 ==================== -->
        <div class="w-full lg:w-[380px] shrink-0 space-y-6">
          <div
            class="panel-card"
          >
            <h2 class="text-[13px] font-semibold text-gray-300 mb-3">名词解释</h2>
            <div class="text-[11px] text-gray-500 leading-relaxed space-y-2">
              <p>
                <strong>大写/数字键锁定</strong>:
                系统级键盘切换状态，通过模拟按键实现，与物理键盘指示灯保持同步。
              </p>
              <p>
                <strong>功能键锁定 (Fn Lock)</strong>: 切换 F1-F12 与媒体功能键的默认行为，经 EC
                直接写入。
              </p>
              <p>
                <strong>触摸板锁定</strong>: 启用或禁用触摸板，经 EC 直接写入。
              </p>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
