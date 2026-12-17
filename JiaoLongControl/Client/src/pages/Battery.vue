<script setup lang="ts">
import {computed, onMounted, onUnmounted, ref} from 'vue'
import {Message, Modal} from '@arco-design/web-vue'
import {useConfigStore} from '@/stores/config'
import {Battery, SystemInfo} from '@/utils/bridge'
import type {BatteryStatusType} from '@/types/config'

/**
 * 电池页:「电池充电阈值」(宝龙达 EC mailbox 协议, BM5235/MRID6)。
 *
 * 风险防护全在前端可见:
 *   - 写入默认关闭 (Battery.AllowWrite), 打开需二次确认
 *   - 启用/恢复前弹确认框; 启用要求接通电源与合理区间
 *   - 通道锁定 (Poisoned) 时展示原因, 仅允许人工「重置通道」
 *   - 0x83C1 bit4 关机标志只读展示
 */
const configStore = useConfigStore()

const status = ref<BatteryStatusType | null>(null)
const busy = ref(false)
const low = ref(60)
const high = ref(80)
let timer: number | null = null

const cfg = computed(() => configStore.config?.Battery)
const allowWrite = computed(() => !!cfg.value?.AllowWrite)
const allowInitialDischarge = computed(() => !!cfg.value?.AllowInitialDischarge)

const presets = [
  {l: 60, h: 80},
  {l: 40, h: 60},
  {l: 50, h: 80},
  {l: 80, h: 90},
]

const validRange = computed(
  () =>
    Number.isInteger(low.value) &&
    Number.isInteger(high.value) &&
    low.value >= 1 &&
    high.value <= 100 &&
    low.value < high.value,
)

// 仅固件原生阈值模式 (0x48) 视为「阈值已启用」; 0x02 为过渡策略态, 不算启用
const enabled = computed(() => !!status.value?.Available && status.value.Mode === 0x48)
const canRestore = computed(() => !!status.value?.Available && status.value.Mode !== 0x00)

/** 展示用系统电量 (与任务栏一致); 读不到时退回 EC 0x847C 读数 */
const displaySoc = computed(() => {
  const s = status.value
  if (!s?.Available) return 0
  return s.WindowsSoc >= 0 ? s.WindowsSoc : s.Soc
})

const modeText = computed(() => {
  const s = status.value
  if (!s) return '--'
  if (s.Mode === 0x48) return '阈值已启用（固件原生）'
  if (s.Mode === 0x02) return '固件策略态'
  if (s.Mode === 0x00) return '默认充电'
  return `未知 (0x${s.Mode.toString(16).toUpperCase().padStart(2, '0')})`
})

const chargeText = computed(() => {
  const s = status.value
  if (!s) return '--'
  if (s.Charging) return '充电中'
  if (s.Discharging) return '放电中'
  return '未在充放电'
})

const socBarClass = computed(() => {
  const s = status.value
  if (!s) return 'bg-gray-500'
  if (s.Discharging) return 'bg-amber-400'
  if (s.Charging) return 'bg-emerald-400'
  if (s.Soc >= 95) return 'bg-emerald-500'
  return 'bg-sky-400'
})

const canEnable = computed(
  () =>
    !!status.value?.Available &&
    !busy.value &&
    !status.value?.Poisoned &&
    allowWrite.value &&
    validRange.value,
)

const activeSame = computed(() => {
  const s = status.value
  return (
    !!s?.Available &&
    s.Mode === 0x48 &&
    s.NativeLow === low.value &&
    s.NativeHigh === high.value
  )
})

const hintText = computed(() => {
  const s = status.value
  if (s?.Poisoned) return 'EC 通道已锁定，请先重置通道'
  if (activeSame.value)
    return `当前阈值 ${low.value}% ~ ${high.value}% 已启用；修改参数后可再次点击更新`
  if (!allowWrite.value) return '先在右侧打开「允许写入 EC」'
  if (!validRange.value) return '需满足 0 < 下限 < 上限 ≤ 100'
  if (s && !s.AcOnline) return '请接通电源后再启用'
  if (s && displaySoc.value >= high.value && !allowInitialDischarge.value)
    return `当前电量 ${displaySoc.value}% ≥ 上限，请先放电到低于上限（或勾选高电量初始化放电）`
  return '写入前会再次校验；失败不会自动重试'
})

async function refresh() {
  try {
    const res = await Battery.GetStatus()
    if (res.Data) {
      // 偶发读取超时/EC 忙时保留上一次有效数据, 只有通道确实被锁定或还没拿到过数据才覆盖
      if (res.Success || !status.value?.Available || res.Data.Poisoned) {
        status.value = res.Data
      }
    }
  } catch (e) {
    console.error('读取电池状态失败:', e)
  }
}

function applyPreset(p: {l: number; h: number}) {
  low.value = p.l
  high.value = p.h
}

function onToggleAllowWrite(next: string | number | boolean) {
  if (typeof next !== 'boolean') return
  if (!next) {
    void setAllowWrite(false)
    return
  }
  Modal.warning({
    title: '允许写入 EC',
    content:
      '打开后，「启用充电阈值」会真正向 EC mailbox 写入阈值并触发固件充电策略切换。' +
      '写入过程中如被中断或与其它 EC 工具并发访问，可能造成 EC 状态异常。确认打开？',
    hideCancel: false,
    okText: '我已了解，允许写入',
    cancelText: '取消',
    onOk: () => {
      void setAllowWrite(true)
    },
  })
}

async function setAllowWrite(val: boolean) {
  if (!configStore.config) return
  const c = configStore.config.Battery
  const prev = c.AllowWrite
  busy.value = true
  try {
    c.AllowWrite = val
    const res = await configStore.saveConfig()
    if (!res?.Success) {
      c.AllowWrite = prev
      Message.error(res?.Message || '保存配置失败')
      return
    }
    if (val) Message.warning('已允许写入 EC，请谨慎启用阈值')
  } catch {
    c.AllowWrite = prev
    Message.error('保存配置失败')
  } finally {
    busy.value = false
    await refresh()
  }
}

function onToggleInitialDischarge(next: string | number | boolean) {
  if (typeof next !== 'boolean' || !configStore.config) return
  if (!next) {
    void setInitialDischarge(false)
    return
  }
  Modal.warning({
    title: '允许高电量初始化放电',
    content:
      '当电量 ≥ 上限时启用阈值，固件初始化分支可能会先停充、甚至消耗电池放电到上限以下。' +
      '确认允许这一行为？',
    hideCancel: false,
    okText: '允许',
    cancelText: '取消',
    onOk: () => {
      void setInitialDischarge(true)
    },
  })
}

async function setInitialDischarge(val: boolean) {
  if (!configStore.config) return
  const c = configStore.config.Battery
  const prev = c.AllowInitialDischarge
  busy.value = true
  try {
    c.AllowInitialDischarge = val
    const res = await configStore.saveConfig()
    if (!res?.Success) {
      c.AllowInitialDischarge = prev
      Message.error(res?.Message || '保存配置失败')
    }
  } catch {
    c.AllowInitialDischarge = prev
    Message.error('保存配置失败')
  } finally {
    busy.value = false
    await refresh()
  }
}

function askEnable() {
  if (!configStore.config || busy.value) return
  if (!cfg.value?.AllowWrite) {
    Message.warning('请先打开「允许写入 EC」开关')
    return
  }
  if (!validRange.value) {
    Message.warning('参数无效：需满足 0 < 下限 < 上限 ≤ 100')
    return
  }
  const l = low.value
  const h = high.value
  Modal.warning({
    title: '启用电池充电阈值',
    content:
      `将向 EC 写入充电区间 ${l}% ~ ${h}%：电量 ≤ ${l}% 时开始充电，达到 ${h}% 后停止充电。` +
      '固件接管后无需本程序驻留。确认启用？',
    hideCancel: false,
    okText: '确认启用',
    cancelText: '取消',
    onOk: () => {
      void doEnable()
    },
  })
}

async function doEnable() {
  if (!configStore.config) return
  busy.value = true
  try {
    const c = configStore.config.Battery
    c.Low = low.value
    c.High = high.value
    const saved = await configStore.saveConfig()
    if (!saved?.Success) {
      Message.error(saved?.Message || '保存配置失败')
      return
    }
    const res = await Battery.Enable(low.value, high.value, !!c.AllowInitialDischarge)
    if (res.Data) status.value = res.Data
    if (res.Success) Message.success(res.Message || '已启用充电阈值')
    else Message.error(res.Message || '启用失败')
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '启用失败')
  } finally {
    busy.value = false
  }
}

function askDisable() {
  if (busy.value) return
  Modal.warning({
    title: '恢复默认充电',
    content: '将向 EC 写入恢复默认命令（0x8151=0x0F），取消充电阈值限制，电池按原厂策略充到 100%。确认？',
    hideCancel: false,
    okText: '恢复默认',
    cancelText: '取消',
    onOk: () => {
      void doDisable()
    },
  })
}

async function doDisable() {
  busy.value = true
  try {
    const res = await Battery.Disable()
    if (res.Data) status.value = res.Data
    if (res.Success) Message.success(res.Message || '已恢复默认充电')
    else Message.error(res.Message || '恢复失败')
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '恢复失败')
  } finally {
    busy.value = false
  }
}

async function resetChannel() {
  if (busy.value) return
  busy.value = true
  try {
    const res = await Battery.ResetChannel()
    if (res.Success) {
      Message.success('EC 通道已重置')
      await refresh()
    } else {
      Message.error(res.Message || '重置失败')
    }
  } catch {
    Message.error('重置失败')
  } finally {
    busy.value = false
  }
}

function openSource() {
  void SystemInfo.OpenUrl('https://github.com/Zcodeoooo/JiaoLong16Pro-Battery-threshold')
}

onMounted(async () => {
  if (!configStore.config) {
    try {
      await configStore.fetchConfig()
    } catch {
      /* 后端未就绪时忽略 */
    }
  }
  if (configStore.config?.Battery) {
    low.value = configStore.config.Battery.Low ?? 60
    high.value = configStore.config.Battery.High ?? 80
  }
  await refresh()
  timer = window.setInterval(() => {
    if (!document.hidden && !busy.value) void refresh()
  }, 15000)
})

onUnmounted(() => {
  if (timer !== null) {
    clearInterval(timer)
    timer = null
  }
})
</script>

<template>
  <div class="h-full overflow-y-auto text-ink p-6 no-scrollbar">
    <div class="max-w-[1150px] mx-auto space-y-5">
      <!-- 头部 -->
      <div class="flex items-end justify-between gap-4 flex-wrap">
        <div>
          <h1 class="text-2xl font-bold tracking-wide">电池</h1>
          <p class="text-[13px] text-gray-500 mt-1">
            查看电池状态并设置充电阈值（宝龙达 EC mailbox）。长时间插电建议限制在 60% ~ 80%。
          </p>
        </div>
        <div class="flex items-center gap-2">
          <a-tag
            v-if="status?.Available"
            size="small"
            :color="status.AcOnline ? 'green' : 'orange'"
            bordered
          >
            {{ status.AcOnline ? '已接电源' : '电池供电' }}
          </a-tag>
          <button
            class="px-3 py-1.5 rounded-lg text-xs font-medium text-gray-400 hover:text-ink border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.05] transition disabled:opacity-40"
            :disabled="busy"
            @click="refresh"
          >
            刷新状态
          </button>
        </div>
      </div>

      <!-- 通道锁定 / 驱动状态 / 错误 -->
      <div
        v-if="status?.Poisoned"
        class="rounded-xl border border-rose-500/30 bg-rose-500/[0.06] px-4 py-3 text-[12px] leading-relaxed text-rose-400 flex items-center justify-between gap-3"
      >
        <span>
          EC 通道已锁定：{{ status.PoisonReason }}。已停止一切 EC 读写，不会自动重试；确认状态后再重置。
        </span>
        <button
          class="shrink-0 px-3 py-1.5 rounded-lg text-xs font-semibold border border-rose-500/30 hover:bg-rose-500/10 transition disabled:opacity-40"
          :disabled="busy"
          @click="resetChannel"
        >
          重置通道
        </button>
      </div>
      <div
        v-else-if="status && !status.DriverReady"
        class="rounded-xl border border-amber-500/30 bg-amber-500/[0.06] px-4 py-3 text-[12px] text-amber-400"
      >
        EC 驱动未初始化：请以管理员身份运行本软件后再查看电池状态。
      </div>
      <div
        v-else-if="status && !status.Available && status.Error"
        class="rounded-xl border border-amber-500/30 bg-amber-500/[0.06] px-4 py-3 text-[12px] text-amber-400"
      >
        {{ status.Error }}
      </div>

      <!-- 状态概览 -->
      <div class="grid grid-cols-2 md:grid-cols-4 gap-3">
        <div class="panel-card !p-4">
          <div class="text-[11px] text-gray-500">电池电量</div>
          <div class="mt-1 flex items-baseline gap-1">
            <span class="text-[26px] font-mono font-bold text-ink leading-none">
              {{ status?.Available ? displaySoc : '--' }}
            </span>
            <span v-if="status?.Available" class="text-[12px] text-gray-500">%</span>
          </div>
          <div class="mt-3 h-1.5 rounded-full bg-ink/10 overflow-hidden">
            <div
              class="h-full rounded-full transition-all duration-500"
              :class="socBarClass"
              :style="{width: `${status?.Available ? Math.min(100, displaySoc) : 0}%`}"
            ></div>
          </div>
          <div
            v-if="status?.Available && status.WindowsSoc >= 0 && status.WindowsSoc !== status.Soc"
            class="mt-1.5 text-[10px] text-gray-600"
            :title="`系统电量 ${status.WindowsSoc}% · EC 0x847C 原始读数 ${status.Soc}%`"
          >
            系统电量 · EC 原始 {{ status.Soc }}%
          </div>
        </div>
        <div class="panel-card !p-4">
          <div class="text-[11px] text-gray-500">电源与充电</div>
          <div class="mt-2 text-[14px] font-semibold text-ink">
            {{ status?.Available ? (status.AcOnline ? '接通电源' : '电池供电') : '--' }}
          </div>
          <div class="mt-1 text-[11px] text-gray-500">
            {{ status?.Available ? chargeText : '等待读取…' }}
          </div>
        </div>
        <div class="panel-card !p-4">
          <div class="text-[11px] text-gray-500">充电阈值</div>
          <div
            class="mt-2 text-[14px] font-semibold font-mono"
            :class="enabled ? 'text-emerald-400' : 'text-ink'"
          >
            <template v-if="enabled">{{ status?.NativeLow }}% ~ {{ status?.NativeHigh }}%</template>
            <template v-else>{{ status?.Available ? '未启用' : '--' }}</template>
          </div>
          <div class="mt-1 text-[11px]" :class="enabled ? 'text-emerald-400/80' : 'text-gray-500'">
            {{ enabled ? '由 EC 固件自主维持' : '按原厂策略充满到 100%' }}
          </div>
        </div>
        <div class="panel-card !p-4">
          <div class="text-[11px] text-gray-500">EC 模式</div>
          <div class="mt-2 text-[13px] font-semibold text-ink">{{ modeText }}</div>
          <div class="mt-1 text-[11px] text-gray-500 font-mono">
            {{ status?.FirmwareVersion ? `固件 ${status.FirmwareVersion}` : '固件版本 --' }}
          </div>
        </div>
      </div>

      <!-- 阈值设置 + 风险控制 -->
      <div class="grid grid-cols-1 lg:grid-cols-5 gap-5">
        <!-- 左：充电阈值设置 -->
        <div class="lg:col-span-3 panel-card space-y-4">
          <div>
            <h3 class="text-[14px] font-semibold text-ink">充电阈值设置</h3>
            <p class="text-[11px] text-gray-500 mt-1">
              电量 ≤ 下限时开始充电，达到上限后停止充电；写入由 EC 固件执行，本程序无需驻留。
            </p>
          </div>

          <div class="flex flex-wrap items-center gap-x-5 gap-y-3">
            <div class="flex items-center gap-2">
              <span class="text-[12px] text-gray-400">充电下限</span>
              <a-input-number
                v-model="low"
                size="small"
                :min="1"
                :max="99"
                :step="5"
                style="width: 104px"
              />
              <span class="text-[12px] text-gray-500">%</span>
            </div>
            <div class="flex items-center gap-2">
              <span class="text-[12px] text-gray-400">充电上限</span>
              <a-input-number
                v-model="high"
                size="small"
                :min="2"
                :max="100"
                :step="5"
                style="width: 104px"
              />
              <span class="text-[12px] text-gray-500">%</span>
            </div>
            <div class="flex items-center gap-2">
              <button
                v-for="p in presets"
                :key="`${p.l}-${p.h}`"
                class="px-2.5 py-1 rounded-md text-[11px] font-mono text-gray-400 hover:text-ink border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.05] transition"
                @click="applyPreset(p)"
              >
                {{ p.l }}~{{ p.h }}%
              </button>
            </div>
          </div>

          <div class="h-px bg-ink/[0.06]"></div>

          <div class="flex flex-wrap items-center gap-3">
            <button
              class="px-4 py-2 rounded-lg text-xs font-semibold text-emerald-400 border border-emerald-500/25 hover:border-emerald-400/50 bg-emerald-500/[0.06] disabled:opacity-40 transition"
              :disabled="!canEnable || busy"
              @click="askEnable"
            >
              {{ busy ? '执行中…' : '启用充电阈值' }}
            </button>
            <button
              class="px-4 py-2 rounded-lg text-xs font-semibold text-amber-400 border border-amber-500/25 hover:border-amber-400/50 bg-amber-500/[0.06] disabled:opacity-40 transition"
              :disabled="busy || !canRestore"
              @click="askDisable"
            >
              恢复默认充电
            </button>
            <span class="text-[11px] text-gray-500">{{ hintText }}</span>
          </div>
        </div>

        <!-- 右：写入与风险控制 -->
        <div class="lg:col-span-2 panel-card space-y-3">
          <h3 class="text-[14px] font-semibold text-ink">写入与风险控制</h3>

          <label class="flex items-start gap-2.5 cursor-pointer">
            <a-switch
              size="small"
              :model-value="allowWrite"
              :disabled="busy || !configStore.config"
              @change="onToggleAllowWrite"
            />
            <span class="text-[12px] text-gray-400 leading-snug">
              允许写入 EC
              <span class="block text-[10px] text-gray-500">
                默认关闭；未开启时只能查看状态，无法启用/修改阈值
              </span>
            </span>
          </label>

          <label class="flex items-start gap-2.5" :class="allowWrite ? 'cursor-pointer' : 'opacity-50'">
            <a-checkbox
              :model-value="allowInitialDischarge"
              :disabled="!allowWrite || busy"
              @change="onToggleInitialDischarge"
            />
            <span class="text-[12px] text-gray-400 leading-snug">
              允许高电量初始化放电
              <span class="block text-[10px] text-gray-500">
                电量 ≥ 上限时启用可能触发固件先停充甚至放电
              </span>
            </span>
          </label>

          <div class="h-px bg-ink/[0.06]"></div>

          <div class="grid grid-cols-2 gap-x-4 gap-y-1.5 text-[11px]">
            <div class="text-gray-500">通道状态</div>
            <div class="font-mono" :class="status?.Poisoned ? 'text-rose-400' : 'text-emerald-400'">
              {{ status?.Poisoned ? '已锁定' : status?.Available ? '正常' : '--' }}
            </div>
            <div class="text-gray-500">关机标志 (0x83C1 bit4)</div>
            <div class="font-mono text-ink">{{ status?.ShutdownFlag ? '1' : '0' }} <span class="text-gray-600">只读</span></div>
            <div class="text-gray-500">EC 模式码</div>
            <div class="font-mono text-ink">
              {{ status?.Available ? `0x${status.Mode.toString(16).toUpperCase().padStart(2, '0')}` : '--' }}
            </div>
            <div class="text-gray-500">状态码</div>
            <div class="font-mono text-ink">
              {{ status?.Available ? `0x${status.State.toString(16).toUpperCase().padStart(2, '0')}` : '--' }}
            </div>
          </div>
        </div>
      </div>

      <!-- 风险说明与来源 -->
      <div class="rounded-xl border border-ink/10 bg-ink/[0.02] px-4 py-3 text-[11px] text-gray-500 leading-relaxed space-y-1.5">
        <p>
          <span class="font-semibold text-gray-400">安全机制：</span>
          参数只接受 0 &lt; 下限 &lt; 上限 ≤ 100；启用前校验接通电源、电池存在与电量低于上限；提交前后逐项回读校验
          （mailbox 结果 0x55 / 模式 / 阈值）；通讯或校验失败后通道立即锁定并停止一切 EC 访问，只能人工「重置通道」，绝不自动重试；
          写入白名单仅限 mailbox 子命令与阈值参数，不写固件内部状态。
        </p>
        <p>
          关机 / 睡眠 / EC 复位后阈值是否保持由固件决定，尚未完整实测。协议参考：
          <button
            class="underline underline-offset-2 hover:text-ink text-gray-500"
            @click="openSource"
          >
            github.com/Zcodeoooo/JiaoLong16Pro-Battery-threshold
          </button>
        </p>
      </div>
    </div>
  </div>
</template>
