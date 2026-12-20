<script setup lang="ts">
import CpuDie from '@/components/common/CpuDie.vue'
import EditableValue from '@/components/common/EditableValue.vue'

import {computed, onMounted, ref, watch} from 'vue'
import {Message} from '@arco-design/web-vue'
import {CPU, type CpuInfo, type CpuTopologyInfo, Power, RyzenSmu} from '@/utils/bridge.ts'
import {useConfigStore} from '@/stores/config'
import {useSystemInfoStore} from '@/stores/systemInfo'
import type {CpuProfileDataType, CpuProfileEntryType} from '@/types/config'
import {CPU_PROFILE_DEFAULTS} from '@/constants'

const loading = ref(false)
const configStore = useConfigStore()
const systemInfoStore = useSystemInfoStore()


const cpuInfo = ref<CpuInfo | null>(null)
/** 物理核心按 CCD 分组的拓扑 (后端 GetLogicalProcessorInformationEx 探测) */
const coreTopology = ref<CpuTopologyInfo | null>(null)

onMounted(async () => {
  try {
    const res = await CPU.GetCpuInfo()
    if (res.Success) cpuInfo.value = res.Data
  } catch {
    // 桥接不可用时保持默认展示
  }
  try {
    const res = await CPU.GetCoreTopology()
    if (res.Success && res.Data) coreTopology.value = res.Data
  } catch {
    // 拓扑探测失败时退回单组平铺
  }
})

/**
 * 核心分组: 有 CCD 拓扑就按 CCD 渲染, 否则退回单组 (所有核心平铺)。
 * 每组内的核心编号保持全局编号 (与 SMU 分核编号一致), 不做组内重排。
 */
const coreGroups = computed(() => {
  const topo = coreTopology.value
  if (topo?.Groups?.length) {
    return topo.Groups.map((g) => ({
      name: g.Name,
      cores: g.Cores,
    }))
  }
  const total = cpuInfo.value?.Cores || 0
  return [
    {
      name: '核心组',
      cores: Array.from({ length: total }, (_, i) => i),
    },
  ]
})

/** 分组来源说明 (给用户看依据: Windows Die 拓扑 / L3 缓存域) */
const topologySourceText = computed(() => {
  const src = coreTopology.value?.Source
  if (src === 'die') return '按 Windows Die 拓扑分区'
  if (src === 'l3') return '按 L3 缓存域分区'
  return ''
})

// 使用 computed 来简化对配置项的访问，并确保响应性
const CPUData = computed(() => configStore.config?.Cpu)
const SmuData = computed(() => configStore.config?.Smu)
const cpuStats = computed(() => systemInfoStore.cpuStats)

/** 频率进度条基准: 固定 5.2 GHz, 不随当前档位 / 未应用设置跳变 */
const FREQ_BAR_BASE_MHZ = 5200

/** 实时状态进度条: 标签/取值文本/占比宽度/配色 */
const cpuMetrics = computed(() => {
  const s = cpuStats.value
  const pct = (v: number, max: number) => `${Math.min(Math.max(v / max, 0) * 100, 100)}%`
  const freq = s?.FrequencyMhz
  const volt = s?.Voltage
  const usage = s?.Usage
  const temp = s?.Temperature
  return [
    {
      label: '频率',
      text: freq != null ? (freq / 1000).toFixed(2) : '--',
      unit: freq != null ? 'GHz' : '',
      width: freq != null ? pct(freq, FREQ_BAR_BASE_MHZ) : '0%',
      barClass: 'bg-cyber-purple',
    },
    {
      label: '电压',
      text: volt != null ? volt.toFixed(3) : '--',
      unit: volt != null ? 'V' : '',
      width: volt != null ? pct(volt, 1.5) : '0%',
      barClass: 'bg-cyber-purple',
    },
    {
      label: '使用率',
      text: usage != null ? String(usage) : '--',
      unit: usage != null ? '%' : '',
      width: usage != null ? `${Math.min(Math.max(usage, 0), 100)}%` : '0%',
      barClass: 'bg-[#3B82F6]',
    },
    {
      label: '温度',
      text: temp != null ? String(temp) : '--',
      unit: temp != null ? '°C' : '',
      width: temp != null ? `${Math.min(Math.max(temp, 0), 100)}%` : '0%',
      barClass: 'bg-cyber-purple',
    },
  ]
})

// 分核心降压模式: 常规设置启用后, CO 滑条替换为提示, 应用时逐核心写入分核数值
const perCoreMode = computed(() => configStore.config?.App.CpuCurveOptimizerPerCore ?? false)

// 页面内部交互状态
const selectedProfile = ref('default')

/** 内置档位不可删除 (可改名) */
const PROTECTED_PROFILE_IDS = ['default', 'performance', 'saving']
function isBuiltinProfile(id: string) {
  return PROTECTED_PROFILE_IDS.includes(id)
}

const profiles = computed<CpuProfileEntryType[]>(() => CPUData.value?.Profiles ?? [])

// 兜底档位: 正常配置经后端 Normalize 后不会走到这里
const FALLBACK_PROFILE: CpuProfileEntryType = {
  Id: 'default',
  Name: '默认配置',
  ...CPU_PROFILE_DEFAULTS.Default,
}

// 当前选中档位（滑块直接绑定它；切换档位即切换绑定的数据源）
const activeProfile = computed<CpuProfileEntryType>(() => {
  const list = profiles.value
  return list.find((p) => p.Id === selectedProfile.value) ?? list[0] ?? FALLBACK_PROFILE
})

// 配置从后端重新加载后同步选中项 (如点击取消)
watch(
  () => CPUData.value?.CpuProfile,
  (id) => {
    if (id && profiles.value.some((p) => p.Id === id)) selectedProfile.value = id
  },
  {immediate: true},
)

// 切换档位：只改选中标记，界面滑块绑定的 activeProfile 随之指向该档位块
function selectProfile(id: string) {
  if (!profiles.value.some((p) => p.Id === id)) return
  selectedProfile.value = id
  if (CPUData.value) CPUData.value.CpuProfile = id
}

function profileSummary(p: CpuProfileEntryType) {
  return `${p.CpuLongPower}W / ${p.CpuShortPower}W · ${p.CpuTempWall}°C`
}

// --- 新建 / 改名 / 删除配置 ---
const profileModalVisible = ref(false)
const profileModalMode = ref<'new' | 'rename'>('new')
const profileNameInput = ref('')
const editingProfileId = ref('')
const profileSaving = ref(false)

function nextProfileName() {
  const names = new Set(profiles.value.map((p) => p.Name))
  let i = 1
  while (names.has(`自定义 ${i}`)) i++
  return `自定义 ${i}`
}

function openNewProfile() {
  profileModalMode.value = 'new'
  editingProfileId.value = ''
  profileNameInput.value = nextProfileName()
  profileModalVisible.value = true
}

function openRenameProfile(p: CpuProfileEntryType) {
  profileModalMode.value = 'rename'
  editingProfileId.value = p.Id
  profileNameInput.value = p.Name
  profileModalVisible.value = true
}

async function confirmProfileModal() {
  const cpu = CPUData.value
  if (!cpu) return
  const name = profileNameInput.value.trim()
  if (!name) {
    Message.warning('请输入配置名称')
    return
  }
  if (name.length > 20) {
    Message.warning('配置名称最多 20 个字符')
    return
  }
  const dup = cpu.Profiles.some(
    (p) => p.Name === name && !(profileModalMode.value === 'rename' && p.Id === editingProfileId.value),
  )
  if (dup) {
    Message.warning('配置名称已存在')
    return
  }
  profileSaving.value = true
  try {
    if (profileModalMode.value === 'new') {
      // 复制当前档位参数作为新配置起点
      const src = activeProfile.value
      let id = `custom-${Date.now().toString(36)}`
      while (cpu.Profiles.some((p) => p.Id === id)) id += 'x'
      const entry: CpuProfileEntryType = {
        Id: id,
        Name: name,
        CpuLongPower: src.CpuLongPower,
        CpuShortPower: src.CpuShortPower,
        CpuTempWall: src.CpuTempWall,
        CpuMaxFrequency: src.CpuMaxFrequency,
        CpuTurbo: src.CpuTurbo,
      }
      const prevProfile = cpu.CpuProfile
      const prevSelected = selectedProfile.value
      cpu.Profiles.push(entry)
      selectedProfile.value = id
      cpu.CpuProfile = id
      profileModalVisible.value = false
      const saveRes = await configStore.saveConfig()
      if (!saveRes?.Success) {
        // 保存失败回滚, 避免界面与磁盘不一致
        const idx = cpu.Profiles.findIndex((p) => p.Id === id)
        if (idx >= 0) cpu.Profiles.splice(idx, 1)
        cpu.CpuProfile = prevProfile
        selectedProfile.value = prevSelected
        Message.error(saveRes?.Message || '新建配置保存失败')
        return
      }
      Message.success(`已新建配置「${name}」，复制了当前参数`)
    } else {
      const p = cpu.Profiles.find((x) => x.Id === editingProfileId.value)
      if (!p) return
      if (p.Name === name) {
        profileModalVisible.value = false
        return
      }
      const oldName = p.Name
      p.Name = name
      profileModalVisible.value = false
      const saveRes = await configStore.saveConfig()
      if (!saveRes?.Success) {
        p.Name = oldName
        Message.error(saveRes?.Message || '改名保存失败')
        return
      }
      Message.success(`已改名为「${name}」`)
    }
  } finally {
    profileSaving.value = false
  }
}

async function removeProfile(p: CpuProfileEntryType) {
  const cpu = CPUData.value
  if (!cpu) return
  if (isBuiltinProfile(p.Id)) {
    Message.warning('内置配置不可删除')
    return
  }
  if (cpu.Profiles.length <= 1) {
    Message.warning('至少保留一个配置')
    return
  }
  const idx = cpu.Profiles.findIndex((x) => x.Id === p.Id)
  if (idx < 0) return
  const prevProfile = cpu.CpuProfile
  const prevSelected = selectedProfile.value
  cpu.Profiles.splice(idx, 1)
  if (cpu.CpuProfile === p.Id || selectedProfile.value === p.Id) {
    const next = cpu.Profiles[0]
    if (next) {
      selectedProfile.value = next.Id
      cpu.CpuProfile = next.Id
    }
  }
  const saveRes = await configStore.saveConfig()
  if (!saveRes?.Success) {
    cpu.Profiles.splice(idx, 0, p)
    cpu.CpuProfile = prevProfile
    selectedProfile.value = prevSelected
    Message.error(saveRes?.Message || '删除配置保存失败')
    return
  }
  Message.success(`已删除配置「${p.Name}」`)
}

// 统一应用逻辑: best-effort——单步失败记录并继续, 最后保存配置并汇总结果。
// 不做"全有全无": 单点失败(如 SMU 邮箱异常)不应让已生效的功耗/温度设置整体丢失配置。
async function handleApplyAll() {
  if (!CPUData.value || !activeProfile.value) return
  const p = activeProfile.value
  // 提交前校验参数合法性, 避免固件忽略或异常
  if (p.CpuLongPower < 30 || p.CpuLongPower > 255 || p.CpuShortPower < 30 || p.CpuShortPower > 255) {
    Message.error('功耗限制需在 30~255 W 之间')
    return
  }
  if (p.CpuLongPower > p.CpuShortPower) {
    Message.error('长时功耗 PL1 不能大于短时功耗 PL2')
    return
  }
  if (p.CpuTempWall < 60 || p.CpuTempWall > 105) {
    Message.error('温度墙需在 60~105 °C 之间')
    return
  }
  if (p.CpuMaxFrequency < 1000 || p.CpuMaxFrequency > 5400) {
    Message.error('最大睿频需在 1000~5400 MHz 之间')
    return
  }
  if (p.CpuMaxFrequency > 5200) {
    Message.warning('最大睿频超过 5200 MHz（7845HX 标称睿频），可能超出硬件规格并被固件忽略')
  }
  loading.value = true
  try {
    const failures: string[] = []
    // 1. 设置长时功耗限制 (PL1)
    const longPowerRes = await CPU.SetCpuLongPower(activeProfile.value.CpuLongPower)
    if (!longPowerRes.Success) {
      failures.push(longPowerRes.Message || '长时功耗限制设置失败')
    }
    // 2. 设置短时功耗限制 (PL2)
    const shortPowerRes = await CPU.SetCpuShortPower(activeProfile.value.CpuShortPower)
    if (!shortPowerRes.Success) {
      failures.push(shortPowerRes.Message || '短时功耗限制设置失败')
    }
    // 3. 设置温度墙
    const tempWallRes = await CPU.SetCPUTempWall(activeProfile.value.CpuTempWall)
    if (!tempWallRes.Success) {
      failures.push(tempWallRes.Message || '温度墙设置失败')
    }
    // 4. 设置最大频率
    const maxFreqRes = await Power.SetCPUMaxFrequency(activeProfile.value.CpuMaxFrequency)
    if (!maxFreqRes.Success) {
      failures.push(maxFreqRes.Message || '最大频率设置失败')
    }
    // 5. 设置睿频开关
    const turboRes = activeProfile.value.CpuTurbo
      ? await Power.EnableTurbo()
      : await Power.DisableTurbo()
    if (!turboRes.Success) {
      failures.push(turboRes.Message || (activeProfile.value.CpuTurbo ? '睿频开启失败' : '睿频关闭失败'))
    }
    // 6. 核心电压偏移: 分核模式下逐核心写入已保存的分核数值 (列表为空则跳过), 否则保持全核偏移
    //    分核失败只汇总计数, 不逐核 toast, 避免十几核时消息刷屏
    if (configStore.config?.Smu) {
      if (perCoreMode.value) {
        const perCore = configStore.config.Smu.CurveOptimizerPerCore
        let failedCores = 0
        let firstError = ''
        for (let i = 0; i < perCore.length; i++) {
          const curveRes = await RyzenSmu.SetCurveOptimizerPerCore(i, perCore[i] ?? 0)
          if (!curveRes.Success) {
            failedCores++
            if (!firstError) firstError = curveRes.Message || `核心 ${i} 电压偏移设置失败`
          }
        }
        if (failedCores > 0) {
          failures.push(`${failedCores} 个核心电压偏移失败 (${firstError})`)
        }
      } else {
        const curveRes = await RyzenSmu.SetCurveOptimizerAll(configStore.config.Smu.CurveOptimizerAll)
        if (!curveRes.Success) {
          failures.push(curveRes.Message || '核心电压偏移设置失败')
        }
      }
    }

    // 7. 保存主配置（含当前档位块参数与选中档位，供开机自启等使用）。
    //    无论单项成败都保存: 已生效项的配置不因个别失败而整体丢失。
    const saveRes = await configStore.saveConfig()
    if (!saveRes?.Success) {
      Message.error(saveRes?.Message || '设置保存失败')
      return
    }

    if (failures.length === 0) {
      Message.success('设置应用成功')
    } else {
      Message.warning(`配置已保存，${failures.length} 项应用失败：${failures.join('；')}`)
    }
  } catch {
    Message.error('应用设置失败，请检查桥接服务。')
  } finally {
    loading.value = false
  }
}

// 重置当前选中档位的出厂默认参数 (不切换档位)
function defaultForProfile(id: string): CpuProfileDataType {
  const map: Record<string, CpuProfileDataType> = {
    default: CPU_PROFILE_DEFAULTS.Default,
    performance: CPU_PROFILE_DEFAULTS.Performance,
    saving: CPU_PROFILE_DEFAULTS.Saving,
    custom: CPU_PROFILE_DEFAULTS.Custom,
  }
  return map[id] ?? CPU_PROFILE_DEFAULTS.Custom
}

async function handleReset() {
  if (!CPUData.value) return
  const p = activeProfile.value
  Object.assign(p, defaultForProfile(p.Id))
  try {
    const saveRes = await configStore.saveConfig()
    if (saveRes?.Success) {
      Message.info(`「${p.Name}」参数已恢复为出厂默认`)
    } else {
      Message.error(saveRes?.Message || '重置值保存失败')
    }
  } catch {
    Message.error('重置值保存失败')
  }
}

// 取消修改：强制从后端重新加载原始配置
async function handleCancel() {
  try {
    await configStore.fetchConfig(true)
    if (CPUData.value?.CpuProfile) selectedProfile.value = CPUData.value.CpuProfile
    Message.info('已取消修改')
  } catch {
    Message.error('重新加载配置失败')
  }
}
</script>

<template>
  <div v-if="CPUData" class="h-full overflow-y-auto text-ink p-6 no-scrollbar">
    <div class="max-w-[1300px] mx-auto flex flex-col lg:flex-row gap-6">
      <!-- ==================== 左/中：CPU 设置区域 ==================== -->
      <div class="flex-1 space-y-6">
        <!-- 头部标题 -->
        <div>
          <h1 class="text-2xl font-bold tracking-wide">CPU 设置</h1>
          <p class="text-[13px] text-gray-500 mt-1">调整 CPU 的性能参数，发挥处理器最佳性能。</p>
        </div>

        <!-- 1. CPU 配置文件 -->
        <div
          class="panel-card"
        >
          <div class="flex justify-between items-center mb-4">
            <h2 class="text-[13px] font-semibold text-gray-300">CPU 配置文件</h2>
            <span class="text-[11px] text-gray-500">悬停卡片可改名 / 删除</span>
          </div>

          <div class="grid grid-cols-2 md:grid-cols-4 gap-3">
            <div
              v-for="p in profiles"
              :key="p.Id"
              :class="[
                'group border rounded-xl p-4 cursor-pointer transition duration-300 flex flex-col justify-between h-[96px]',
                selectedProfile === p.Id
                  ? 'profile-active border-cyber-purple bg-panel-active shadow-[0_0_15px_rgba(138,43,226,0.25)]'
                  : 'border-ink/[0.05] bg-panel hover:border-ink/10',
              ]"
              @click="selectProfile(p.Id)"
            >
              <div class="flex items-start justify-between gap-1">
                <span
                  class="text-xs font-semibold truncate min-w-0"
                  :class="selectedProfile === p.Id ? 'text-ink' : 'text-gray-300'"
                  :title="p.Name"
                  >{{ p.Name }}</span
                >
                <div
                  class="flex items-center gap-0.5 shrink-0 opacity-0 group-hover:opacity-100 focus-within:opacity-100 transition-opacity"
                >
                  <button
                    class="w-5 h-5 flex items-center justify-center rounded text-gray-500 hover:text-ink hover:bg-ink/[0.07] transition-colors"
                    title="重命名"
                    @click.stop="openRenameProfile(p)"
                  >
                    <svg class="w-3 h-3" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                      <path
                        stroke-linecap="round"
                        stroke-linejoin="round"
                        stroke-width="2"
                        d="M15.232 5.232l3.536 3.536M4 20h4l10.5-10.5a2.5 2.5 0 00-3.536-3.536L4.5 16.5V20z"
                      />
                    </svg>
                  </button>
                  <button
                    v-if="!isBuiltinProfile(p.Id)"
                    class="w-5 h-5 flex items-center justify-center rounded text-rose-400/80 hover:text-rose-400 hover:bg-rose-500/10 transition-colors"
                    title="删除"
                    @click.stop="removeProfile(p)"
                  >
                    <svg class="w-3 h-3" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                      <path
                        stroke-linecap="round"
                        stroke-linejoin="round"
                        stroke-width="2"
                        d="M6 7h12M9 7V5a1 1 0 011-1h4a1 1 0 011 1v2m-8 0l1 12a1 1 0 001 1h6a1 1 0 001-1l1-12"
                      />
                    </svg>
                  </button>
                </div>
              </div>
              <span class="text-[11px] text-gray-500 font-mono truncate">{{ profileSummary(p) }}</span>
            </div>

            <!-- 新建配置 -->
            <button
              class="border border-dashed border-ink/15 rounded-xl p-4 flex flex-col items-center justify-center gap-1 h-[96px] text-gray-500 hover:text-ink hover:border-ink/30 hover:bg-ink/[0.02] transition-colors"
              title="复制当前配置的参数新建一个配置"
              @click="openNewProfile"
            >
              <svg class="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M12 5v14m-7-7h14" />
              </svg>
              <span class="text-[11px] font-medium">新建配置</span>
            </button>
          </div>
        </div>

        <!-- 2. 核心设置 -->
        <div
          class="panel-card space-y-6"
        >
          <h2 class="text-[13px] font-semibold text-gray-300">核心设置</h2>

          <div class="space-y-6">
            <!-- 长时功耗限制 (PL1) -->
            <div class="space-y-2">
              <div class="flex justify-between items-center text-xs">
                <span class="text-gray-300 flex items-center gap-1"
                  >长时功耗限制 (PL1)
                  <span
                    class="text-gray-500 cursor-pointer text-[10px] hover:text-gray-300"
                    title="长时功耗限制：CPU 持续负载下长期维持的功耗上限 (PPT Limit)"
                    >ⓘ</span
                  ></span
                >
                <EditableValue
                  v-model="activeProfile.CpuLongPower"
                  :max="255"
                  :min="30"
                  class="text-purple-400 font-medium font-mono"
                  unit="W"
                />
              </div>
              <a-slider v-model="activeProfile.CpuLongPower" :min="30" :max="255" class="w-full" />
            </div>

            <!-- 短时功耗限制 (PL2) -->
            <div class="space-y-2">
              <div class="flex justify-between items-center text-xs">
                <span class="text-gray-300 flex items-center gap-1"
                  >短时功耗限制 (PL2)
                  <span
                    class="text-gray-500 cursor-pointer text-[10px] hover:text-gray-300"
                    title="短时功耗限制：CPU 短时爆发负载可达到的功耗上限，应不低于 PL1"
                    >ⓘ</span
                  ></span
                >
                <EditableValue
                  v-model="activeProfile.CpuShortPower"
                  :max="255"
                  :min="30"
                  class="text-purple-400 font-medium font-mono"
                  unit="W"
                />
              </div>
              <a-slider v-model="activeProfile.CpuShortPower" :min="30" :max="255" class="w-full" />
            </div>

            <!-- 核心电压偏移 (Curve Optimizer): 启用分核降压后替换为文本提示, 应用时逐核心写入 -->
            <div class="space-y-2">
              <div class="flex justify-between items-center text-xs">
                <span class="text-gray-300 flex items-center gap-1"
                  >核心电压偏移 (CO)
                  <span
                    class="text-gray-500 cursor-pointer text-[10px] hover:text-gray-300"
                    title="Curve Optimizer 核心电压偏移：负值降压降温、正值加压超频，范围 -50~50"
                    >ⓘ</span
                  ></span
                >
                <EditableValue
                  v-if="SmuData && !perCoreMode"
                  v-model="SmuData.CurveOptimizerAll"
                  :max="50"
                  :min="-50"
                  class="text-purple-400 font-medium font-mono"
                />
              </div>
              <a-slider
                v-if="SmuData && !perCoreMode"
                v-model="SmuData.CurveOptimizerAll"
                :min="-50"
                :max="50"
                class="w-full"
              />
              <div
                v-else-if="SmuData"
                class="text-[11px] text-gray-500 leading-relaxed bg-ink/[0.02] border border-ink/[0.04] rounded-lg px-3 py-2.5"
              >
                已启用分核心降压：应用设置时将逐核心写入【Ryzen SMU】页面中保存的分核心 Curve
                Optimizer 数值
              </div>
            </div>

            <!-- CPU 温度墙 -->
            <div class="space-y-2">
              <div class="flex justify-between items-center text-xs">
                <span class="text-gray-300 flex items-center gap-1"
                  >CPU 温度墙
                  <span
                    class="text-gray-500 cursor-pointer text-[10px] hover:text-gray-300"
                    title="CPU 温度达到该值时触发降频限温，范围 60~105 °C"
                    >ⓘ</span
                  ></span
                >
                <EditableValue
                  v-model="activeProfile.CpuTempWall"
                  :max="105"
                  :min="60"
                  class="text-purple-400 font-medium font-mono"
                  unit="°C"
                />
              </div>
              <a-slider v-model="activeProfile.CpuTempWall" :min="60" :max="105" class="w-full" />
            </div>

            <!-- 最大睿频频率 -->
            <div class="space-y-2">
              <div class="flex justify-between items-center text-xs">
                <span class="text-gray-300 flex items-center gap-1"
                  >最大睿频频率
                  <span
                    class="text-gray-500 cursor-pointer text-[10px] hover:text-gray-300"
                    title="CPU 最高运行频率上限；调低可降低功耗与温度"
                    >ⓘ</span
                  ></span
                >
                <EditableValue
                  v-model="activeProfile.CpuMaxFrequency"
                  :max="5400"
                  :min="1000"
                  :precision="1"
                  :scale="0.001"
                  :step="100"
                  class="text-purple-400 font-medium font-mono"
                  unit="GHz"
                />
              </div>
              <a-slider
                v-model="activeProfile.CpuMaxFrequency"
                :min="1000"
                :max="5400"
                :step="100"
                class="w-full"
              />
            </div>
          </div>
        </div>
        <!-- 3. 底部全局控制栏 -->
        <div class="flex justify-between items-center pt-2">
          <button
            class="flex items-center gap-2 text-xs text-gray-400 hover:text-ink border border-ink/10 hover:border-ink/20 bg-ink/[0.02] hover:bg-ink/[0.05] px-4 py-2 rounded-lg transition-colors"
            @click="handleReset"
          >
            <!-- 刷新旋转小图标 -->
            <svg class="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
              <path
                stroke-linecap="round"
                stroke-linejoin="round"
                stroke-width="2"
                d="M4 4v5h.582m15.356 2A8.001 8.001 0 1121.21 7.89M9 11l3-3 3 3m-3-3v12"
              />
            </svg>
            重置
          </button>

          <div class="flex gap-3">
            <button
              class="text-xs text-gray-400 hover:text-ink border border-ink/5 bg-transparent hover:bg-ink/[0.03] px-5 py-2 rounded-lg transition-colors"
              @click="handleCancel"
            >
              取消
            </button>
            <button
              :disabled="loading"
              class="text-xs font-medium text-white bg-gradient-to-r from-purple-700 to-indigo-600 hover:from-purple-600 hover:to-indigo-500 disabled:opacity-50 px-6 py-2 rounded-lg transition shadow-[0_0_15px_rgba(138,43,226,0.3)]"
              @click="handleApplyAll"
            >
              {{ loading ? '应用中...' : '应用' }}
            </button>
          </div>
        </div>
      </div>

      <!-- ==================== 右侧：信息与说明栏 ==================== -->
      <div class="w-full lg:w-[360px] shrink-0 space-y-6 lg:pt-[115px]">
        <!-- 1. CPU 信息卡片 -->
        <div
          class="panel-card"
        >
          <h2 class="text-[13px] font-semibold text-gray-300 mb-4">CPU 信息</h2>
          <div class="flex items-center gap-4 h-[96px]">
            <!-- 高保真 3D 芯片矢量线稿 (CpuDie) -->
            <div
              class="w-16 h-16 bg-ink/[0.02] border border-ink/[0.05] rounded-xl flex items-center justify-center relative"
            >
              <CpuDie />
            </div>

            <div class="space-y-1 text-[11px] text-gray-400">
              <div class="text-[13px] font-bold text-ink">
                {{ cpuInfo?.Name || 'Unknown CPU' }}
              </div>
              <div>{{ cpuInfo?.Cores || 0 }} 核心 / {{ cpuInfo?.Threads || 0 }} 线程</div>
              <div>
                基础频率
                {{ cpuInfo?.BaseFreqMhz ? (cpuInfo.BaseFreqMhz / 1000).toFixed(1) : 0 }} GHz
              </div>
            </div>
          </div>
        </div>

        <!-- 2. 实时状态卡片 -->
        <div
          class="panel-card space-y-4"
        >
          <h2 class="text-[13px] font-semibold text-gray-300">实时状态</h2>

          <div class="space-y-3.5">
            <div v-for="m in cpuMetrics" :key="m.label" class="space-y-1.5">
              <div class="flex justify-between text-[11px]">
                <span class="text-gray-400">{{ m.label }}</span>
                <span class="text-ink font-mono font-medium">{{ m.text }} {{ m.unit }}</span>
              </div>
              <div class="h-1.5 bg-ink/[0.03] rounded-full overflow-hidden">
                <div :class="m.barClass" :style="{ width: m.width }" class="h-full"></div>
              </div>
            </div>
          </div>
        </div>

        <!-- 3. 核心分布卡片 (按 CCD 自动分区) -->
        <div
          class="panel-card space-y-3.5"
        >
          <div class="flex justify-between items-center">
            <h2 class="text-[13px] font-semibold text-gray-300">核心分布</h2>
            <span
              v-if="topologySourceText"
              class="text-[10px] text-gray-500"
              :title="topologySourceText"
            >
              {{ topologySourceText }}
            </span>
          </div>

          <div class="space-y-3">
            <!-- 每个 CCD 一个分区 -->
            <div v-for="group in coreGroups" :key="group.name" class="space-y-1.5">
              <div class="flex items-center gap-2">
                <span class="text-[10px] font-semibold text-purple-400">{{ group.name }}</span>
                <span class="text-[10px] text-gray-500">{{ group.cores.length }} 核</span>
                <span class="flex-1 h-px bg-ink/[0.06]"></span>
              </div>
              <div class="grid grid-cols-6 gap-1.5">
                <div
                  v-for="c in group.cores"
                  :key="'core' + c"
                  class="core-tile bg-purple-950/20 border border-purple-500/25 rounded-lg py-2 text-center"
                >
                  <div class="text-[8px] text-purple-400 leading-none">C</div>
                  <div class="text-xs text-purple-300 font-bold font-mono mt-0.5">
                    {{ String(c).padStart(2, '0') }}
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>

        <!-- 4. 说明卡片 -->
        <div
          class="panel-card space-y-2.5"
        >
          <h2 class="text-[13px] font-semibold text-gray-300">说明</h2>
          <div class="text-[11px] text-gray-500 leading-relaxed space-y-2">
            <p>功耗限制决定了 CPU 可持续运行的最大功耗。</p>
            <p>电压偏移可在保证稳定性的前提下降低功耗和温度。</p>
            <p>修改设置后请点击“应用”以生效。</p>
          </div>
        </div>
      </div>
    </div>

    <!-- 新建 / 重命名配置弹窗 -->
    <a-modal
      v-model:visible="profileModalVisible"
      :title="profileModalMode === 'new' ? '新建 CPU 配置' : '重命名配置'"
      :mask-closable="false"
      :ok-loading="profileSaving"
      @ok="confirmProfileModal"
    >
      <div class="space-y-3">
        <p class="text-[11px] text-gray-500">
          {{
            profileModalMode === 'new'
              ? '将复制当前选中配置的参数作为起点，新建后可继续调整。'
              : '仅修改显示名称，不影响已保存的参数。'
          }}
        </p>
        <a-input
          v-model="profileNameInput"
          placeholder="配置名称（最多 20 字）"
          :max-length="20"
          show-word-limit
          allow-clear
          @press-enter="confirmProfileModal"
        />
      </div>
    </a-modal>
  </div>
  <div v-else class="flex items-center justify-center h-full">
    <a-spin dot />
  </div>
</template>

<style lang="scss" scoped>

/* 浅色下选中配置卡片: 淡灰底 + 灰边框, 不发光(深色保持紫调, 见模板类) */
[data-theme='light'] .profile-active {
  border-color: rgba(13, 14, 21, 0.16);
  box-shadow: none;
}

/* 浅色下核心分布磁贴: 淡灰底 + 灰边框 + 灰字(深色保持紫调) */
[data-theme='light'] .core-tile {
  background-color: rgba(13, 14, 21, 0.04);
  border-color: rgba(13, 14, 21, 0.1);
}
[data-theme='light'] .core-tile .text-purple-400 {
  color: #64708a;
}
[data-theme='light'] .core-tile .text-purple-300 {
  color: #454d61;
}
</style>
