<script setup lang="ts">
import {computed, onMounted, onUnmounted, ref} from 'vue'
import {Message, Modal} from '@arco-design/web-vue'
import {Battery, Maintenance, Sensor, Telemetry} from '@/utils/bridge'
import {useConfigStore} from '@/stores/config'
import type {
  BatteryHistoryType,
  CoreSensorType,
  HardwareSensorGroupType,
  HardwareSensorReadingType,
  MemoryModuleType,
  PhysicalDiskType,
  SensorSnapshotType,
  TelemetryHistoryType,
  TelemetrySampleType,
} from '@/types/config'

const configStore = useConfigStore()
const snapshot = ref<SensorSnapshotType | null>(null)
const telemetry = ref<TelemetryHistoryType | null>(null)
const batteryHistory = ref<BatteryHistoryType | null>(null)
const error = ref('')
let timer: ReturnType<typeof setInterval> | null = null
let batteryTimer: ReturnType<typeof setInterval> | null = null
let disposing = false

async function loadSnapshot() {
  try {
    const res = await Sensor.GetSnapshot()
    if (res.Success && res.Data) {
      snapshot.value = res.Data
      error.value = ''
    } else {
      error.value = res.Message || '读取传感器失败'
    }
  } catch (e) {
    error.value = e instanceof Error ? e.message : '读取传感器失败'
  }
}

async function loadTelemetry() {
  try {
    const res = await Telemetry.GetHistory()
    if (res.Success && res.Data) telemetry.value = res.Data
  } catch {
    /* 忽略 */
  }
}

async function loadBatteryHistory() {
  try {
    const res = await Battery.GetBatteryHistory()
    if (res.Success && res.Data) batteryHistory.value = res.Data
  } catch {
    /* 忽略 */
  }
}

// 上一轮还没返回就跳过本轮, 避免 LHM 预热时请求堆积
let refreshing = false
async function refreshAll() {
  if (refreshing) return
  refreshing = true
  try {
    await Promise.all([loadSnapshot(), loadTelemetry()])
  } finally {
    refreshing = false
  }
}

function fmtBytes(v: number | undefined) {
  if (!v || v <= 0) return '0 GB'
  if (v >= 1024 ** 3) return `${(v / 1024 ** 3).toFixed(1)} GB`
  if (v >= 1024 ** 2) return `${(v / 1024 ** 2).toFixed(0)} MB`
  return `${Math.round(v / 1024)} KB`
}

const telCfg = computed(() => configStore.config?.Telemetry)
async function saveTelCfg(patch: Record<string, unknown>) {
  if (!telCfg.value) return
  Object.assign(telCfg.value, patch)
  const res = await configStore.saveConfig()
  if (!res?.Success) Message.error(res?.Message || '保存失败')
}

const cores = computed<CoreSensorType[]>(() => snapshot.value?.Cpu.CoreSensors ?? [])
const cpu = computed(() => snapshot.value?.Cpu ?? null)
const gpu = computed(() => snapshot.value?.Gpu ?? null)
const storage = computed(() => snapshot.value?.Storage ?? null)
const memory = computed(() => storage.value?.Memory ?? null)
const memoryModules = computed<MemoryModuleType[]>(() => snapshot.value?.MemoryModules ?? [])
const physicalDisks = computed<PhysicalDiskType[]>(() => snapshot.value?.PhysicalDisks ?? [])
const extGroups = computed<HardwareSensorGroupType[]>(() => snapshot.value?.HardwareSensors ?? [])
const gpuExtGroups = computed(() => extGroups.value.filter((g) => g.Category === 'Gpu'))
const storageExtGroups = computed(() => extGroups.value.filter((g) => g.Category === 'Storage'))
const otherExtGroups = computed(() =>
  extGroups.value.filter((g) => g.Category !== 'Gpu' && g.Category !== 'Storage'),
)
const health = computed(() => snapshot.value?.BatteryHealth ?? null)
const power = computed(() => snapshot.value?.Power ?? null)
const threshold = computed(() => snapshot.value?.ChargeThreshold)

const CATEGORY_LABELS: Record<string, string> = {
  Motherboard: '主板',
  Controller: 'EC 控制器',
  EmbeddedController: 'EC 控制器',
  Memory: '内存',
  Battery: '电池',
}

function fmtSensor(s: HardwareSensorReadingType): string {
  const v = s.Value
  switch (s.Type) {
    case 'Temperature':
      return `${v.toFixed(1)} °C`
    case 'Load':
    case 'Level':
    case 'Control':
      return `${Math.round(v)} %`
    case 'Fan':
      return `${Math.round(v)} RPM`
    case 'Clock':
      return v >= 1000 ? `${(v / 1000).toFixed(2)} GHz` : `${Math.round(v)} MHz`
    case 'Power':
      return `${v.toFixed(1)} W`
    case 'Voltage':
      return `${v.toFixed(3)} V`
    case 'Factor':
      return `x${v.toFixed(2)}`
    case 'Throughput':
      return v >= 1024 * 1024
        ? `${(v / (1024 * 1024)).toFixed(1)} MB/s`
        : `${Math.round(v / 1024)} KB/s`
    default:
      return `${v}`
  }
}

function fmtGbFromMb(mb: number) {
  if (!mb || mb <= 0) return '--'
  return mb >= 1024 ? `${(mb / 1024).toFixed(2)} GB` : `${Math.round(mb)} MB`
}

const batteryPowerW = computed(() => {
  const items = batteryHistory.value?.Items ?? []
  if (items.length > 0) return items[items.length - 1]!.PowerW
  const h = health.value
  if (!h) return 0
  if (h.ChargeRateMw > 0) return Math.round(h.ChargeRateMw) / 1000
  if (h.DischargeRateMw > 0) return -Math.round(h.DischargeRateMw) / 1000
  return 0
})

// ---------- 遥测图表 ----------
const MAX_POINTS = 150
const telSamples = computed<TelemetrySampleType[]>(() => {
  const all = telemetry.value?.Samples ?? []
  return all.length > MAX_POINTS ? all.slice(all.length - MAX_POINTS) : all
})

function pathFor(values: number[], max: number, w = 560, h = 110) {
  if (values.length === 0) return ''
  const safeMax = Math.max(1, max)
  const n = values.length
  return values
    .map((v, i) => {
      const x = n <= 1 ? w : (i / (n - 1)) * w
      const y = h - Math.min(1, Math.max(0, v / safeMax)) * h
      return `${i === 0 ? 'M' : 'L'}${x.toFixed(1)},${y.toFixed(1)}`
    })
    .join(' ')
}

const cpuTemps = computed(() => telSamples.value.map((s) => s.CpuTemp))
const gpuTemps = computed(() => telSamples.value.map((s) => s.GpuTemp))
const cpuPowers = computed(() => telSamples.value.map((s) => s.CpuPower))
const gpuPowers = computed(() => telSamples.value.map((s) => s.GpuPower))

const tempMax = computed(() => {
  const peak = Math.max(0, ...cpuTemps.value, ...gpuTemps.value)
  return Math.max(80, Math.ceil((peak + 5) / 10) * 10)
})
const powerMax = computed(() => {
  const arr = cpuPowers.value
  const latestCpu = arr.length > 0 ? arr[arr.length - 1]! : 0
  const peak = Math.max(0, ...cpuPowers.value, ...gpuPowers.value, latestCpu)
  return Math.max(100, Math.ceil((peak * 1.15) / 10) * 10)
})

const tempPaths = computed(() => ({
  cpu: pathFor(cpuTemps.value, tempMax.value),
  gpu: pathFor(gpuTemps.value, tempMax.value),
}))
const powerPaths = computed(() => ({
  cpu: pathFor(cpuPowers.value, powerMax.value),
  gpu: pathFor(gpuPowers.value, powerMax.value),
}))

const latestTel = computed(() => {
  const arr = telSamples.value
  return arr.length > 0 ? arr[arr.length - 1]! : null
})
const maxStress = computed(() => {
  const s = telSamples.value
  if (s.length === 0) return {cpuTemp: 0, gpuTemp: 0, cpuPower: 0, gpuPower: 0}
  return {
    cpuTemp: Math.max(...s.map((x) => x.CpuTemp)),
    gpuTemp: Math.max(...s.map((x) => x.GpuTemp)),
    cpuPower: Math.max(...s.map((x) => x.CpuPower)),
    gpuPower: Math.max(...s.map((x) => x.GpuPower)),
  }
})

async function exportTelemetry() {
  try {
    const res = await Telemetry.ExportCsv()
    if (res.Success) Message.success(`遥测已导出：${res.Data ?? ''}`)
    else Message.warning(res.Message || '没有可导出的遥测数据')
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '导出失败')
  }
}

function clearTelemetry() {
  Modal.warning({
    title: '清空遥测记录',
    content: '将清除当前内存中的全部遥测采样，无法恢复。',
    hideCancel: false,
    okText: '清空',
    cancelText: '取消',
    onOk: async () => {
      await Telemetry.Clear()
      await loadTelemetry()
      Message.info('遥测记录已清空')
    },
  })
}

async function exportBatteryHistory() {
  const items = batteryHistory.value?.Items ?? []
  if (items.length === 0) {
    Message.warning('还没有电池历史记录（有电池且运行一段时间后会自动记录）')
    return
  }
  const header =
    '时间,电量(%),电源,功率(W),电流(A),电压(V),健康度估算(%),当前满充容量(mWh),设计容量(mWh),循环次数'
  const lines = items.map((p) =>
    [
      p.Time,
      p.Soc,
      p.OnAc ? 'AC' : '电池',
      p.PowerW,
      p.CurrentA,
      p.VoltageV,
      p.HealthPercent,
      p.FullMWh,
      p.DesignedMWh,
      p.CycleCount,
    ].join(','),
  )
  try {
    const res = await Maintenance.ExportCsv('battery-history', [header, ...lines].join('\n'))
    if (res.Success) Message.success(`电池历史已导出：${res.Data ?? ''}`)
    else Message.error(res.Message || '导出失败')
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '导出失败')
  }
}

async function clearBatteryHistory() {
  Modal.warning({
    title: '清空电池历史',
    content: '将清除已保存的电池/供电历史记录文件（battery-history.json），无法恢复。',
    hideCancel: false,
    okText: '清空',
    cancelText: '取消',
    onOk: async () => {
      await Battery.ClearBatteryHistory()
      await loadBatteryHistory()
      Message.info('电池历史已清空')
    },
  })
}

onMounted(() => {
  void refreshAll()
  void loadBatteryHistory()
  timer = setInterval(() => {
    if (!disposing) void refreshAll()
  }, 2000)
  batteryTimer = setInterval(() => {
    if (!disposing) void loadBatteryHistory()
  }, 30000)
})

onUnmounted(() => {
  disposing = true
  if (timer) clearInterval(timer)
  if (batteryTimer) clearInterval(batteryTimer)
})
</script>

<template>
  <div class="p-6 h-full overflow-y-auto space-y-5 text-ink no-scrollbar">
    <div class="max-w-[1300px] mx-auto space-y-5">
      <!-- 标题 -->
      <div class="flex items-end justify-between gap-4">
        <div>
          <h1 class="text-2xl font-bold tracking-wide">传感器</h1>
          <p class="text-[13px] text-gray-500 mt-1">
            实时读取 CPU / GPU / 内存 / 硬盘 / 供电 传感器与后台遥测记录
          </p>
        </div>
        <div class="text-[11px] text-gray-500 font-mono text-right">
          <span v-if="snapshot">刷新 {{ snapshot.Timestamp }} · 已运行 {{ snapshot.Uptime }}</span>
          <span v-if="error" class="text-rose-400 ml-2">{{ error }}</span>
        </div>
      </div>

      <!-- 概览卡片 -->
      <div class="grid grid-cols-2 lg:grid-cols-5 gap-3">
        <div class="panel-card !p-4 space-y-1">
          <div class="text-[10px] text-gray-500">CPU 温度</div>
          <div class="text-xl font-bold font-mono text-purple-400">
            {{ snapshot?.Cpu.Temperature || '--' }}<span class="text-xs text-gray-500 ml-1">°C</span>
          </div>
          <div class="text-[10px] text-gray-500">
            封装 {{ snapshot?.Cpu.PackagePower || 0 }} W · {{ snapshot?.Cpu.TemperatureSource || '无' }}
          </div>
        </div>
        <div class="panel-card !p-4 space-y-1">
          <div class="text-[10px] text-gray-500">GPU 温度 / 功耗</div>
          <div class="text-xl font-bold font-mono text-emerald-400">
            {{ snapshot?.Gpu.Temperature || '--' }}<span class="text-xs text-gray-500 ml-1">°C</span>
          </div>
          <div class="text-[10px] text-gray-500">
            {{ snapshot?.Gpu.PowerW || 0 }} W · 风扇 {{ snapshot?.Gpu.FanRpm || 0 }} RPM
          </div>
        </div>
        <div class="panel-card !p-4 space-y-1">
          <div class="text-[10px] text-gray-500">CPU 频率 / 使用率</div>
          <div class="text-xl font-bold font-mono text-sky-400">
            {{ snapshot ? (snapshot.Cpu.FrequencyMhz / 1000).toFixed(2) : '--' }}
            <span class="text-xs text-gray-500 ml-1">GHz</span>
          </div>
          <div class="text-[10px] text-gray-500">
            {{ snapshot?.Cpu.Usage || 0 }}% · {{ snapshot?.Cpu.Voltage || 0 }} V
          </div>
        </div>
        <div class="panel-card !p-4 space-y-1">
          <div class="text-[10px] text-gray-500">内存占用</div>
          <div class="text-xl font-bold font-mono text-amber-400">
            {{ storage?.Memory.Percent || 0 }}<span class="text-xs text-gray-500 ml-1">%</span>
          </div>
          <div class="text-[10px] text-gray-500">
            {{ fmtBytes(storage?.Memory.UsedBytes) }} / {{ fmtBytes(storage?.Memory.TotalBytes) }}
          </div>
        </div>
        <div class="panel-card !p-4 space-y-1">
          <div class="text-[10px] text-gray-500">供电 / 电池</div>
          <div class="text-xl font-bold font-mono text-emerald-400">
            {{ power?.BatteryPercent ?? '--' }}<span class="text-xs text-gray-500 ml-1">%</span>
          </div>
          <div class="text-[10px] text-gray-500">
            {{ power?.OnAc ? '已接通电源' : '使用电池' }} · {{ batteryPowerW.toFixed(1) }} W
          </div>
        </div>
      </div>

      <!-- CPU 逐核传感器 -->
      <div class="panel-card space-y-3">
        <div class="flex items-center justify-between">
          <h2 class="text-[13px] font-semibold text-ink">CPU 逐核传感器</h2>
          <span class="text-[10px] text-gray-500">
            {{ snapshot?.Cpu.Name || '' }} · {{ snapshot?.Cpu.Cores || 0 }} 核 / {{ snapshot?.Cpu.Threads || 0 }} 线程
          </span>
        </div>
        <!-- 当前档位功耗墙对照 -->
        <div
          v-if="cpu && cpu.ProfileName"
          class="flex flex-wrap items-center gap-2 text-[11px] rounded-lg border border-cyan-500/20 bg-cyan-500/[0.05] px-3 py-2"
        >
          <span class="text-cyan-400 font-semibold">档位「{{ cpu.ProfileName }}」</span>
          <span class="text-gray-500">PL1 {{ cpu.Pl1 }} W · PL2 {{ cpu.Pl2 }} W · 温度墙 {{ cpu.TempWall }} °C · 睿频上限 {{ (cpu.MaxFrequencyMhz / 1000).toFixed(1) }} GHz</span>
          <span v-if="!cpu.Turbo" class="text-amber-400">睿频已关闭</span>
        </div>
        <!-- CPU 扩展传感器 -->
        <div class="grid grid-cols-2 md:grid-cols-4 xl:grid-cols-8 gap-2 text-[11px]">
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">Tctl / Tdie</div>
            <div class="font-mono text-ink">{{ cpu && cpu.TctlTdie > 0 ? `${cpu.TctlTdie.toFixed(1)} °C` : '--' }}</div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">CCD1 温度</div>
            <div class="font-mono text-ink">{{ cpu && cpu.Ccd1Temp > 0 ? `${cpu.Ccd1Temp} °C` : '--' }}</div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">CCD2 温度</div>
            <div class="font-mono text-ink">{{ cpu && cpu.Ccd2Temp > 0 ? `${cpu.Ccd2Temp} °C` : '--' }}</div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">最高核心温度</div>
            <div class="font-mono text-ink">{{ cpu && cpu.MaxCoreTemp > 0 ? `${cpu.MaxCoreTemp} °C` : '--' }}</div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">最高核心频率</div>
            <div class="font-mono text-ink">{{ cpu && cpu.MaxCoreClockMhz > 0 ? `${(cpu.MaxCoreClockMhz / 1000).toFixed(2)} GHz` : '--' }}</div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">Vcore</div>
            <div class="font-mono text-ink">{{ cpu && cpu.Vcore > 0 ? `${cpu.Vcore.toFixed(3)} V` : '--' }}</div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">最高 VID</div>
            <div class="font-mono text-ink">{{ cpu && cpu.MaxVid > 0 ? `${cpu.MaxVid.toFixed(3)} V` : '--' }}</div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">SoC 电压</div>
            <div class="font-mono text-ink">{{ cpu && cpu.SocVoltage > 0 ? `${cpu.SocVoltage.toFixed(3)} V` : '--' }}</div>
          </div>
        </div>
        <div v-if="cores.length" class="grid grid-cols-2 md:grid-cols-4 xl:grid-cols-6 gap-2">
          <div
            v-for="c in cores"
            :key="c.Index"
            class="rounded-xl border border-ink/[0.08] bg-ink/[0.02] px-3 py-2 space-y-1"
          >
            <div class="flex items-center justify-between text-[10px] text-gray-500">
              <span class="font-mono">Core {{ c.Index }}</span>
              <span v-if="c.Temperature > 0" class="text-amber-400 font-mono">{{ c.Temperature }}°C</span>
            </div>
            <div class="text-sm font-mono font-semibold text-ink">
              {{ c.ClockMhz > 0 ? (c.ClockMhz / 1000).toFixed(2) + ' GHz' : '--' }}
            </div>
            <div class="h-1 bg-ink/[0.06] rounded-full overflow-hidden">
              <div
                class="h-full bg-cyber-purple rounded-full transition-all duration-300"
                :style="{width: `${Math.min(100, Math.max(0, c.LoadPercent))}%`}"
              ></div>
            </div>
            <div class="text-[10px] text-gray-500 font-mono">{{ c.LoadPercent }}%</div>
          </div>
        </div>
        <div v-else class="text-[11px] text-gray-500">
          未读到逐核数据（LibreHardwareMonitor 可能仍在预热，稍等几秒；或本机驱动不支持逐核读数）
        </div>
      </div>

      <div class="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <!-- GPU 细节 -->
        <div class="panel-card space-y-3">
          <div class="flex items-center justify-between">
            <h2 class="text-[13px] font-semibold text-ink">GPU 传感器</h2>
            <span class="text-[10px] text-gray-500 truncate ml-3">{{ snapshot?.Gpu.Name }}</span>
          </div>
          <div class="grid grid-cols-2 md:grid-cols-4 gap-2 text-[11px]">
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="text-gray-500 text-[10px]">核心频率</div>
              <div class="font-mono text-ink">{{ gpu?.CoreClock || 0 }} MHz</div>
            </div>
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="text-gray-500 text-[10px]">显存频率</div>
              <div class="font-mono text-ink">{{ gpu?.MemoryClock || 0 }} MHz</div>
            </div>
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="text-gray-500 text-[10px]">GPU 使用率</div>
              <div class="font-mono text-ink">{{ Math.round(gpu?.Utilization || 0) }}%</div>
            </div>
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="text-gray-500 text-[10px]">显存使用率</div>
              <div class="font-mono text-ink">{{ Math.round(gpu?.MemoryUtilization || 0) }}%</div>
            </div>
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="text-gray-500 text-[10px]">显存占用</div>
              <div class="font-mono text-ink">
                {{ gpu && gpu.MemoryTotalMb > 0 ? `${fmtGbFromMb(gpu.MemoryUsedMb)} / ${fmtGbFromMb(gpu.MemoryTotalMb)}` : (gpu?.MemoryTotal || 'N/A') }}
              </div>
            </div>
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="text-gray-500 text-[10px]">功耗上限</div>
              <div class="font-mono text-ink">{{ gpu && gpu.PowerLimitW > 0 ? `${gpu.PowerLimitW.toFixed(0)} W` : '--' }}</div>
            </div>
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="text-gray-500 text-[10px]">风扇</div>
              <div class="font-mono text-ink">
                {{ gpu && gpu.FanPercent >= 0 ? `${gpu.FanPercent}% · ${gpu.FanRpm || 0} RPM` : `${gpu?.FanRpm || 0} RPM` }}
              </div>
            </div>
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="text-gray-500 text-[10px]">性能状态 P-State</div>
              <div class="font-mono text-ink">{{ gpu && gpu.PState >= 0 ? `P${gpu.PState}` : '--' }}</div>
            </div>
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="text-gray-500 text-[10px]">PCIe 链路</div>
              <div class="font-mono text-ink">
                {{ gpu && gpu.PcieGen > 0 ? `Gen${gpu.PcieGen} x${gpu.PcieWidth}` : (gpu?.BusWidth || '--') }}
              </div>
            </div>
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="text-gray-500 text-[10px]">核心频率上限</div>
              <div class="font-mono text-ink">{{ gpu && gpu.MaxSmMhz > 0 ? `${gpu.MaxSmMhz} MHz` : '--' }}</div>
            </div>
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="text-gray-500 text-[10px]">显存频率上限</div>
              <div class="font-mono text-ink">{{ gpu && gpu.MaxMemMhz > 0 ? `${gpu.MaxMemMhz} MHz` : '--' }}</div>
            </div>
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="text-gray-500 text-[10px]">驱动版本</div>
              <div class="font-mono text-ink">{{ gpu?.DriverVersion || 'N/A' }}</div>
            </div>
          </div>
          <div v-if="gpu?.Throttle" class="text-[11px] text-gray-500">
            节流 / 降频原因：
            <span
              class="font-mono"
              :class="gpu.Throttle === '无' ? 'text-emerald-400' : 'text-amber-400'"
              >{{ gpu.Throttle }}</span
            >
          </div>
          <!-- LHM GPU 扩展传感器 (热点温度 / 显存结温等) -->
          <div
            v-for="g in gpuExtGroups"
            :key="g.Name"
            class="space-y-1.5 pt-2 border-t border-ink/[0.06]"
          >
            <div class="text-[10px] text-gray-500 truncate">{{ g.Name }}</div>
            <div class="flex flex-wrap gap-1.5">
              <span
                v-for="s in g.Sensors"
                :key="s.Type + s.Name"
                class="inline-flex items-center gap-1 rounded-md border border-ink/[0.07] bg-ink/[0.02] px-2 py-1 text-[10px] font-mono text-gray-500"
              >
                {{ s.Name }}
                <b class="text-ink font-medium">{{ fmtSensor(s) }}</b>
              </span>
            </div>
          </div>
          <div class="flex items-center justify-between text-[11px] text-gray-500 pt-1">
            <span>系统风扇：CPU {{ snapshot?.Fans.CpuRpm || 0 }} RPM · GPU {{ snapshot?.Fans.GpuRpm || 0 }} RPM</span>
          </div>
        </div>

        <!-- 内存 + 硬盘 -->
        <div class="panel-card space-y-3">
          <h2 class="text-[13px] font-semibold text-ink">内存与硬盘</h2>
          <div class="space-y-2 text-[11px]">
            <!-- 内存条规格 (WMI) -->
            <div
              v-if="memoryModules.length"
              class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2 overflow-x-auto"
            >
              <table class="w-full text-left text-[10px]">
                <thead class="text-gray-500">
                  <tr>
                    <th class="py-1 pr-2 font-normal">插槽</th>
                    <th class="py-1 pr-2 font-normal">容量</th>
                    <th class="py-1 pr-2 font-normal">频率</th>
                    <th class="py-1 pr-2 font-normal">类型</th>
                    <th class="py-1 pr-2 font-normal">厂商</th>
                    <th class="py-1 font-normal">型号</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="m in memoryModules"
                    :key="m.Slot + m.PartNumber"
                    class="border-t border-ink/[0.05] font-mono"
                  >
                    <td class="py-1 pr-2">{{ m.Slot || '--' }}</td>
                    <td class="py-1 pr-2">{{ m.CapacityGb }} GB</td>
                    <td class="py-1 pr-2">
                      {{ m.SpeedMhz }}<span v-if="m.ConfiguredMhz > 0"> / {{ m.ConfiguredMhz }}</span> MHz
                    </td>
                    <td class="py-1 pr-2">{{ m.MemoryType || '--' }}</td>
                    <td class="py-1 pr-2 truncate max-w-[80px]">{{ m.Manufacturer || '--' }}</td>
                    <td class="py-1 truncate max-w-[150px]">{{ m.PartNumber || '--' }}</td>
                  </tr>
                </tbody>
              </table>
            </div>
            <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
              <div class="flex justify-between">
                <span class="text-gray-500">物理内存</span>
                <span class="font-mono">
                  {{ fmtBytes(memory?.UsedBytes) }} / {{ fmtBytes(memory?.TotalBytes) }}
                  ({{ memory?.Percent || 0 }}%)
                </span>
              </div>
              <div class="h-1.5 mt-1.5 bg-ink/[0.06] rounded-full overflow-hidden">
                <div class="h-full bg-sky-500 rounded-full" :style="{width: `${memory?.Percent || 0}%`}"></div>
              </div>
              <div v-if="memory && memory.AvailableBytes" class="text-[10px] text-gray-500 mt-1 font-mono">
                可用 {{ fmtBytes(memory.AvailableBytes) }}
              </div>
            </div>
            <div
              v-if="memory && memory.PageFileTotalBytes"
              class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2"
            >
              <div class="flex justify-between">
                <span class="text-gray-500">提交内存 / 页面文件</span>
                <span class="font-mono">
                  {{ fmtBytes(memory.PageFileUsedBytes) }} / {{ fmtBytes(memory.PageFileTotalBytes) }}
                  ({{ memory.PageFilePercent || 0 }}%)
                </span>
              </div>
              <div class="h-1.5 mt-1.5 bg-ink/[0.06] rounded-full overflow-hidden">
                <div class="h-full bg-purple-500 rounded-full" :style="{width: `${memory.PageFilePercent || 0}%`}"></div>
              </div>
            </div>
            <!-- 物理硬盘 (WMI 型号 + LHM 温度/寿命/读写) -->
            <div
              v-for="d in physicalDisks"
              :key="d.Model + d.SizeGb"
              class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2"
            >
              <div class="flex justify-between gap-2">
                <span class="text-gray-500 truncate">{{ d.Model || '硬盘' }}</span>
                <span class="font-mono shrink-0">{{ d.SizeGb }} GB · {{ d.InterfaceType || '--' }}</span>
              </div>
            </div>
            <div
              v-for="g in storageExtGroups"
              :key="g.Name"
              class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2 space-y-1.5"
            >
              <div class="text-[10px] text-gray-500 truncate">{{ g.Name }}</div>
              <div class="flex flex-wrap gap-1.5">
                <span
                  v-for="s in g.Sensors"
                  :key="s.Type + s.Name"
                  class="inline-flex items-center gap-1 rounded-md border border-ink/[0.07] bg-ink/[0.02] px-2 py-1 text-[10px] font-mono text-gray-500"
                >
                  {{ s.Name }}
                  <b class="text-ink font-medium">{{ fmtSensor(s) }}</b>
                </span>
              </div>
            </div>
            <!-- 分区占用 -->
            <div
              v-for="d in storage?.Disks ?? []"
              :key="d.Name"
              class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2"
            >
              <div class="flex justify-between">
                <span class="text-gray-500">{{ d.Name }} {{ d.Label ? `(${d.Label})` : '' }}</span>
                <span class="font-mono">{{ fmtBytes(d.UsedBytes) }} / {{ fmtBytes(d.TotalBytes) }} ({{ d.Percent }}%)</span>
              </div>
              <div class="h-1.5 mt-1.5 bg-ink/[0.06] rounded-full overflow-hidden">
                <div class="h-full bg-emerald-500 rounded-full" :style="{width: `${d.Percent}%`}"></div>
              </div>
            </div>
            <div v-if="!storage" class="text-gray-500">读取存储信息中…</div>
          </div>
        </div>
      </div>

      <!-- 主板 / EC / 其它扩展传感器 -->
      <div class="panel-card space-y-3">
        <div class="flex items-center justify-between">
          <h2 class="text-[13px] font-semibold text-ink">主板 / EC 扩展传感器</h2>
          <span class="text-[10px] text-gray-500">LibreHardwareMonitor</span>
        </div>
        <div v-if="otherExtGroups.length" class="space-y-3">
          <div
            v-for="g in otherExtGroups"
            :key="g.Category + g.Name"
            class="space-y-1.5"
          >
            <div class="flex items-center gap-2 text-[10px] text-gray-500">
              <span class="text-ink/80 font-medium">{{ CATEGORY_LABELS[g.Category] || g.Category }}</span>
              <span class="truncate">{{ g.Name }}</span>
            </div>
            <div class="flex flex-wrap gap-1.5">
              <span
                v-for="s in g.Sensors"
                :key="s.Type + s.Name"
                class="inline-flex items-center gap-1 rounded-md border border-ink/[0.07] bg-ink/[0.02] px-2 py-1 text-[10px] font-mono text-gray-500"
              >
                {{ s.Name }}
                <b class="text-ink font-medium">{{ fmtSensor(s) }}</b>
              </span>
            </div>
          </div>
        </div>
        <div v-else class="text-[11px] text-gray-500">
          本机未暴露主板 SuperIO / EC 扩展传感器（笔记本常见，固件未公开）；CPU 温度与风扇转速见上方 EC 降级读数。
        </div>
      </div>

      <!-- 供电与电池 -->
      <div class="panel-card space-y-3">
        <div class="flex items-center justify-between">
          <h2 class="text-[13px] font-semibold text-ink">供电与电池</h2>
          <span class="text-[10px] text-gray-500">
            充电阈值：{{ threshold?.Enabled ? `${threshold.Low}%~${threshold.High}%${threshold.Paused ? '（已暂停）' : ''}` : '未启用' }}
          </span>
        </div>
        <div class="grid grid-cols-2 md:grid-cols-4 xl:grid-cols-7 gap-2 text-[11px]">
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">电源状态</div>
            <div class="font-medium text-ink">{{ power?.OnAc ? 'AC 已接通' : '电池供电' }}</div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">电池电量</div>
            <div class="font-mono text-ink">{{ power?.BatteryPercent ?? '--' }}%</div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">当前充/放电功率</div>
            <div class="font-mono text-ink">{{ batteryPowerW.toFixed(1) }} W</div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">电池电压</div>
            <div class="font-mono text-ink">
              {{ health && health.VoltageMv > 0 ? (health.VoltageMv / 1000).toFixed(3) + ' V' : '--' }}
            </div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">健康度估算</div>
            <div class="font-mono text-ink">
              {{ health && health.Supported ? health.HealthPercent + '%' : '--' }}
            </div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">满充 / 设计容量</div>
            <div class="font-mono text-ink">
              {{ health && health.Supported ? `${Math.round(health.FullChargedCapacityMwh / 1000)} / ${Math.round(health.DesignedCapacityMwh / 1000)} Wh` : '--' }}
            </div>
          </div>
          <div class="rounded-lg border border-ink/[0.06] bg-ink/[0.02] px-3 py-2">
            <div class="text-gray-500 text-[10px]">循环次数</div>
            <div class="font-mono text-ink">{{ health && health.CycleCount >= 0 ? health.CycleCount : '--' }}</div>
          </div>
        </div>
      </div>

      <!-- 遥测记录 -->
      <div class="panel-card space-y-4">
        <div class="flex flex-wrap items-center justify-between gap-3">
          <div class="space-y-0.5">
            <h2 class="text-[13px] font-semibold text-ink">遥测记录</h2>
            <div class="text-[10px] text-gray-500">
              后台每 {{ telCfg?.IntervalMs ?? 2000 }} ms 采样一次，最多保留 {{ telCfg?.Capacity ?? 3600 }} 点，当前 {{ telemetry?.Total ?? telemetry?.Samples.length ?? 0 }} 点
            </div>
          </div>
          <div class="flex flex-wrap items-center gap-2">
            <span class="text-[11px] text-gray-500">后台记录</span>
            <a-switch
              size="small"
              :model-value="telCfg?.Enabled ?? true"
              @change="(v: unknown) => saveTelCfg({Enabled: !!v})"
            />
            <a-select
              :model-value="telCfg?.IntervalMs ?? 2000"
              size="mini"
              style="width: 110px"
              @change="(v: unknown) => saveTelCfg({IntervalMs: Number(v) || 2000})"
            >
              <a-option :value="1000">1 秒/次</a-option>
              <a-option :value="2000">2 秒/次</a-option>
              <a-option :value="5000">5 秒/次</a-option>
            </a-select>
            <button
              class="action-btn action-btn--sm action-btn--emerald"
              @click="exportTelemetry"
            >
              导出 CSV
            </button>
            <button
              class="action-btn action-btn--sm action-btn--amber"
              @click="clearTelemetry"
            >
              清空
            </button>
          </div>
        </div>

        <div class="grid grid-cols-1 lg:grid-cols-2 gap-4">
          <!-- 温度图 -->
          <div class="rounded-xl border border-ink/[0.06] bg-ink/[0.02] p-3 space-y-2">
            <div class="flex items-center justify-between text-[11px]">
              <span class="text-gray-500">温度 (℃)</span>
              <span class="flex items-center gap-3 font-mono">
                <span class="text-purple-400">CPU {{ latestTel?.CpuTemp ?? '--' }}°C</span>
                <span class="text-emerald-400">GPU {{ latestTel?.GpuTemp ?? '--' }}°C</span>
                <span class="text-gray-500">峰值 {{ Math.round(maxStress.cpuTemp) }}/{{ Math.round(maxStress.gpuTemp) }}</span>
              </span>
            </div>
            <svg viewBox="0 0 560 110" preserveAspectRatio="none" class="w-full h-[110px]">
              <line x1="0" y1="27.5" x2="560" y2="27.5" stroke="currentColor" class="text-ink/10" stroke-dasharray="3 4" />
              <line x1="0" y1="55" x2="560" y2="55" stroke="currentColor" class="text-ink/10" stroke-dasharray="3 4" />
              <line x1="0" y1="82.5" x2="560" y2="82.5" stroke="currentColor" class="text-ink/10" stroke-dasharray="3 4" />
              <path :d="tempPaths.cpu" fill="none" stroke="#8A2BE2" stroke-width="1.6" vector-effect="non-scaling-stroke" />
              <path :d="tempPaths.gpu" fill="none" stroke="#10B981" stroke-width="1.6" vector-effect="non-scaling-stroke" />
            </svg>
            <div class="flex justify-between text-[10px] text-gray-500 font-mono">
              <span>0</span>
              <span>{{ tempMax }} ℃ 上限</span>
            </div>
          </div>

          <!-- 功耗图 -->
          <div class="rounded-xl border border-ink/[0.06] bg-ink/[0.02] p-3 space-y-2">
            <div class="flex items-center justify-between text-[11px]">
              <span class="text-gray-500">功耗 (W)</span>
              <span class="flex items-center gap-3 font-mono">
                <span class="text-purple-400">CPU {{ latestTel?.CpuPower ?? '--' }}W</span>
                <span class="text-emerald-400">GPU {{ latestTel?.GpuPower ?? '--' }}W</span>
                <span class="text-gray-500">峰值 {{ maxStress.cpuPower.toFixed(0) }}/{{ maxStress.gpuPower.toFixed(0) }}</span>
              </span>
            </div>
            <svg viewBox="0 0 560 110" preserveAspectRatio="none" class="w-full h-[110px]">
              <line x1="0" y1="27.5" x2="560" y2="27.5" stroke="currentColor" class="text-ink/10" stroke-dasharray="3 4" />
              <line x1="0" y1="55" x2="560" y2="55" stroke="currentColor" class="text-ink/10" stroke-dasharray="3 4" />
              <line x1="0" y1="82.5" x2="560" y2="82.5" stroke="currentColor" class="text-ink/10" stroke-dasharray="3 4" />
              <path :d="powerPaths.cpu" fill="none" stroke="#8A2BE2" stroke-width="1.6" vector-effect="non-scaling-stroke" />
              <path :d="powerPaths.gpu" fill="none" stroke="#10B981" stroke-width="1.6" vector-effect="non-scaling-stroke" />
            </svg>
            <div class="flex justify-between text-[10px] text-gray-500 font-mono">
              <span>0</span>
              <span>{{ powerMax }} W 上限</span>
            </div>
          </div>
        </div>
      </div>

      <!-- 电池/供电历史 -->
      <div class="panel-card space-y-3">
        <div class="flex flex-wrap items-center justify-between gap-2">
          <div class="space-y-0.5">
            <h2 class="text-[13px] font-semibold text-ink">电池与供电历史</h2>
            <div class="text-[10px] text-gray-500">
              每分钟记录一次并保存到配置目录，最多 {{ batteryHistory?.Capacity ?? 2000 }} 条，当前 {{ batteryHistory?.Items.length ?? 0 }} 条
            </div>
          </div>
          <div class="flex gap-2">
            <button class="action-btn action-btn--sm action-btn--emerald" @click="exportBatteryHistory">
              导出 CSV
            </button>
            <button class="action-btn action-btn--sm action-btn--amber" @click="clearBatteryHistory">
              清空记录
            </button>
          </div>
        </div>
        <div class="overflow-x-auto max-h-[260px] overflow-y-auto rounded-lg border border-ink/[0.06]">
          <table class="w-full text-[11px] text-left">
            <thead class="sticky top-0 bg-page/95 text-gray-500">
              <tr>
                <th class="px-3 py-2 font-normal">时间</th>
                <th class="px-3 py-2 font-normal">电量</th>
                <th class="px-3 py-2 font-normal">电源</th>
                <th class="px-3 py-2 font-normal">功率</th>
                <th class="px-3 py-2 font-normal">电压</th>
                <th class="px-3 py-2 font-normal">健康度</th>
                <th class="px-3 py-2 font-normal">满充容量</th>
                <th class="px-3 py-2 font-normal">循环</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="p in [...(batteryHistory?.Items ?? [])].reverse().slice(0, 60)"
                :key="p.T"
                class="border-t border-ink/[0.05]"
              >
                <td class="px-3 py-1.5 font-mono text-gray-400">{{ p.Time }}</td>
                <td class="px-3 py-1.5 font-mono">{{ p.Soc }}%</td>
                <td class="px-3 py-1.5">{{ p.OnAc ? 'AC' : '电池' }}</td>
                <td class="px-3 py-1.5 font-mono">{{ p.PowerW.toFixed(1) }} W</td>
                <td class="px-3 py-1.5 font-mono">{{ p.VoltageV.toFixed(3) }} V</td>
                <td class="px-3 py-1.5 font-mono">{{ p.HealthPercent >= 0 ? p.HealthPercent + '%' : '--' }}</td>
                <td class="px-3 py-1.5 font-mono">{{ p.FullMWh > 0 ? Math.round(p.FullMWh / 1000) + ' Wh' : '--' }}</td>
                <td class="px-3 py-1.5 font-mono">{{ p.CycleCount >= 0 ? p.CycleCount : '--' }}</td>
              </tr>
              <tr v-if="!(batteryHistory?.Items.length)">
                <td colspan="8" class="px-3 py-4 text-center text-gray-500">暂无记录</td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
    </div>
  </div>
</template>
