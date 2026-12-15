<script setup lang="ts">
import {computed, onMounted, onUnmounted, ref} from 'vue'
import {CPU, Fan, NvidiaGpu} from '@/utils/bridge.ts'
import {POLL_INTERVAL_FAN_SPEED} from '@/constants'

/**
 * 实时趋势图: 温度 + 风扇转速 + CPU/GPU 功耗。
 * 三条 Y 轴: 左=温度(℃), 右内=转速(RPM), 右外=功耗(W)。
 * 全部系列共用图例开关与悬浮读数 —— 鼠标一划就能看到同一时刻的六项值。
 *
 * bare: 去掉外层卡片外壳, 由调用方提供自己的卡片容器 (主页与其他页面卡片样式不同)。
 */
const props = withDefaults(defineProps<{ bare?: boolean }>(), { bare: false })

const INTERVAL = POLL_INTERVAL_FAN_SPEED
const WINDOW_SECONDS = 300 // 保留 5 分钟
const MAX_POINTS = Math.max(2, Math.round((WINDOW_SECONDS * 1000) / INTERVAL))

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
  cpuPower: '#F43F5E',
  gpuPower: '#22D3EE',
} as const

type SeriesKey = keyof typeof COLOR
type Axis = 'temp' | 'rpm' | 'power'

const SERIES: { key: SeriesKey; label: string; axis: Axis; unit: string }[] = [
  { key: 'cpuTemp', label: 'CPU', axis: 'temp', unit: '°C' },
  { key: 'gpuTemp', label: 'GPU', axis: 'temp', unit: '°C' },
  { key: 'cpuFan', label: 'CPU 风扇', axis: 'rpm', unit: 'RPM' },
  { key: 'gpuFan', label: 'GPU 风扇', axis: 'rpm', unit: 'RPM' },
  { key: 'cpuPower', label: 'CPU 功耗', axis: 'power', unit: 'W' },
  { key: 'gpuPower', label: 'GPU 功耗', axis: 'power', unit: 'W' },
]

const visible = ref<Record<SeriesKey, boolean>>({
  cpuTemp: true,
  gpuTemp: true,
  cpuFan: true,
  gpuFan: true,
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
  const peak = Math.max(...data.value.cpuFan, ...data.value.gpuFan, 0)
  return Math.max(RPM_AXIS_MIN, Math.ceil((peak * 1.15) / 1000) * 1000)
})

/** 功耗轴上限: 按峰值 ×1.15 向上取整到 10W 档, 下限 40W 免得空载时曲线贴天花板 */
const powerMax = computed(() => {
  const peak = Math.max(...data.value.cpuPower, ...data.value.gpuPower, 0)
  return Math.max(POWER_AXIS_MIN, Math.ceil((peak * 1.15) / POWER_AXIS_STEP) * POWER_AXIS_STEP)
})

function xAt(i: number, len: number) {
  if (len <= 1) return PAD.left
  return PAD.left + (i / (MAX_POINTS - 1)) * chartW.value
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
  return SERIES.find((s) => s.key === key)?.axis ?? 'temp'
}

function yOf(key: SeriesKey, v: number) {
  const axis = axisOf(key)
  if (axis === 'rpm') return yRpm(v)
  if (axis === 'power') return yPower(v)
  return yTemp(v)
}

/** 折线点串: 数据不足时右对齐, 让曲线从右侧生长 */
function pointsOf(key: SeriesKey) {
  const arr = data.value[key]
  const offset = MAX_POINTS - arr.length
  return arr
    .map((v, i) => `${xAt(offset + i, arr.length).toFixed(1)},${yOf(key, v).toFixed(1)}`)
    .join(' ')
}

const paths = computed(() => {
  const out = {} as Record<SeriesKey, string>
  for (const s of SERIES) out[s.key] = pointsOf(s.key)
  return out
})

const latest = computed(() => {
  const out = {} as Record<SeriesKey, number>
  for (const s of SERIES) {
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
  const n = stamps.value.length
  if (n === 0) return [] as { x: number; text: string }[]
  const marks = [0, Math.floor(n / 2), n - 1].filter((i, idx, arr) => arr.indexOf(i) === idx && i >= 0)
  return marks.map((i) => ({
    x: xAt(MAX_POINTS - n + i, n),
    text: fmtTime(stamps.value[i]!),
  }))
})

function onMouseMove(e: MouseEvent) {
  const n = stamps.value.length
  if (!container.value || n === 0) return
  const rect = container.value.getBoundingClientRect()
  const mx = e.clientX - rect.left - PAD.left
  const slot = Math.round((mx / Math.max(1, chartW.value)) * (MAX_POINTS - 1))
  const idx = slot - (MAX_POINTS - n)
  hoverIndex.value = idx >= 0 && idx < n ? idx : null
}

function push(key: SeriesKey, v: number) {
  const arr = data.value[key]
  arr.push(Number.isFinite(v) ? v : 0)
  if (arr.length > MAX_POINTS) arr.splice(0, arr.length - MAX_POINTS)
}

async function poll() {
  if (!running) return

  let cpuFan = 0
  let gpuFan = 0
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

  push('cpuTemp', cpuTemp)
  push('gpuTemp', gpuTemp)
  push('cpuFan', cpuFan)
  push('gpuFan', gpuFan)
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
  for (const s of SERIES) out[s.key] = data.value[s.key][i] ?? 0
  return out as Record<SeriesKey, number> & { time: string }
})

/** tooltip 高度随系列数走, 加系列不用再手改 */
const TIP_W = 172
const TIP_H = 44 + SERIES.length * 18

function fmtValue(key: SeriesKey, v: number) {
  const unit = SERIES.find((s) => s.key === key)?.unit ?? ''
  if (unit === 'RPM') return `${Math.round(v)} RPM`
  if (unit === 'W') return `${v.toFixed(1)} W`
  return `${v}°C`
}
</script>

<template>
  <div :class="props.bare ? 'space-y-3 flex flex-col h-full' : 'panel-card space-y-3'">
    <div class="flex justify-between items-center select-none">
      <h2 class="text-[13px] font-semibold text-gray-300 flex items-center gap-1.5">
        <span class="w-1.5 h-1.5 rounded-full bg-emerald-500 animate-pulse"></span>
        实时运行趋势
      </h2>
      <span class="text-[10px] text-gray-500 font-mono">最近 {{ WINDOW_SECONDS / 60 }} 分钟</span>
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
      :class="{ 'flex-1 min-h-0': props.bare }"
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
            :x1="xAt(MAX_POINTS - stamps.length + hoverIndex, stamps.length)"
            :x2="xAt(MAX_POINTS - stamps.length + hoverIndex, stamps.length)"
            :y1="PAD.top"
            :y2="PAD.top + chartH"
            class="hover-line"
          />
          <circle
            v-for="s in SERIES"
            v-show="visible[s.key]"
            :key="'h' + s.key"
            :cx="xAt(MAX_POINTS - stamps.length + hoverIndex, stamps.length)"
            :cy="yOf(s.key, hoverValues[s.key])"
            r="3"
            fill="#fff"
            :stroke="COLOR[s.key]"
            stroke-width="2"
          />
          <g
            :transform="`translate(${
              xAt(MAX_POINTS - stamps.length + hoverIndex, stamps.length) > width / 2
                ? xAt(MAX_POINTS - stamps.length + hoverIndex, stamps.length) - (TIP_W + 12)
                : xAt(MAX_POINTS - stamps.length + hoverIndex, stamps.length) + 12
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
