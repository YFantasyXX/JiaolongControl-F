<script setup lang="ts">
import {computed, onMounted, onUnmounted, ref} from 'vue'
import {PerformanceMode, SystemInfo, SystemPerMode} from '@/utils/bridge'
import {useSystemInfoStore} from '@/stores/systemInfo'
import {timing} from '@/utils/timing'
import {storeToRefs} from 'pinia'
import {Message} from '@arco-design/web-vue'
import imgCPU from '@/assets/icon/iconCPU.png'
import imgGPU from '@/assets/icon/gpu2.png'
import iconQuiet from '@/assets/icon/iconQuiet.png'
import iconBalanced from '@/assets/icon/iconBalanced.png'
import iconPerformance from '@/assets/icon/iconPerformance.png'
import PerformanceModeComp from './Home/PerformanceMode.vue'
import CoreMonitoringComp from './Home/CoreMonitoring.vue'
import WelcomeBannerComp from './Home/WelcomeBanner.vue'
import StorageMonitorComp from './Home/StorageMonitor.vue'
import SceneSwitcherComp from './Home/SceneSwitcher.vue'
import FanSpeedComp from '@/components/common/FanSpeed.vue'
import ControlStatusComp from '@/components/common/ControlStatus.vue'
import type {StorageInfo} from '@/utils/bridge'

const systemInfoStore = useSystemInfoStore()
const { cpuTemp, gpuTemp } = storeToRefs(systemInfoStore)

const performanceModes = ref([
  { id: SystemPerMode.PerformanceMode, name: '高性能', icon: iconPerformance, active: false },
  { id: SystemPerMode.BalanceMode, name: '平衡', icon: iconBalanced, active: false },
  { id: SystemPerMode.QuietMode, name: '静音', icon: iconQuiet, active: false },
])

const activeMode = computed(
  () => performanceModes.value.find((m) => m.active) || { name: '高性能', icon: iconPerformance },
)

async function fetchPerformanceMode() {
  try {
    const res = await PerformanceMode.Get()
    if (res.Success) {
      performanceModes.value.forEach((e) => {
        e.active = e.id === res.Data
      })
    }
  } catch (e) {
    console.error(e)
  }
}

async function setMode(id: SystemPerMode) {
  const previous = performanceModes.value.map((m) => m.active)
  performanceModes.value.forEach((m) => {
    m.active = m.id === id
  })
  try {
    const res = await PerformanceMode.Set(id)
    if (!res.Success) {
      performanceModes.value.forEach((m, i) => {
        m.active = previous[i] ?? false
      })
      Message.error(res.Message || '性能模式切换失败')
    }
  } catch {
    performanceModes.value.forEach((m, i) => {
      m.active = previous[i] ?? false
    })
    Message.error('性能模式切换失败')
  }
}

const cpuUsage = computed(() => systemInfoStore.cpuStats?.Usage ?? 0)
const gpuUsage = computed(() => systemInfoStore.gpuUtilization)

const sysCpuName = ref('Loading...')
const sysGpuName = ref('Loading...')
const sysMemory = ref('Loading...')
const sysOs = ref('Loading...')

// 存储与内存 (内存占用 / 各磁盘分区用量)
const storageInfo = ref<StorageInfo | null>(null)
let storageTimer: ReturnType<typeof setInterval> | null = null

async function fetchStorageInfo() {
  try {
    const res = await SystemInfo.GetStorageInfo()
    if (res.Success && res.Data) storageInfo.value = res.Data
  } catch {
    /* 读取失败保留上次数据 */
  }
}

async function fetchStaticInfo() {
  try {
    const res = await SystemInfo.GetSystemOverview()
    if (res.Success && res.Data) {
      sysCpuName.value = res.Data.CpuName
      sysGpuName.value = res.Data.GpuName
      sysMemory.value = res.Data.MemoryInfo
      sysOs.value = res.Data.OsVersion
    }
  } catch (e) {
    console.error('Failed to fetch system info', e)
  }
}

function startTimers() {
  stopTimers()
  // 内存/磁盘变化慢, 5 秒刷新一次足够
  void fetchStorageInfo()
  storageTimer = setInterval(fetchStorageInfo, 5000)
}

function stopTimers() {
  if (storageTimer) {
    clearInterval(storageTimer)
    storageTimer = null
  }
}

function handleVisibilityChange() {
  if (document.hidden) {
    stopTimers()
  } else {
    startTimers()
  }
}

onMounted(() => {
  timing('Home onMounted')
  fetchStaticInfo()
  fetchPerformanceMode()
  startTimers()
  document.addEventListener('visibilitychange', handleVisibilityChange)
})

onUnmounted(() => {
  stopTimers()
  document.removeEventListener('visibilitychange', handleVisibilityChange)
})
</script>

<template>
  <div class="p-6 h-full overflow-y-auto space-y-6 text-ink no-scrollbar">
    <!-- Row 1: 顶部 Banner -->
    <WelcomeBannerComp
      :cpu-temp="cpuTemp"
      :gpu-temp="gpuTemp"
      :active-mode-name="activeMode.name"
      :active-mode-icon="activeMode.icon"
    />

    <!-- 场景一键切换 -->
    <SceneSwitcherComp />

    <!-- 控制状态总览: 谁在接管 + 实际读数 + 最近异常 -->
    <ControlStatusComp />

    <!-- Row 2: 模式 & 监控 -->
    <div class="grid grid-cols-12 gap-3 h-[250px]">
      <PerformanceModeComp :modes="performanceModes" @change-mode="setMode" />
      <CoreMonitoringComp
        :cpu-usage="cpuUsage"
        :gpu-usage="gpuUsage"
        :cpu-temp="cpuTemp"
        :gpu-temp="gpuTemp"
      />
    </div>

    <!-- Row 3: 系统概览 & 实时运行趋势 (温度/转速/功耗 合并为一张图) -->
    <div class="grid grid-cols-12 gap-6 min-h-[320px]">
      <!-- 系统概览 -->
      <div class="col-span-4 glass-card p-6 flex flex-col">
        <h2 class="text-[15px] font-medium text-ink/90 mb-4">系统概览</h2>
        <div class="flex-1 flex flex-col justify-between">
          <div class="flex items-center gap-4">
            <div
              class="badge-blue w-8 h-8 rounded-full flex items-center justify-center text-blue-500"
            >
              <span
                class="icon-mask icon-tint-blue w-4 h-4"
                :style="{ WebkitMaskImage: `url(${imgCPU})`, maskImage: `url(${imgCPU})` }"
              ></span>
            </div>
            <div>
              <div class="text-xs text-ink/90">CPU</div>
              <div class="text-xs text-gray-500 mt-0.5">{{ sysCpuName }}</div>
            </div>
          </div>
          <div class="flex items-center gap-4">
            <div
              class="badge-green w-8 h-8 rounded-full flex items-center justify-center text-green-500"
            >
              <span
                class="icon-mask icon-tint-green w-4 h-4"
                :style="{ WebkitMaskImage: `url(${imgGPU})`, maskImage: `url(${imgGPU})` }"
              ></span>
            </div>
            <div>
              <div class="text-xs text-ink/90">GPU</div>
              <div class="text-xs text-gray-500 mt-0.5">{{ sysGpuName }}</div>
            </div>
          </div>
          <div class="flex items-center gap-4">
            <div
              class="badge-yellow w-8 h-8 rounded-full flex items-center justify-center text-yellow-500"
            >
              <icon-storage />
            </div>
            <div>
              <div class="text-xs text-ink/90">内存</div>
              <div class="text-xs text-gray-500 mt-0.5">{{ sysMemory }}</div>
            </div>
          </div>
          <div class="flex items-center gap-4">
            <div
              class="badge-red w-8 h-8 rounded-full flex items-center justify-center text-red-500"
            >
              <icon-computer />
            </div>
            <div>
              <div class="text-xs text-ink/90">系统</div>
              <div class="text-xs text-gray-500 mt-0.5">{{ sysOs }}</div>
            </div>
          </div>
        </div>
      </div>

      <!-- 实时运行趋势 (温度 / 风扇转速 / 功耗 合并为一张图) -->
      <div class="col-span-8 glass-card p-6 flex flex-col">
        <FanSpeedComp bare />
      </div>
    </div>

    <!-- Row 4: 存储与内存 (内存占用 + 各磁盘分区用量) -->
    <StorageMonitorComp :storage="storageInfo" />
  </div>
</template>

<style scoped>
.echarts {
  width: 100%;
  height: 100%;
}
</style>
