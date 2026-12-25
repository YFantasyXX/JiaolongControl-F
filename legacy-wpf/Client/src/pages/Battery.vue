<script setup lang="ts">
import {computed, onMounted, onUnmounted, ref} from 'vue'
import {Message, Modal} from '@arco-design/web-vue'
import {useConfigStore} from '@/stores/config'
import {Battery, Maintenance, SystemInfo} from '@/utils/bridge'
import type {
  BatteryHealthType,
  BatteryPowerHistoryType,
  BatteryStatusType,
  EcDiagnosticsType,
} from '@/types/config'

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
const health = ref<BatteryHealthType | null>(null)
const healthBusy = ref(false)
const diag = ref<EcDiagnosticsType | null>(null)
const diagBusy = ref(false)
const powerHist = ref<BatteryPowerHistoryType | null>(null)
const powerWindow = ref(5)
let timer: number | null = null
let powerTimer: number | null = null

const cfg = computed(() => configStore.config?.Battery)
const allowWrite = computed(() => !!cfg.value?.AllowWrite)
const allowInitialDischarge = computed(() => !!cfg.value?.AllowInitialDischarge)
const guardEnabled = computed(() => !!cfg.value?.GuardEnabled)

/** EC 适配器类型原始码 (0..255; -1 未识别) */
const acTypeText = computed(() => {
  const t = status.value?.AcType
  if (t === undefined || t === null || t < 0) return '未识别'
  return `0x${t.toString(16).toUpperCase().padStart(2, '0')}`
})

const healthCapacityText = computed(() => {
  const h = health.value
  if (!h?.Supported) return '--'
  return `${(h.FullChargedCapacityMwh / 1000).toFixed(1)} / ${(h.DesignedCapacityMwh / 1000).toFixed(1)} Wh`
})

const healthTitle = computed(() => {
  const h = health.value
  if (!h?.Supported) return '系统未提供电池健康数据'
  const maxWh = (h.FullChargedCapacityMwh / 1000).toFixed(1)
  const rawWh = (h.RawFullChargedCapacityMwh / 1000).toFixed(1)
  return (
    `估算值 = 满充容量 ÷ 出厂设计容量，不是实际寿命。` +
    `满充容量由电池电量计动态学习，会随校准/温度/充放电区间波动；` +
    `这里取本次运行内最高读数 ${maxWh} Wh（当前读数 ${rawWh} Wh）。` +
    `充满至 100% 并静置 1~2 小时后读数更准。`
  )
})

const powerText = computed(() => {
  const h = health.value
  if (!h) return '--'
  if (h.ChargeRateMw > 0) return `充电 ${(h.ChargeRateMw / 1000).toFixed(1)} W`
  if (h.DischargeRateMw > 0) return `放电 ${(h.DischargeRateMw / 1000).toFixed(1)} W`
  return '0.0 W'
})

const healthBarClass = computed(() => {
  const h = health.value
  if (!h?.Supported) return 'bg-gray-500'
  if (h.HealthPercent >= 85) return 'bg-emerald-400'
  if (h.HealthPercent >= 70) return 'bg-amber-400'
  return 'bg-rose-400'
})

const healthBarWidth = computed(() => {
  const h = health.value
  return `${h?.Supported ? Math.min(100, Math.max(0, h.HealthPercent)) : 0}%`
})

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
  if (s.Mode === 0x02) return s.Paused ? '充电已暂停（固件策略态）' : '固件策略态'
  if (s.Mode === 0x00) return '默认充电'
  return `未知 (0x${s.Mode.toString(16).toUpperCase().padStart(2, '0')})`
})

/** 阈值模式已生效但电量高于上限仍在充电 (固件未停充) */
const overHighCharging = computed(() => {
  const s = status.value
  return (
    !!s?.Available &&
    s.Mode === 0x48 &&
    s.AcOnline &&
    s.Charging &&
    displaySoc.value > (s.NativeHigh ?? 100)
  )
})

const chargeText = computed(() => {
  const s = status.value
  if (!s) return '--'
  if (s.Paused) return '已暂停充电'
  if (s.FullChargeOnceActive) return '充满一次中'
  if (overHighCharging.value) return '阈值未停充 · 仍在充电'
  if (s.Charging) return '充电中'
  if (s.Discharging) return '放电中'
  if (s.Mode === 0x48 && s.AcOnline && displaySoc.value > (s.NativeHigh ?? 100))
    return '已停充（电量高于上限，不会主动放电）'
  return '未充放电'
})

const socBarClass = computed(() => {
  const s = status.value
  if (!s) return 'bg-gray-500'
  if (s.Discharging) return 'bg-amber-400'
  if (s.Charging) return 'bg-emerald-400'
  if (displaySoc.value >= 95) return 'bg-emerald-500'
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
  if (s?.Paused)
    return s.GuardEnabled
      ? '充电已暂停中；点「恢复充电」会按当前阈值重新启用（电量高于上限时会被拦截）'
      : '充电已暂停中；点「恢复充电」按默认策略继续充电'
  if (s?.FullChargeOnceActive)
    return `充满一次进行中：原阈值 ${s.FullChargeOnceLow}% ~ ${s.FullChargeOnceHigh}%，充满后自动恢复`
  if (activeSame.value)
    return `当前阈值 ${low.value}% ~ ${high.value}% 已启用；修改参数后可再次点击更新`
  if (!allowWrite.value) return '先在右侧打开「允许写入 EC」'
  if (!validRange.value) return '需满足 0 < 下限 < 上限 ≤ 100'
  if (s && !s.AcOnline) return '请接通电源后再启用'
  if (s && displaySoc.value >= high.value && !allowInitialDischarge.value)
    return `当前电量 ${displaySoc.value}% ≥ 上限，固件只会停止充电、不会主动放电；拔电用到 ${high.value}% 以下再启用，或勾选「允许高电量时写入阈值」`
  return '写入前会再次校验；失败不会自动重试'
})

// ===== 充电功率 / 电流曲线 (WMI 采样, 不访问 EC) =====
const CHART_W = 600
const CHART_H = 150
const CHART_PAD_X = 14
const CHART_PAD_Y = 14

const powerNow = computed(() => {
  const items = powerHist.value?.Items
  if (!items || !items.length) return null
  return items[items.length - 1] ?? null
})

const powerNowText = computed(() => {
  const p = powerNow.value
  if (!p) return '--'
  const w = `${p.PowerW >= 0 ? '+' : ''}${p.PowerW.toFixed(1)} W`
  const a = `${p.CurrentA >= 0 ? '+' : ''}${p.CurrentA.toFixed(2)} A`
  return `${w} · ${a} · ${p.VoltageV.toFixed(2)} V`
})

const powerColor = computed(() => {
  const w = powerNow.value?.PowerW ?? 0
  if (w > 0.05) return '#34D399'
  if (w < -0.05) return '#FBBF24'
  return '#9CA3AF'
})

/** 当前时间窗内的采样点 (按最后采样时间向前回看 powerWindow 分钟) */
const powerVisible = computed(() => {
  const items = powerHist.value?.Items ?? []
  const last = items[items.length - 1]
  if (!last) return []
  const start = last.T - powerWindow.value * 60000
  return items.filter((p) => p.T >= start)
})

const powerRange = computed(() => {
  const pts = powerVisible.value
  let max = 1
  let min = -1
  for (const p of pts) {
    if (p.PowerW > max) max = p.PowerW
    if (p.PowerW < min) min = p.PowerW
  }
  const span = Math.max(max - min, 2)
  const pad = Math.max(span * 0.15, 1)
  return {
    min: Math.floor((min - pad) / 5) * 5,
    max: Math.ceil((max + pad) / 5) * 5,
  }
})

const powerPoints = computed(() => {
  const pts = powerVisible.value
  const items = powerHist.value?.Items ?? []
  const lastItem = items[items.length - 1]
  if (!pts.length || !lastItem) return [] as {x: number; y: number}[]
  const start = lastItem.T - powerWindow.value * 60000
  const {min, max} = powerRange.value
  const span = Math.max(max - min, 1)
  const innerW = CHART_W - CHART_PAD_X * 2
  const innerH = CHART_H - CHART_PAD_Y * 2
  return pts.map((p) => ({
    x: CHART_PAD_X + ((p.T - start) / (powerWindow.value * 60000)) * innerW,
    y: CHART_PAD_Y + ((max - p.PowerW) / span) * innerH,
  }))
})

const powerLine = computed(() =>
  powerPoints.value.map((pt) => `${pt.x.toFixed(1)},${pt.y.toFixed(1)}`).join(' '),
)

const powerZeroY = computed(() => {
  const {min, max} = powerRange.value
  return CHART_PAD_Y + ((max - 0) / Math.max(max - min, 1)) * (CHART_H - CHART_PAD_Y * 2)
})

const powerArea = computed(() => {
  const pts = powerPoints.value
  const first = pts[0]
  const last = pts[pts.length - 1]
  if (!first || !last) return ''
  const baseY = powerZeroY.value
  const line = pts.map((pt) => `${pt.x.toFixed(1)} ${pt.y.toFixed(1)}`).join(' L ')
  return `M ${first.x.toFixed(1)} ${baseY.toFixed(1)} L ${line} L ${last.x.toFixed(1)} ${baseY.toFixed(1)} Z`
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
    title: '允许高电量时写入阈值',
    content:
      '电量 ≥ 上限时默认拒绝写入阈值。勾选后允许写入，固件会停止充电，但不会主动放电；' +
      '电量只会在拔电使用或自然耗电时下降。确认允许？',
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
    // 失败返回的是 Available=false 的错误快照, 直接覆盖会让整页卡片变 --; 仅成功或通道被锁定时更新
    if (res.Data && (res.Success || res.Data.Poisoned)) status.value = res.Data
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
    // 恢复默认充电 = 不再希望守护：先关守护并落盘，避免后台守护 20 秒内又写回去
    if (configStore.config?.Battery?.GuardEnabled) {
      const c = configStore.config.Battery
      c.GuardEnabled = false
      const saved = await configStore.saveConfig()
      if (!saved?.Success) {
        c.GuardEnabled = true
        Message.error(saved?.Message || '关闭阈值守护失败，已取消恢复默认')
        return
      }
    }
    const res = await Battery.Disable()
    if (res.Data && (res.Success || res.Data.Poisoned)) status.value = res.Data
    if (res.Success) Message.success(res.Message || '已恢复默认充电')
    else Message.error(res.Message || '恢复失败')
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '恢复失败')
  } finally {
    busy.value = false
  }
}

// ===== 暂停充电 / 充满一次 =====
function applyResult(res: {Success?: boolean; Message?: string; Data?: BatteryStatusType | null}, okMsg: string, failMsg: string) {
  if (res.Data && (res.Success || res.Data.Poisoned)) status.value = res.Data
  if (res.Success) Message.success(res.Message || okMsg)
  else Message.error(res.Message || failMsg)
}

function askPause() {
  if (!configStore.config || busy.value) return
  if (!cfg.value?.AllowWrite) {
    Message.warning('请先打开「允许写入 EC」开关')
    return
  }
  Modal.warning({
    title: '暂停充电',
    content:
      '将向 EC 写入暂停充电子命令（mailbox 0x8151=0x0E）：固件会停止向电池充电，直到点「恢复充电」、重启或重新插拔电源。' +
      '若当前启用了充电阈值，会先恢复默认策略再暂停。确认？',
    hideCancel: false,
    okText: '暂停充电',
    cancelText: '取消',
    onOk: () => {
      void doPause()
    },
  })
}

async function doPause() {
  busy.value = true
  try {
    const res = await Battery.Pause()
    applyResult(res, '已暂停充电', '暂停充电失败')
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '暂停充电失败')
  } finally {
    busy.value = false
  }
}

async function doResume() {
  if (busy.value) return
  busy.value = true
  try {
    const res = await Battery.Resume()
    applyResult(res, '已恢复充电', '恢复充电失败')
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '恢复充电失败')
  } finally {
    busy.value = false
  }
}

function askFullOnce() {
  if (!configStore.config || busy.value) return
  if (!cfg.value?.AllowWrite) {
    Message.warning('请先打开「允许写入 EC」开关')
    return
  }
  Modal.warning({
    title: '充满一次（临时取消阈值）',
    content:
      '将临时取消当前充电阈值，让电池按原厂策略充到 100%。' +
      '充满后不会在高电量时自动写回阈值：拔电用到上限以下再插电会自动恢复，' +
      '或随时点「立即恢复阈值」（固件只停充、不主动放电）。确认？',
    hideCancel: false,
    okText: '开始充满',
    cancelText: '取消',
    onOk: () => {
      void doFullOnce()
    },
  })
}

async function doFullOnce() {
  busy.value = true
  try {
    const res = await Battery.ChargeToFullOnce()
    applyResult(res, '已开始充满一次', '充满一次启动失败')
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '充满一次启动失败')
  } finally {
    busy.value = false
  }
}

function askRestoreNow() {
  if (busy.value) return
  const s = status.value
  const range = s ? `${s.FullChargeOnceLow}% ~ ${s.FullChargeOnceHigh}%` : '原阈值'
  Modal.warning({
    title: '立即恢复充电阈值',
    content:
      `将结束「充满一次」并重新启用阈值 ${range}。` +
      '若当前电量仍高于上限，固件会停止充电但不会主动放电，电量需拔电使用才会下降。确认恢复？',
    hideCancel: false,
    okText: '恢复阈值',
    cancelText: '取消',
    onOk: () => {
      void doRestoreNow()
    },
  })
}

async function doRestoreNow() {
  busy.value = true
  try {
    const res = await Battery.CancelFullChargeOnce(true)
    applyResult(res, '已恢复阈值', '恢复阈值失败')
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '恢复阈值失败')
  } finally {
    busy.value = false
  }
}

async function loadPowerHistory() {
  try {
    const res = await Battery.GetPowerHistory()
    if (res.Success && res.Data) powerHist.value = res.Data
  } catch {
    /* 曲线采样失败不影响电池主功能 */
  }
}

async function setGuard(val: boolean) {  if (!configStore.config) return
  const c = configStore.config.Battery
  const prev = c.GuardEnabled
  busy.value = true
  try {
    c.GuardEnabled = val
    const res = await configStore.saveConfig()
    if (!res?.Success) {
      c.GuardEnabled = prev
      Message.error(res?.Message || '保存配置失败')
      return
    }
    if (val) Message.success('阈值守护已开启')
    else Message.info('阈值守护已关闭')
  } catch {
    c.GuardEnabled = prev
    Message.error('保存配置失败')
  } finally {
    busy.value = false
    await refresh()
  }
}

function onToggleGuard(next: string | number | boolean) {
  if (typeof next !== 'boolean') return
  if (!next) {
    void setGuard(false)
    return
  }
  Modal.warning({
    title: '开启阈值守护',
    content:
      '开启后每 20 秒回读一次 EC：若充电阈值被重启 / 睡眠 / 官方控制台重置为默认充电，' +
      '会按当前保存的上下限自动重新写入 EC（需保持「允许写入 EC」开启）。' +
      '电量 ≥ 上限时会等待电量下降后再恢复，不会自动触发高电量放电。确认开启？',
    hideCancel: false,
    okText: '开启守护',
    cancelText: '取消',
    onOk: () => {
      void setGuard(true)
    },
  })
}

async function loadHealth() {
  if (healthBusy.value) return
  healthBusy.value = true
  try {
    const res = await Battery.GetHealth()
    if (res.Success && res.Data) health.value = res.Data
  } catch {
    /* 健康度读取失败不影响主功能 */
  } finally {
    healthBusy.value = false
  }
}

async function loadDiag() {
  if (diagBusy.value) return
  diagBusy.value = true
  try {
    const res = await Battery.GetDiagnostics()
    if (res.Success && res.Data) diag.value = res.Data
    else Message.error(res.Message || '读取 EC 寄存器失败')
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '读取 EC 寄存器失败')
  } finally {
    diagBusy.value = false
  }
}

async function refreshAll() {
  await Promise.all([refresh(), loadHealth(), loadDiag()])
}

async function exportDiagCsv() {
  if (!diag.value) return
  const lines = ['名称,地址,十进制,十六进制,备注']
  for (const it of diag.value.Items) {
    const note = it.Note.replace(/"/g, '""')
    lines.push(`"${it.Name}",${it.Address},${it.Value < 0 ? '' : it.Value},${it.Hex},"${note}"`)
  }
  try {
    const res = await Maintenance.ExportCsv('battery-ec-registers', lines.join('\r\n'))
    if (res.Success) Message.success(`已导出：${res.Data}`)
    else Message.error(res.Message || '导出失败')
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '导出失败')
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
  void loadHealth()
  void loadDiag()
  void loadPowerHistory()
  timer = window.setInterval(() => {
    if (!document.hidden && !busy.value) void refresh()
  }, 15000)
  powerTimer = window.setInterval(() => {
    if (!document.hidden) void loadPowerHistory()
  }, 3000)
})

onUnmounted(() => {
  if (timer !== null) {
    clearInterval(timer)
    timer = null
  }
  if (powerTimer !== null) {
    clearInterval(powerTimer)
    powerTimer = null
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
            :disabled="busy || healthBusy || diagBusy"
            @click="refreshAll"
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
          <div
            class="mt-1 text-[11px]"
            :class="overHighCharging ? 'text-rose-400 font-medium' : 'text-gray-500'"
          >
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
          <div
            v-if="enabled && displaySoc > (status?.NativeHigh ?? 100)"
            class="mt-1 text-[10px] leading-snug"
            :class="overHighCharging ? 'text-rose-400' : 'text-amber-400/90'"
            :title="
              overHighCharging
                ? `固件处于阈值模式但未停充：电量 ${displaySoc}% 高于上限 ${status?.NativeHigh}% 仍在充电；守护开启时会自动暂停充电，可手动点「暂停充电」`
                : `当前电量 ${displaySoc}% 高于上限 ${status?.NativeHigh}%：固件已停止充电，但不会主动放电；需拔电使用或自然耗电到上限以下，才会恢复充电`
            "
          >
            {{ overHighCharging ? '阈值未停充：高于上限仍在充电' : '固件已停充，电量不会主动下降' }}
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

      <!-- 电池健康与适配器 -->
      <div class="panel-card !p-4">
        <div class="flex items-center justify-between gap-3 mb-3">
          <h3 class="text-[14px] font-semibold text-ink">电池健康与适配器</h3>
          <span class="text-[10px] text-gray-500">Windows WMI · 只读</span>
        </div>
        <div class="grid grid-cols-2 md:grid-cols-4 gap-3">
          <div>
            <div class="flex items-center gap-1.5">
              <span class="text-[11px] text-gray-500">电池健康度</span>
              <span
                class="px-1 rounded border border-ink/10 bg-ink/[0.04] text-[9px] leading-4 text-gray-500"
                :title="healthTitle"
              >估算</span>
            </div>
            <div
              class="mt-1 text-[18px] font-mono font-bold text-ink leading-none cursor-help"
              :title="healthTitle"
            >
              {{ health?.Supported ? `${health.HealthPercent}%` : '--' }}
            </div>
            <div class="mt-2 h-1.5 rounded-full bg-ink/10 overflow-hidden">
              <div
                class="h-full rounded-full transition-all duration-500"
                :class="healthBarClass"
                :style="{width: healthBarWidth}"
              ></div>
            </div>
          </div>
          <div>
            <div class="text-[11px] text-gray-500">满充 / 设计容量</div>
            <div
              class="mt-1 text-[13px] font-mono font-semibold text-ink cursor-help"
              :title="healthTitle"
            >
              {{ healthCapacityText }}
            </div>
            <div class="mt-1 text-[10px] text-gray-500">满充取本次运行最高读数 / 出厂设计</div>
          </div>
          <div>
            <div class="text-[11px] text-gray-500">循环次数</div>
            <div class="mt-1 text-[13px] font-mono font-semibold text-ink">
              {{ health && health.CycleCount >= 0 ? health.CycleCount : '--' }}
            </div>
            <div class="mt-1 text-[10px] text-gray-500">由固件/驱动上报</div>
          </div>
          <div>
            <div class="text-[11px] text-gray-500">适配器与功率</div>
            <div class="mt-1 text-[13px] font-mono font-semibold text-ink">{{ powerText }}</div>
            <div class="mt-1 text-[10px] text-gray-500">
              EC 适配器类型 <span class="font-mono">{{ acTypeText }}</span>
            </div>
          </div>
        </div>
        <div v-if="health && !health.Supported" class="mt-2 text-[10px] text-gray-600">
          {{ health.Error || '系统未提供电池健康数据' }}
        </div>
        <div v-else-if="health?.Supported" class="mt-2 text-[10px] text-gray-600">
          健康度为估算值（电量计动态学习），数值随充放电校准波动；充满 100% 并静置 1~2 小时后更准。
        </div>
      </div>

      <!-- 充电功率 / 电流曲线 -->
      <div class="panel-card !p-4 space-y-3">
        <div class="flex items-center justify-between gap-3 flex-wrap">
          <div>
            <h3 class="text-[14px] font-semibold text-ink">充电功率 / 电流</h3>
            <p class="text-[10px] text-gray-500 mt-0.5">
              Windows 电池计 · 3 秒采样 · 正值充电 / 负值放电（WMI 只读，不访问 EC）
            </p>
          </div>
          <div class="flex items-center gap-3 flex-wrap">
            <span
              v-if="powerNow"
              class="text-[12px] font-mono font-semibold"
              :class="powerNow.PowerW >= 0 ? 'text-emerald-400' : 'text-amber-400'"
            >
              {{ powerNowText }}
            </span>
            <div class="flex items-center gap-1">
              <button
                v-for="m in [5, 10]"
                :key="m"
                class="px-2 py-0.5 rounded-md text-[11px] font-mono border transition"
                :class="
                  powerWindow === m
                    ? 'text-ink border-ink/30 bg-ink/[0.08]'
                    : 'text-gray-500 border-ink/10 bg-ink/[0.02] hover:text-ink hover:border-ink/25'
                "
                @click="powerWindow = m"
              >
                {{ m }} 分钟
              </button>
            </div>
          </div>
        </div>
        <div class="relative h-[150px] rounded-lg border border-ink/[0.06] bg-ink/[0.02] overflow-hidden">
          <svg
            :viewBox="`0 0 ${CHART_W} ${CHART_H}`"
            preserveAspectRatio="none"
            class="w-full h-full block text-gray-500"
          >
            <defs>
              <linearGradient id="batteryPowerFill" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" :stop-color="powerColor" stop-opacity="0.28" />
                <stop offset="100%" :stop-color="powerColor" stop-opacity="0.02" />
              </linearGradient>
            </defs>
            <line
              :x1="0"
              :x2="CHART_W"
              :y1="powerZeroY"
              :y2="powerZeroY"
              stroke="currentColor"
              stroke-opacity="0.22"
              stroke-dasharray="4 4"
              vector-effect="non-scaling-stroke"
            />
            <path v-if="powerArea" :d="powerArea" fill="url(#batteryPowerFill)" />
            <polyline
              v-if="powerPoints.length > 1"
              :points="powerLine"
              fill="none"
              :stroke="powerColor"
              stroke-width="2"
              stroke-linejoin="round"
              stroke-linecap="round"
              vector-effect="non-scaling-stroke"
            />
          </svg>
          <span class="absolute left-1.5 top-1 text-[9px] font-mono text-gray-500">
            {{ powerRange.max }} W
          </span>
          <span
            class="absolute left-1.5 text-[9px] font-mono text-gray-500 -translate-y-full"
            :style="{top: `${(powerZeroY / CHART_H) * 100}%`}"
          >
            0
          </span>
          <span class="absolute left-1.5 bottom-1 text-[9px] font-mono text-gray-500">
            {{ powerRange.min }} W
          </span>
          <span
            v-if="!powerPoints.length"
            class="absolute inset-0 flex items-center justify-center text-[11px] text-gray-500"
          >
            正在采样…（约 3 秒后出现第一个点）
          </span>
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
              class="action-btn action-btn--emerald"
              :disabled="!canEnable || busy"
              @click="askEnable"
            >
              {{ busy ? '执行中…' : '启用充电阈值' }}
            </button>
            <button
              class="action-btn action-btn--amber"
              :disabled="busy || !canRestore"
              @click="askDisable"
            >
              恢复默认充电
            </button>
            <button
              v-if="!status?.Paused"
              class="action-btn action-btn--sky"
              :disabled="busy || !allowWrite || !status?.Available || status?.Poisoned"
              @click="askPause"
            >
              暂停充电
            </button>
            <button
              v-else
              class="action-btn action-btn--emerald"
              :disabled="busy || !status?.Available || status?.Poisoned"
              @click="doResume"
            >
              恢复充电
            </button>
            <button
              v-if="!status?.FullChargeOnceActive"
              class="action-btn action-btn--purple"
              :disabled="busy || !allowWrite || !enabled || status?.Poisoned"
              @click="askFullOnce"
            >
              充满一次
            </button>
            <button
              v-else
              class="action-btn action-btn--purple"
              :disabled="busy"
              @click="askRestoreNow"
            >
              立即恢复阈值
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
              允许高电量时写入阈值
              <span class="block text-[10px] text-gray-500">
                电量 ≥ 上限时默认拒绝；勾选后仅允许写入，固件只停充、不会主动放电
              </span>
            </span>
          </label>

          <label class="flex items-start gap-2.5" :class="allowWrite ? 'cursor-pointer' : 'opacity-60'">
            <a-switch
              size="small"
              :model-value="guardEnabled"
              :disabled="busy || !configStore.config"
              @change="onToggleGuard"
            />
            <span class="text-[12px] text-gray-400 leading-snug">
              阈值守护
              <span class="block text-[10px] text-gray-500">
                被重启 / 官方控制台重置时自动按当前阈值恢复写入（需「允许写入 EC」开启；高电量会等电量下降）
              </span>
              <span
                v-if="status?.GuardEnabled && status?.GuardLastMessage"
                class="block text-[10px] text-amber-400/90 mt-0.5"
                :title="status.GuardLastUtc"
              >
                {{ status.GuardLastMessage }}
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

      <!-- EC 只读诊断面板 -->
      <div class="panel-card space-y-3">
        <div class="flex items-center justify-between gap-3 flex-wrap">
          <div>
            <h3 class="text-[14px] font-semibold text-ink">EC 只读寄存器</h3>
            <p class="text-[10px] text-gray-500 mt-0.5">
              白名单地址只读快照，不写入、读取失败不锁通道；用于核对模式 / 阈值 / mailbox 原始状态
            </p>
          </div>
          <div class="flex items-center gap-2">
            <button
              class="px-3 py-1.5 rounded-lg text-[11px] font-medium text-gray-400 hover:text-ink border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.05] transition disabled:opacity-40"
              :disabled="diagBusy"
              @click="loadDiag"
            >
              {{ diagBusy ? '读取中…' : '刷新寄存器' }}
            </button>
            <button
              class="px-3 py-1.5 rounded-lg text-[11px] font-medium text-gray-400 hover:text-ink border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.05] transition disabled:opacity-40"
              :disabled="!diag || diagBusy"
              @click="exportDiagCsv"
            >
              导出 CSV
            </button>
          </div>
        </div>

        <div v-if="diag?.Poisoned" class="text-[11px] text-rose-400">
          通道已锁定：{{ diag.PoisonReason }}（寄存器将无法读取，请先重置通道）
        </div>
        <div v-else-if="diag && !diag.DriverReady" class="text-[11px] text-amber-400">
          EC 驱动未初始化：请以管理员身份运行。
        </div>
        <div v-else-if="diag?.Error" class="text-[11px] text-amber-400">{{ diag.Error }}</div>

        <div v-if="diag" class="overflow-x-auto">
          <table class="w-full text-[11px] font-mono">
            <thead>
              <tr class="text-gray-500 text-left">
                <th class="py-1.5 pr-3 font-medium">名称</th>
                <th class="py-1.5 pr-3 font-medium">地址</th>
                <th class="py-1.5 pr-3 font-medium">十进制</th>
                <th class="py-1.5 pr-3 font-medium">Hex</th>
                <th class="py-1.5 font-medium">备注</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="it in diag.Items"
                :key="it.Address"
                class="border-t border-ink/[0.05]"
              >
                <td class="py-1.5 pr-3 text-gray-300 font-sans">{{ it.Name }}</td>
                <td class="py-1.5 pr-3 text-gray-500">{{ it.Address }}</td>
                <td class="py-1.5 pr-3 text-ink">{{ it.Value < 0 ? '--' : it.Value }}</td>
                <td
                  class="py-1.5 pr-3"
                  :class="it.Value < 0 ? 'text-gray-600' : 'text-emerald-400'"
                >
                  {{ it.Hex }}
                </td>
                <td class="py-1.5 text-gray-500 font-sans">{{ it.Note }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <div v-else class="text-[11px] text-gray-500">尚未读取</div>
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
