<script setup lang="ts">
import {computed, onMounted, onUnmounted, ref} from 'vue'
import {CPU, Fan, NvidiaGpu} from '@/utils/bridge.ts'
import {POLL_INTERVAL_FAN_SPEED} from '@/constants'

/**
 * 实时趋势图: CPU/GPU 温度 + 双风扇转速, 双 Y 轴 + 图例开关 + 悬浮读数。
 * 取代原先按"轨道"分区的 10 点遥测条 —— 那种画法看不出趋势, 也读不出具体时间点。
 */

const INTERVAL = POLL_INTERVAL_FAN_SPEED
const WINDOW_SECONDS = 300 // 保留 5 分钟
const MAX_POINTS = Math.max(2, Math.round((WINDOW_SECONDS * 1000) / INTERVAL))

const TEMP_MIN = 30
const TEMP_MAX = 90
const RPM_AXIS_MIN = 4000

const COLOR = {
  cpuTemp: '#3B82F6',
  gpuTemp: '#F59E0B',
  cpuFan: '#10B981',
  gpuFan: '#8B5CF6',
} as const

type SeriesKey = keyof typeof COLOR

const SERIES: { key: SeriesKey; label: string; axis: 'temp' | 'rpm'; unit: string }[] = [
  { key: 'cpuTemp', label: 'CPU', axis: 'temp', unit: '°C' },
  { key: 'gpuTemp', label: 'GPU', axis: 'temp', unit: '°C' },
  { key: 'cpuFan', label: '风扇 RPM', axis: 'rpm', unit: 'RPM' },
  { key: 'gpuFan', label: 'GPU 风扇', axis: 'rpm', unit: 'RPM' },
]

const visible = ref<Record<SeriesKey, boolean>>({
  cpuTemp: true,
  gpuTemp: true,
  cpuFan: true,
  gpuFan: true,
})

const container = ref<HTMLElement | null>(null)
const width = ref(600)
const height = ref(220)

const data = ref<Record<SeriesKey, number[]>>({
  cpuTemp: [],
  gpuTemp: [],
  cpuFan: [],
  gpuFan: [],
})
const stamps = ref<number[]>([])
const hoverIndex = ref<number | null>(null)

let timer: number | null = null
let running = true
let resizeObserver: ResizeObserver | null = null

const PAD = { left: 34, right: 40, top: 14, bottom: 24 }

const chartW = computed(() => Math.max(0, width.value - PAD.left - PAD.right))
const chartH = computed(() => Math.max(0, height.value - PAD.top - PAD.bottom))

const rpmMax = computed(() => {
  const peak = Math.max(...data.value.cpuFan, ...data.value.gpuFan, 0)
  return Math.max(RPM_AXIS_MIN, Math.ceil((peak * 1.15) / 1000) * 1000)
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

function yOf(key: SeriesKey, v: number) {
  return SERIES.find((s) => s.key === key)?.axis === 'rpm' ? yRpm(v) : yTemp(v)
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
  const pick = (k: SeriesKey) => {
    const arr = data.value[k]
    return arr.length ? arr[arr.length - 1]! : 0
  }
  return {
    cpuTemp: pick('cpuTemp'),
    gpuTemp: pick('gpuTemp'),
    cpuFan: pick('cpuFan'),
    gpuFan: pick('gpuFan'),
  }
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

  push('cpuTemp', cpuTemp)
  push('gpuTemp', gpuTemp)
  push('cpuFan', cpuFan)
  push('gpuFan', gpuFan)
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
  return {
    time: fmtTime(stamps.value[i] ?? Date.now()),
    cpuTemp: data.value.cpuTemp[i] ?? 0,
    gpuTemp: data.value.gpuTemp[i] ?? 0,
    cpuFan: data.value.cpuFan[i] ?? 0,
    gpuFan: data.value.gpuFan[i] ?? 0,
  }
})
</script>

<template>
  <div class="panel-card space-y-3">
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
        <span class="text-gray-600">{{ s.unit === 'RPM' ? '' : s.unit }}</span>
      </button>
    </div>

    <div
      ref="container"
      class="trend-container"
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

        <!-- 右轴 (转速) -->
        <g>
          <template v-for="t in rpmTicks" :key="'r' + t.v">
            <text :x="width - PAD.right + 6" :y="t.y + 3" class="axis-text" text-anchor="start">
              {{ t.v }}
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

        <!-- 折线 -->
        <polyline
          v-for="s in SERIES"
          v-show="visible[s.key]"
          :key="'p' + s.key"
          :points="paths[s.key]"
          fill="none"
          :stroke="COLOR[s.key]"
          stroke-width="1.6"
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
                ? xAt(MAX_POINTS - stamps.length + hoverIndex, stamps.length) - 172
                : xAt(MAX_POINTS - stamps.length + hoverIndex, stamps.length) + 12
            }, ${PAD.top + 4})`"
            style="pointer-events: none"
          >
            <rect
              width="160"
              height="104"
              rx="8"
              style="fill: var(--color-popover-bg); stroke: color-mix(in srgb, var(--color-text-main) 8%, transparent)"
              stroke-width="1"
            />
            <text x="12" y="20" class="tip-time">{{ hoverValues.time }}</text>
            <g transform="translate(12, 40)">
              <circle r="3" :fill="COLOR.cpuTemp" cy="-3" />
              <text x="10" class="tip-text">
                CPU <tspan class="tip-num">{{ hoverValues.cpuTemp }}°C</tspan>
              </text>
            </g>
            <g transform="translate(12, 58)">
              <circle r="3" :fill="COLOR.gpuTemp" cy="-3" />
              <text x="10" class="tip-text">
                GPU <tspan class="tip-num">{{ hoverValues.gpuTemp }}°C</tspan>
              </text>
            </g>
            <g transform="translate(12, 76)">
              <circle r="3" :fill="COLOR.cpuFan" cy="-3" />
              <text x="10" class="tip-text">
                风扇 <tspan class="tip-num">{{ hoverValues.cpuFan }} RPM</tspan>
              </text>
            </g>
            <g transform="translate(12, 94)">
              <circle r="3" :fill="COLOR.gpuFan" cy="-3" />
              <text x="10" class="tip-text">
                GPU 风扇 <tspan class="tip-num">{{ hoverValues.gpuFan }} RPM</tspan>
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
