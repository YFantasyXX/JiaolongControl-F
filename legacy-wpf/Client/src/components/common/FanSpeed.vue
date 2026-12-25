<script setup lang="ts">
import {computed, onMounted, onUnmounted, ref} from 'vue'
import {Message} from '@arco-design/web-vue'
import {CPU, Fan, Maintenance, NvidiaGpu, ThrmLink} from '@/utils/bridge.ts'
import {POLL_INTERVAL_FAN_SPEED} from '@/constants'

/**
 * 实时趋势图: 温度 + 风扇转速 + CPU/GPU 功耗 (+ THRM 散热器转速)。
 * 三条 Y 轴: 左=温度(℃), 右内=转速(RPM), 右外=功耗(W)。
 * 全部系列共用图例开关与悬浮读数 —— 鼠标一划就能看到同一时刻的各项值。
 * 时间窗可选 (最近几分钟), 数据缓冲按最大窗口保留, 切换窗口不丢历史。
 *
 * bare: 去掉外层卡片外壳, 由调用方提供自己的卡片容器 (主页与其他页面卡片样式不同)。
 */
const props = withDefaults(defineProps<{ bare?: boolean }>(), { bare: false })

const INTERVAL = POLL_INTERVAL_FAN_SPEED
/** 可选时间窗 (分钟) */
const WINDOW_OPTIONS = [1, 3, 5, 10, 15, 30]
const MAX_WINDOW_MINUTES = 30
/** 缓冲按最大窗口保留; 显示时按所选窗口截取最近 N 个点 */
const MAX_POINTS = Math.max(2, Math.round((MAX_WINDOW_MINUTES * 60 * 1000) / INTERVAL))
const windowMinutes = ref(5)
/** 当前窗口对应点数 */
const windowPoints = computed(() =>
  Math.max(2, Math.round((windowMinutes.value * 60 * 1000) / INTERVAL)),
)

const TEMP_MIN = 30
const TEMP_MAX = 90
const RPM_AXIS_MIN = 4000
const POWER_AXIS_MIN = 40
const POWER_AXIS_STEP = 10

const COLOR = {
  cpuTemp: '#3B82F6',
  gpuTemp: '#F59E0B',
  cpuFan: '#10B981',
  gpuFan: '#8B5CF6',
  thrmFan: '#EC4899',
  cpuPower: '#F43F5E',
  gpuPower: '#22D3EE',
} as const

type SeriesKey = keyof typeof COLOR
type Axis = 'temp' | 'rpm' | 'power'

/** THRM 散热器设备名 (如 BS3PRO), 来自 GetDeviceStatus; 未检测到时用通用名 */
const thrmName = ref('散热器')

const SERIES = computed<{ key: SeriesKey; label: string; axis: Axis; unit: string }[]>(() => [
  { key: 'cpuTemp', label: 'CPU', axis: 'temp', unit: '°C' },
  { key: 'gpuTemp', label: 'GPU', axis: 'temp', unit: '°C' },
  { key: 'cpuFan', label: 'CPU 风扇', axis: 'rpm', unit: 'RPM' },
  { key: 'gpuFan', label: 'GPU 风扇', axis: 'rpm', unit: 'RPM' },
  { key: 'thrmFan', label: thrmName.value, axis: 'rpm', unit: 'RPM' },
  { key: 'cpuPower', label: 'CPU 功耗', axis: 'power', unit: 'W' },
  { key: 'gpuPower', label: 'GPU 功耗', axis: 'power', unit: 'W' },
])

const visible = ref<Record<SeriesKey, boolean>>({
  cpuTemp: true,
  gpuTemp: true,
  cpuFan: true,
  gpuFan: true,
  thrmFan: true,
  cpuPower: true,
  gpuPower: true,
})

const container = ref<HTMLElement | null>(null)
const width = ref(600)
const height = ref(220)

const data = ref<Record<SeriesKey, number[]>>({
  cpuTemp: [],
  gpuTemp: [],
  cpuFan: [],
  gpuFan: [],
  thrmFan: [],
  cpuPower: [],
  gpuPower: [],
})
const stamps = ref<number[]>([])
const hoverIndex = ref<number | null>(null)

let timer: number | null = null
let running = true
let resizeObserver: ResizeObserver | null = null

const PAD = { left: 34, right: 78, top: 14, bottom: 24 }

const chartW = computed(() => Math.max(0, width.value - PAD.left - PAD.right))
const chartH = computed(() => Math.max(0, height.value - PAD.top - PAD.bottom))

const rpmMax = computed(() => {
  const peak = Math.max(
    ...data.value.cpuFan,
    ...data.value.gpuFan,
    ...data.value.thrmFan,
    0,
  )
  return Math.max(RPM_AXIS_MIN, Math.ceil((peak * 1.15) / 1000) * 1000)
})

/** 功耗轴上限: 按峰值 ×1.15 向上取整到 10W 档, 下限 40W 免得空载时曲线贴天花板 */
const powerMax = computed(() => {
  const peak = Math.max(...data.value.cpuPower, ...data.value.gpuPower, 0)
  return Math.max(POWER_AXIS_MIN, Math.ceil((peak * 1.15) / POWER_AXIS_STEP) * POWER_AXIS_STEP)
})

function xAt(slot: number) {
  return PAD.left + (slot / Math.max(1, windowPoints.value - 1)) * chartW.value
}

/** 当前窗口实际显示的点数 (不足一个窗口时右对齐) */
const shownCount = computed(() => Math.min(stamps.value.length, windowPoints.value))
const shownStart = computed(() => stamps.value.length - shownCount.value)
/** 原始缓冲下标 -> 窗口内 x 坐标 */
function xOf(arrIdx: number) {
  return xAt(windowPoints.value - shownCount.value + (arrIdx - shownStart.value))
}

function yTemp(v: number) {
  const clamped = Math.min(TEMP_MAX, Math.max(TEMP_MIN, v || TEMP_MIN))
  return PAD.top + (1 - (clamped - TEMP_MIN) / (TEMP_MAX - TEMP_MIN)) * chartH.value
}

function yRpm(v: number) {
  const clamped = Math.min(rpmMax.value, Math.max(0, v || 0))
  return PAD.top + (1 - clamped / rpmMax.value) * chartH.value
}

function yPower(v: number) {
  const clamped = Math.min(powerMax.value, Math.max(0, v || 0))
  return PAD.top + (1 - clamped / powerMax.value) * chartH.value
}

function axisOf(key: SeriesKey): Axis {
  return SERIES.value.find((s) => s.key === key)?.axis ?? 'temp'
}

function yOf(key: SeriesKey, v: number) {
  const axis = axisOf(key)
  if (axis === 'rpm') return yRpm(v)
  if (axis === 'power') return yPower(v)
  return yTemp(v)
}

/** 折线点串: 只画当前窗口内的点; 数据不足时右对齐, 让曲线从右侧生长 */
function pointsOf(key: SeriesKey) {
  const all = data.value[key]
  const n = shownCount.value
  const start = shownStart.value
  const offset = windowPoints.value - n
  const pts: string[] = []
  for (let i = 0; i < n; i++) {
    pts.push(`${xAt(offset + i).toFixed(1)},${yOf(key, all[start + i]!).toFixed(1)}`)
  }
  return pts.join(' ')
}

const paths = computed(() => {
  const out = {} as Record<SeriesKey, string>
  for (const s of SERIES.value) out[s.key] = pointsOf(s.key)
  return out
})

const latest = computed(() => {
  const out = {} as Record<SeriesKey, number>
  for (const s of SERIES.value) {
    const arr = data.value[s.key]
    out[s.key] = arr.length ? arr[arr.length - 1]! : 0
  }
  return out
})

const tempTicks = computed(() => {
  const ticks: { v: number; y: number }[] = []
  for (let v = TEMP_MIN; v <= TEMP_MAX; v += 15) ticks.push({ v, y: yTemp(v) })
  return ticks
})

const rpmTicks = computed(() => {
  const step = rpmMax.value / 4
  return Array.from({length: 5}, (_, i) => ({
    v: Math.round((step * i) / 100) * 100,
    y: yRpm(step * i),
  }))
})

const powerTicks = computed(() => {
  const step = powerMax.value / 4
  return Array.from({length: 5}, (_, i) => ({
    v: Math.round(step * i),
    y: yPower(step * i),
  }))
})

function fmtTime(ts: number) {
  const d = new Date(ts)
  const p = (n: number) => String(n).padStart(2, '0')
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
}

const xLabels = computed(() => {
  const n = shownCount.value
  if (n === 0) return [] as { x: number; text: string }[]
  const start = shownStart.value
  const marks = [0, Math.floor(n / 2), n - 1].filter((i, idx, arr) => arr.indexOf(i) === idx && i >= 0)
  return marks.map((i) => ({
    x: xAt(windowPoints.value - n + i),
    text: fmtTime(stamps.value[start + i]!),
  }))
})

function onMouseMove(e: MouseEvent) {
  const n = shownCount.value
  if (!container.value || n === 0) return
  const rect = container.value.getBoundingClientRect()
  const mx = e.clientX - rect.left - PAD.left
  const slot = Math.round((mx / Math.max(1, chartW.value)) * (windowPoints.value - 1))
  const idx = slot - (windowPoints.value - n)
  hoverIndex.value = idx >= 0 && idx < n ? shownStart.value + idx : null
}

function push(key: SeriesKey, v: number) {
  const arr = data.value[key]
  arr.push(Number.isFinite(v) ? v : 0)
  if (arr.length > MAX_POINTS) arr.splice(0, arr.length - MAX_POINTS)
}

async function poll() {
  if (!running) return
  // 窗口隐藏/最小化到托盘时跳过采集: 7 个 bridge 往返+SVG 重算没意义
  if (typeof document !== 'undefined' && document.hidden) {
    timer = window.setTimeout(poll, INTERVAL)
    return
  }

  let cpuFan = 0
  let gpuFan = 0
  let thrmFan = 0
  let cpuTemp = 0
  let gpuTemp = 0
  let cpuPower = 0
  let gpuPower = 0

  try {
    const fan = await Fan.GetFanSpeed()
    if (fan?.Data) {
      cpuFan = fan.Data.CPUFanSpeed ?? 0
      gpuFan = fan.Data.GPUFanSpeed ?? 0
    }
  } catch (e) {
    console.error('读取风扇失败:', e)
  }

  try {
    const hw = await CPU.GetCPUThermometer()
    if (hw?.Data !== undefined) cpuTemp = hw.Data ?? 0
  } catch (e) {
    console.error('读取CPU温度失败:', e)
  }

  try {
    const gpu = await NvidiaGpu.GetGpuTemperature()
    if (gpu?.Data !== undefined) gpuTemp = Number(gpu.Data)
  } catch (e) {
    console.error('读取GPU温度失败:', e)
  }

  try {
    const p = await CPU.GetCpuPower()
    if (p?.Success && p.Data !== undefined) cpuPower = Number(p.Data)
  } catch (e) {
    console.error('读取CPU功耗失败:', e)
  }

  try {
    const p = await NvidiaGpu.GetGpuPower()
    if (p?.Success && p.Data !== undefined) gpuPower = Number(p.Data)
  } catch (e) {
    console.error('读取GPU功耗失败:', e)
  }

  try {
    const t = await ThrmLink.GetFanRpm()
    if (t?.Success && t.Data) {
      thrmFan = Number(t.Data.Rpm) || 0
      if (t.Data.DeviceName) thrmName.value = t.Data.DeviceName
    }
  } catch (e) {
    console.error('读取 THRM 散热器转速失败:', e)
  }

  push('cpuTemp', cpuTemp)
  push('gpuTemp', gpuTemp)
  push('cpuFan', cpuFan)
  push('gpuFan', gpuFan)
  push('thrmFan', thrmFan)
  push('cpuPower', Math.round(cpuPower * 10) / 10)
  push('gpuPower', Math.round(gpuPower * 10) / 10)

  stamps.value.push(Date.now())
  if (stamps.value.length > MAX_POINTS) {
    stamps.value.splice(0, stamps.value.length - MAX_POINTS)
  }

  if (!running) return
  timer = window.setTimeout(poll, INTERVAL)
}

onMounted(() => {
  void poll()
  if (container.value) {
    resizeObserver = new ResizeObserver((entries) => {
      for (const entry of entries) {
        width.value = entry.contentRect.width
        height.value = entry.contentRect.height
      }
    })
    resizeObserver.observe(container.value)
  }
})

onUnmounted(() => {
  running = false
  if (timer) clearTimeout(timer)
  if (resizeObserver) resizeObserver.disconnect()
})

const hoverValues = computed(() => {
  const i = hoverIndex.value
  if (i === null) return null
  const out = { time: fmtTime(stamps.value[i] ?? Date.now()) } as Record<string, string | number>
  for (const s of SERIES.value) out[s.key] = data.value[s.key][i] ?? 0
  return out as Record<SeriesKey, number> & { time: string }
})

/** tooltip 高度随系列数走, 加系列不用再手改 */
const TIP_W = 172
const TIP_H = 44 + SERIES.value.length * 18

function fmtValue(key: SeriesKey, v: number) {
  const unit = SERIES.value.find((s) => s.key === key)?.unit ?? ''
  if (unit === 'RPM') return `${Math.round(v)} RPM`
  if (unit === 'W') return `${v.toFixed(1)} W`
  return `${v}°C`
}

// ===== 运行记录导出 =====
const exporting = ref(false)

function csvCell(v: string | number) {
  const s = String(v ?? '')
  return /[",\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s
}

async function exportCsv() {
  if (exporting.value) return
  if (stamps.value.length === 0) {
    Message.warning('还没有可导出的数据')
    return
  }
  exporting.value = true
  try {
    const header = [
      '时间',
      'CPU温度(℃)',
      'GPU温度(℃)',
      'CPU风扇(RPM)',
      'GPU风扇(RPM)',
      `${thrmName.value}风扇(RPM)`,
      'CPU功耗(W)',
      'GPU功耗(W)',
    ]
    const rows = stamps.value.map((ts, i) => {
      const d = new Date(ts)
      const p = (n: number) => String(n).padStart(2, '0')
      const time = `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
      return [
        time,
        data.value.cpuTemp[i] ?? '',
        data.value.gpuTemp[i] ?? '',
        data.value.cpuFan[i] ?? '',
        data.value.gpuFan[i] ?? '',
        data.value.thrmFan[i] ?? '',
        data.value.cpuPower[i] ?? '',
        data.value.gpuPower[i] ?? '',
      ]
        .map(csvCell)
        .join(',')
    })
    const csv = [header.map(csvCell).join(','), ...rows].join('\n')
    const res = await Maintenance.ExportCsv('runtime-trend', csv)
    if (res.Success) {
      Message.success(`已导出 ${rows.length} 条记录：${res.Data}`)
    } else {
      Message.error(res.Message || '导出失败')
    }
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '导出失败')
  } finally {
    exporting.value = false
  }
}
</script>

<template>
  <div :class="props.bare ? 'space-y-3 flex flex-col h-full' : 'panel-card space-y-3'">
    <div class="flex justify-between items-center select-none">
      <h2 class="text-[13px] font-semibold text-gray-300 flex items-center gap-1.5">
        <span class="w-1.5 h-1.5 rounded-full bg-emerald-500 animate-pulse"></span>
        实时运行趋势
      </h2>
      <div class="flex items-center gap-2">
        <button
          class="px-2 py-1 rounded-lg text-[11px] text-gray-400 hover:text-ink border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.05] transition disabled:opacity-50"
          :disabled="exporting"
          title="把当前缓冲的温度/转速/功耗记录导出为 CSV（存到程序目录 exports）"
          @click="exportCsv"
        >
          {{ exporting ? '导出中…' : '导出 CSV' }}
        </button>
        <a-select
          v-model="windowMinutes"
          size="mini"
          style="width: 126px"
        >
          <a-option v-for="m in WINDOW_OPTIONS" :key="m" :value="m">最近 {{ m }} 分钟</a-option>
        </a-select>
      </div>
    </div>

    <!-- 图例: 点击切换显隐 -->
    <div class="flex flex-wrap items-center gap-1.5 select-none">
      <button
        v-for="s in SERIES"
        :key="s.key"
        class="trend-chip"
        :class="{ off: !visible[s.key] }"
        @click="visible[s.key] = !visible[s.key]"
      >
        <i class="trend-dot" :style="{ background: COLOR[s.key] }"></i>
        {{ s.label }}
        <b class="font-mono">{{ latest[s.key] }}</b>
        <span class="text-gray-600">{{ s.unit }}</span>
      </button>
    </div>

    <div
      ref="container"
      class="trend-container"
      :class="{ 'is-bare': props.bare }"
      @mousemove="onMouseMove"
      @mouseleave="hoverIndex = null"
    >
      <svg v-if="width > 0" :width="width" :height="height">
        <!-- 网格 + 左轴 (温度) -->
        <g>
          <template v-for="t in tempTicks" :key="'t' + t.v">
            <line
              :x1="PAD.left"
              :x2="width - PAD.right"
              :y1="t.y"
              :y2="t.y"
              class="grid-line"
            />
            <text :x="PAD.left - 6" :y="t.y + 3" class="axis-text" text-anchor="end">
              {{ t.v }}°
            </text>
          </template>
        </g>

        <!-- 右内轴 (转速) -->
        <g>
          <template v-for="t in rpmTicks" :key="'r' + t.v">
            <text :x="width - PAD.right + 6" :y="t.y + 3" class="axis-text" text-anchor="start">
              {{ t.v }}
            </text>
          </template>
        </g>

        <!-- 右外轴 (功耗 W) -->
        <g>
          <template v-for="t in powerTicks" :key="'w' + t.v">
            <text :x="width - 26" :y="t.y + 3" class="axis-text power-axis" text-anchor="start">
              {{ t.v }}W
            </text>
          </template>
        </g>

        <!-- 时间刻度 -->
        <g>
          <text
            v-for="(l, i) in xLabels"
            :key="'x' + i"
            :x="l.x"
            :y="height - 8"
            class="axis-text"
            text-anchor="middle"
          >
            {{ l.text }}
          </text>
        </g>

        <!-- 折线: 转速虚线, 温度/功耗实线 -->
        <polyline
          v-for="s in SERIES"
          v-show="visible[s.key]"
          :key="'p' + s.key"
          :points="paths[s.key]"
          fill="none"
          :stroke="COLOR[s.key]"
          :stroke-width="s.axis === 'power' ? 1.9 : 1.6"
          stroke-linejoin="round"
          stroke-linecap="round"
          :stroke-dasharray="s.axis === 'rpm' ? '5,3' : undefined"
        />

        <!-- 悬浮标线 -->
        <template v-if="hoverIndex !== null && hoverValues">
          <line
            :x1="xOf(hoverIndex)"
            :x2="xOf(hoverIndex)"
            :y1="PAD.top"
            :y2="PAD.top + chartH"
            class="hover-line"
          />
          <circle
            v-for="s in SERIES"
            v-show="visible[s.key]"
            :key="'h' + s.key"
            :cx="xOf(hoverIndex)"
            :cy="yOf(s.key, hoverValues[s.key])"
            r="3"
            fill="#fff"
            :stroke="COLOR[s.key]"
            stroke-width="2"
          />
          <g
            :transform="`translate(${
              xOf(hoverIndex) > width / 2
                ? xOf(hoverIndex) - (TIP_W + 12)
                : xOf(hoverIndex) + 12
            }, ${PAD.top + 4})`"
            style="pointer-events: none"
          >
            <rect
              :width="TIP_W"
              :height="TIP_H"
              rx="8"
              style="fill: var(--color-popover-bg); stroke: color-mix(in srgb, var(--color-text-main) 8%, transparent)"
              stroke-width="1"
            />
            <text x="12" y="20" class="tip-time">{{ hoverValues.time }}</text>
            <g
              v-for="(s, i) in SERIES"
              :key="'tip' + s.key"
              :transform="`translate(12, ${40 + i * 18})`"
            >
              <circle r="3" :fill="COLOR[s.key]" cy="-3" />
              <text x="10" class="tip-text">
                {{ s.label }}
                <tspan class="tip-num">{{ fmtValue(s.key, hoverValues[s.key]) }}</tspan>
              </text>
            </g>
          </g>
        </template>
      </svg>
    </div>
  </div>
</template>

<style scoped>
.trend-container {
  width: 100%;
  height: 220px;
  position: relative;
  overflow: hidden;
}

/* bare 模式: 卡片高度由内容撑开, 图表用固定高度而非 flex-1 收缩,
   否则图例换行后 SVG 高度仍按旧值绘制, 内容会溢出卡片压到下一行卡片上 */
.trend-container.is-bare {
  flex: none;
  height: 200px;
}

svg {
  display: block;
}

.grid-line {
  stroke: color-mix(in srgb, var(--color-text-main) 6%, transparent);
  stroke-width: 1;
}

.hover-line {
  stroke: color-mix(in srgb, var(--color-text-main) 22%, transparent);
  stroke-width: 1;
  stroke-dasharray: 3, 3;
}

.axis-text {
  font-size: 9px;
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  fill: color-mix(in srgb, var(--color-text-main) 38%, transparent);
  user-select: none;
}

.power-axis {
  fill: color-mix(in srgb, #F43F5E 55%, transparent);
}

.tip-time {
  font-size: 11px;
  font-weight: 700;
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  fill: var(--color-text-main);
}

.tip-text {
  font-size: 10px;
  fill: color-mix(in srgb, var(--color-text-main) 65%, transparent);
}

.tip-num {
  font-weight: 700;
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  fill: var(--color-text-main);
}

.trend-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 3px 9px;
  border-radius: 999px;
  font-size: 11px;
  color: color-mix(in srgb, var(--color-text-main) 78%, transparent);
  border: 1px solid color-mix(in srgb, var(--color-text-main) 10%, transparent);
  background: color-mix(in srgb, var(--color-text-main) 3%, transparent);
  transition: opacity 0.15s ease, border-color 0.15s ease;
}

.trend-chip:hover {
  border-color: color-mix(in srgb, var(--color-text-main) 22%, transparent);
}

.trend-chip.off {
  opacity: 0.35;
}

.trend-dot {
  width: 6px;
  height: 6px;
  border-radius: 999px;
}
</style>
