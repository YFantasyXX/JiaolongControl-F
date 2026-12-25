import {computed, onMounted, onUnmounted, reactive, ref, watch} from 'vue'
import {Message} from '@arco-design/web-vue'
import {AutoFanControl, CPU, Fan, NvidiaGpu, ThrmLink} from '@/utils/bridge'
import {useConfigStore} from '@/stores/config'
import type {
  AdaptiveFanSectionType,
  AdaptiveFanStatusType,
  FanProfileType,
  ThrmLinkSectionType,
  ThrmLinkStateType,
} from '@/types/config'

export interface FanCurvePoint {
  temp: number
  speed: number
}

/**
 * 风扇曲线编辑器逻辑: 节点数据/坐标映射/拖拽与右键菜单/编辑弹窗/自动保存/服务开关.
 * 模板所需的全部状态与动作由此统一暴露, 组件只负责渲染.
 */
export function useFanCurveEditor() {
  const configStore = useConfigStore()

  const activeTab = ref<'CPU' | 'GPU'>('CPU')
  const cpuPoints = ref<FanCurvePoint[]>([
    { temp: 30, speed: 1500 }, { temp: 55, speed: 1500 }, { temp: 60, speed: 1500 },
    { temp: 65, speed: 2104 }, { temp: 70, speed: 2778 }, { temp: 75, speed: 3158 },
    { temp: 80, speed: 3365 }, { temp: 86, speed: 3607 }, { temp: 91, speed: 3849 },
    { temp: 94, speed: 4828 }, { temp: 97, speed: 5415 }, { temp: 100, speed: 5800 },
    { temp: 110, speed: 5800 },
  ])

  const gpuPoints = ref<FanCurvePoint[]>([
    { temp: 30, speed: 1500 }, { temp: 45, speed: 2500 }, { temp: 55, speed: 2800 },
    { temp: 60, speed: 3000 }, { temp: 65, speed: 4000 }, { temp: 70, speed: 4800 },
    { temp: 75, speed: 5000 }, { temp: 80, speed: 5400 }, { temp: 87, speed: 5800 },
    { temp: 110, speed: 5800 },
  ])
  const currentPoints = computed(() =>
    activeTab.value === 'CPU' ? cpuPoints.value : gpuPoints.value,
  )
  const currentTempRange = computed((): [number, number] => [30, 110])

  const speedRange: [number, number] = [0, 6800]
  const padding = { top: 40, right: 60, bottom: 40, left: 60 }

  const containerRef = ref<HTMLDivElement | null>(null)
  const width = ref(0)
  const height = ref(0)
  let resizeObserver: ResizeObserver | null = null

  const draggingIndex = ref<number | null>(null)
  const menuVisible = ref(false)
  const menuPos = reactive({ x: 0, y: 0 })
  const selectedIndex = ref<number | null>(null)
  const showEdit = ref(false)
  const editForm = reactive({ temp: 0, speed: 0 })
  const isServiceRunning = ref(false)
  const serviceLoading = ref(false)

  const canDelete = computed(() => selectedIndex.value !== null && currentPoints.value.length > 2)

  const isValidRender = computed(() => {
    return (
      width.value > 0 &&
      height.value > 0 &&
      currentPoints.value.every((p) => !isNaN(p.temp) && !isNaN(p.speed))
    )
  })

  function onTabChange() {
    closeMenu()
    draggingIndex.value = null
    selectedIndex.value = null
    void refreshCurrentTemp()
  }

  const checkServiceStatus = async () => {
    if (serviceLoading.value) return
    try {
      const res = await AutoFanControl.IsRunning()
      isServiceRunning.value = res.Success && !!res.Data
    } catch (e) {
      console.error('Failed to check fan control status:', e)
    }
  }

  const handleServiceToggle = async (
    newValue: string | number | boolean,
  ): Promise<boolean> => {
    serviceLoading.value = true
    try {
      const res = newValue ? await AutoFanControl.Start() : await AutoFanControl.Stop()
      if (!res.Success) {
        Message.error(res.Message || '操作失败')
        return false
      }
      Message.success(newValue ? '已接管风扇：按当前曲线实时调节' : '已交还原厂温控：曲线不再生效')
      isServiceRunning.value = !!newValue
      return true
    } catch {
      Message.error('操作失败，请检查日志')
      return false
    } finally {
      serviceLoading.value = false
      await checkServiceStatus()
    }
  }
  // ===== 预设方案管理 =====
  const profiles = computed<FanProfileType[]>(() => configStore.config?.Fan?.Profiles ?? [])
  const activeProfileName = computed(() => configStore.config?.Fan?.ActiveProfile ?? '默认')
  const activeProfile = computed(
    () =>
      profiles.value.find((p) => p.Name === activeProfileName.value) ?? profiles.value[0] ?? null,
  )
  const profileModalVisible = ref(false)
  const profileManageVisible = ref(false)
  const profileNameInput = ref('')
  // 方案改名 (管理方案弹窗中逐行编辑)
  const renamingProfile = ref<string | null>(null)
  const renameInput = ref('')

  function openRename(name: string) {
    renamingProfile.value = name
    renameInput.value = name
  }

  function cancelRename() {
    renamingProfile.value = null
    renameInput.value = ''
  }

  async function confirmRename() {
    const oldName = renamingProfile.value
    if (!oldName || !configStore.config) return
    const name = renameInput.value.trim()
    if (!name) {
      Message.warning('请输入方案名称')
      return
    }
    if (name === oldName) {
      cancelRename()
      return
    }
    if (configStore.config.Fan.Profiles.some((p) => p.Name === name)) {
      Message.warning('方案名称已存在')
      return
    }
    const p = configStore.config.Fan.Profiles.find((item) => item.Name === oldName)
    if (!p) {
      cancelRename()
      return
    }
    p.Name = name
    if (configStore.config.Fan.ActiveProfile === oldName)
      configStore.config.Fan.ActiveProfile = name
    cancelRename()
    await configStore.saveConfig()
    Message.success(`方案已改名为「${name}」`)
  }

  function applyProfileToEditor() {
    const p = activeProfile.value
    const cpu = parseConfigPoints(p?.CpuFanCurve)
    const gpu = parseConfigPoints(p?.GpuFanCurve)
    if (cpu) cpuPoints.value = cpu
    if (gpu) gpuPoints.value = gpu
  }

  async function switchProfile(name: string) {
    if (!configStore.config || name === activeProfileName.value) return
    configStore.config.Fan.ActiveProfile = name
    applyProfileToEditor()
    await configStore.saveConfig()
    Message.success(`已切换到方案「${name}」`)
  }

  function openNewProfile() {
    profileNameInput.value = ''
    profileModalVisible.value = true
  }

  async function createProfile() {
    const name = profileNameInput.value.trim()
    if (!name) {
      Message.warning('请输入方案名称')
      return
    }
    if (!configStore.config) return
    if (configStore.config.Fan.Profiles.some((p) => p.Name === name)) {
      Message.warning('方案名称已存在')
      return
    }
    configStore.config.Fan.Profiles.push({
      Name: name,
      CpuFanCurve: cpuPoints.value.map((p) => ({ ...p })),
      GpuFanCurve: gpuPoints.value.map((p) => ({ ...p })),
    })
    configStore.config.Fan.ActiveProfile = name
    profileModalVisible.value = false
    await configStore.saveConfig()
    Message.success(`已新建方案「${name}」，复制了当前曲线`)
  }

  async function removeProfile(name: string) {
    if (!configStore.config) return
    const list = configStore.config.Fan.Profiles
    if (list.length <= 1) {
      Message.warning('至少保留一个方案')
      return
    }
    const idx = list.findIndex((p) => p.Name === name)
    if (idx < 0) return
    list.splice(idx, 1)
    if (renamingProfile.value === name) cancelRename()
    if (configStore.config.Fan.ActiveProfile === name)
      configStore.config.Fan.ActiveProfile = list[0]!.Name
    applyProfileToEditor()
    await configStore.saveConfig()
    Message.success(`已删除方案「${name}」`)
  }

  async function handleSaveProfile() {
    if (!configStore.config || !activeProfile.value) return
    activeProfile.value.CpuFanCurve = cpuPoints.value.map((p) => ({ ...p }))
    activeProfile.value.GpuFanCurve = gpuPoints.value.map((p) => ({ ...p }))
    await configStore.saveConfig()
    Message.success('曲线已保存')
  }

  function resetProfileCurve() {
    cpuPoints.value = [
      { temp: 30, speed: 1500 }, { temp: 55, speed: 1500 }, { temp: 60, speed: 1500 },
      { temp: 65, speed: 2104 }, { temp: 70, speed: 2778 }, { temp: 75, speed: 3158 },
      { temp: 80, speed: 3365 }, { temp: 86, speed: 3607 }, { temp: 91, speed: 3849 },
      { temp: 94, speed: 4828 }, { temp: 97, speed: 5415 }, { temp: 100, speed: 5800 },
      { temp: 110, speed: 5800 },
    ]
    gpuPoints.value = [
      { temp: 30, speed: 1500 }, { temp: 45, speed: 2500 }, { temp: 55, speed: 2800 },
      { temp: 60, speed: 3000 }, { temp: 65, speed: 4000 }, { temp: 70, speed: 4800 },
      { temp: 75, speed: 5000 }, { temp: 80, speed: 5400 }, { temp: 87, speed: 5800 },
      { temp: 110, speed: 5800 },
    ]
    Message.success('已恢复默认曲线，点「保存」生效')
  }

  watch(
    [cpuPoints, gpuPoints],
    () => {
      if (!configStore.config) return
      const p = activeProfile.value
      if (p) {
        p.CpuFanCurve = cpuPoints.value
        p.GpuFanCurve = gpuPoints.value
      }
      configStore.config.Fan.CpuFanCurve = cpuPoints.value
      configStore.config.Fan.GpuFanCurve = gpuPoints.value
      configStore.debouncedSave()
    },
    { deep: true },
  )

  function safeMapX(val: number): number {
    if (isNaN(val) || width.value <= 0) return 0
    const result = mapX(val)
    return isNaN(result) ? 0 : result
  }

  function safeMapY(val: number): number {
    if (isNaN(val) || height.value <= 0) return 0
    const result = mapY(val)
    return isNaN(result) ? 0 : result
  }

  function mapX(temp: number) {
    const innerWidth = width.value - padding.left - padding.right
    const range = currentTempRange.value
    const ratio = (temp - range[0]!) / (range[1]! - range[0]!)
    return padding.left + ratio * innerWidth
  }

  function mapY(speed: number) {
    const innerHeight = height.value - padding.top - padding.bottom
    const ratio = (speed - speedRange[0]!) / (speedRange[1]! - speedRange[0]!)
    return padding.top + (1 - ratio) * innerHeight
  }

  function unmapX(x: number) {
    const innerWidth = width.value - padding.left - padding.right
    const range = currentTempRange.value
    const ratio = (x - padding.left) / innerWidth
    return range[0]! + ratio * (range[1]! - range[0]!)
  }

  function unmapY(y: number) {
    const innerHeight = height.value - padding.top - padding.bottom
    const ratio = (y - padding.top) / innerHeight
    return speedRange[0]! + (1 - ratio) * (speedRange[1]! - speedRange[0]!)
  }

  const polylinePoints = computed(() => {
    return currentPoints.value
      .map((p) => `${safeMapX(p.temp)},${safeMapY(p.speed)}`)
      .join(' ')
  })

  // 计算面积渐变闭合多边形的坐标点
  const polygonPoints = computed(() => {
    if (currentPoints.value.length === 0) return ''
    const pts = currentPoints.value.map((p) => `${safeMapX(p.temp)},${safeMapY(p.speed)}`)
    // 投影右下角点与左下角点以闭合底部
    const lastPt = currentPoints.value[currentPoints.value.length - 1]
    const firstPt = currentPoints.value[0]
    pts.push(`${safeMapX(lastPt!.temp)},${safeMapY(speedRange[0]!)}`)
    pts.push(`${safeMapX(firstPt!.temp)},${safeMapY(speedRange[0]!)}`)
    return pts.join(' ')
  })

  function parseConfigPoints(rawData: unknown): FanCurvePoint[] | null {
    if (!rawData || !Array.isArray(rawData)) return null
    const cleanData = rawData.map((item) => {
      const rec = (item ?? {}) as Record<string, unknown>
      const t = Number(rec.temp ?? rec.Temp ?? rec.Temperature ?? rec.temperature ?? 0)
      const s = Number(rec.speed ?? rec.Speed ?? rec.FanSpeed ?? rec.rpm ?? 0)
      return { temp: t, speed: s }
    })
    const validData = cleanData.filter(
      (p: FanCurvePoint) => !isNaN(p.temp) && !isNaN(p.speed) && p.temp > 0,
    )
    if (validData.length === 0) return null

    // 旧配置曲线只到 60~100℃, 坐标轴是 30~110℃ 时两端会留白。
    // 用首尾转速水平延伸到全轴, 保持原有控制逻辑不变。
    const sorted = [...validData].sort((a, b) => a.temp - b.temp)
    if (sorted[0]!.temp > 30) sorted.unshift({ temp: 30, speed: sorted[0]!.speed })
    if (sorted[sorted.length - 1]!.temp < 110)
      sorted.push({ temp: 110, speed: sorted[sorted.length - 1]!.speed })
    return sorted
  }

  // ===== 风扇曲线合并 (通用设置页的 Fan.FanCurveMerge) =====
  // 开启后后端取 CPU/GPU 两条曲线中较高的转速, 同时驱动两个风扇; 单独调低一条不会降噪
  const fanCurveMerge = computed({
    get: () => !!configStore.config?.Fan?.FanCurveMerge,
    set: (val: boolean) => {
      const fan = configStore.config?.Fan
      if (!fan) return
      fan.FanCurveMerge = val
      configStore.debouncedSave()
    },
  })

  // ===== 自适应学习优化 =====
  const adaptiveState = ref<AdaptiveFanStatusType | null>(null)
  const adaptiveLoading = ref(false)
  let adaptiveTimer: ReturnType<typeof setInterval> | null = null

  const adaptiveConfig = computed(() => configStore.config?.Fan?.Adaptive)

  /** 面板展示用: 补齐默认值, 避免旧后端缺字段时模板崩 */
  const ADAPTIVE_DEFAULTS: AdaptiveFanSectionType = {
    Enabled: false,
    CpuTargetLow: 72,
    CpuTargetHigh: 82,
    GpuTargetLow: 68,
    GpuTargetHigh: 78,
    MaxOffsetRpm: 1200,
    HardLimitTemp: 93,
    PersistLearning: true,
    LearnMode: 'balanced',
    TargetTemp: 80,
    SpikeFilter: true,
    SmoothLevel: 'medium',
  }

  const adaptiveForm = computed<AdaptiveFanSectionType>(() => ({
    ...ADAPTIVE_DEFAULTS,
    ...(adaptiveConfig.value ?? {}),
  }))

  type AdaptiveNumericKey =
    | 'CpuTargetLow'
    | 'CpuTargetHigh'
    | 'GpuTargetLow'
    | 'GpuTargetHigh'
    | 'MaxOffsetRpm'
    | 'HardLimitTemp'

  function onAdaptiveFieldChange(key: AdaptiveNumericKey, value: number | undefined) {
    if (value === undefined || value === null || Number.isNaN(value)) return
    updateAdaptiveConfig({ [key]: Math.round(value) } as Partial<AdaptiveFanSectionType>)
  }

  const adaptiveEnabled = computed({
    get: () => !!adaptiveConfig.value?.Enabled,
    set: (val: boolean) => {
      const cfg = adaptiveConfig.value
      if (!cfg) return
      cfg.Enabled = val
      configStore.debouncedSave()
      void refreshAdaptive()
    },
  })

  const learnMode = computed({
    get: () => adaptiveForm.value.LearnMode,
    set: (v: string) => updateAdaptiveConfig({ LearnMode: v }),
  })

  const targetTemp = computed({
    get: () => adaptiveForm.value.TargetTemp,
    set: (v: number) => updateAdaptiveConfig({ TargetTemp: Math.round(v) }),
  })

  // 温度尖峰过滤: 默认开。关掉后传感器抖动能直接把转速带跳。
  const spikeFilter = computed({
    get: () => adaptiveForm.value.SpikeFilter !== false,
    set: (v: boolean) => updateAdaptiveConfig({ SpikeFilter: v }),
  })

  // 曲线过渡平滑等级: low=灵敏 / medium=均衡 / high=平滑
  const smoothLevel = computed({
    get: () => adaptiveForm.value.SmoothLevel || 'medium',
    set: (v: string) => updateAdaptiveConfig({ SmoothLevel: v }),
  })

  function onTargetTempChange(v: unknown) {
    if (typeof v !== 'number' || Number.isNaN(v)) return
    targetTemp.value = Math.round(v)
  }

  const activeAdaptive = computed(() =>
    activeTab.value === 'CPU' ? adaptiveState.value?.Cpu : adaptiveState.value?.Gpu,
  )

  // 当前温度指针
  const currentTemp = ref<number | null>(null)
  let tempTimer: ReturnType<typeof setInterval> | null = null

  async function refreshCurrentTemp() {
    try {
      const res =
        activeTab.value === 'CPU'
          ? await CPU.GetCPUThermometer()
          : await NvidiaGpu.GetGpuTemperature()
      currentTemp.value =
        res.Success && typeof res.Data === 'number' && res.Data > 0
          ? Math.round(res.Data)
          : null
    } catch {
      currentTemp.value = null
    }
  }

  const currentTempX = computed(() =>
    currentTemp.value === null ? null : safeMapX(currentTemp.value),
  )

  /** 目标温度带在坐标系中的矩形 (仅学习开启时绘制) */
  const adaptiveBand = computed(() => {
    if (!adaptiveEnabled.value) return null
    const range = currentTempRange.value
    const t = targetTemp.value
    const low = Math.max(range[0]!, Math.min(t - 10, range[1]!))
    const high = Math.max(range[0]!, Math.min(t, range[1]!))
    if (high - low < 1) return null
    const x1 = safeMapX(low)
    const x2 = safeMapX(high)
    return {
      x: Math.min(x1, x2),
      y: padding.top,
      width: Math.abs(x2 - x1),
      height: Math.max(0, height.value - padding.top - padding.bottom),
    }
  })

  /** 原曲线在某温度下的插值转速 (与 C# CalculateFanSpeed 保持一致) */
  function curveRpmAt(points: FanCurvePoint[], temp: number): number {
    if (points.length === 0) return 0
    const sorted = [...points].sort((a, b) => a.temp - b.temp)
    const first = sorted[0]!
    const last = sorted[sorted.length - 1]!
    if (temp <= first.temp) return first.speed
    if (temp >= last.temp) return last.speed
    for (let i = 0; i < sorted.length - 1; i++) {
      const p1 = sorted[i]!
      const p2 = sorted[i + 1]!
      if (temp >= p1.temp && temp <= p2.temp) {
        const ratio = (temp - p1.temp) / (p2.temp - p1.temp)
        return p1.speed + (p2.speed - p1.speed) * ratio
      }
    }
    return last.speed
  }

  const LEARN_EDGE_C = 6 // 学习数据向两侧最多外推的温度

  /** 已学到的分箱 (按温度升序; 含后端派生的过渡箱) */
  const learnedBins = computed(() =>
    (activeAdaptive.value?.Bins ?? [])
      .filter((b) => Number.isFinite(b.Temp) && Number.isFinite(b.Rpm) && b.Rpm > 0)
      .slice()
      .sort((a, b) => a.Temp - b.Temp),
  )

  /** 学习曲线在指定温度要求的转速; 远离学习区时返回 null (代表沿用基础曲线) */
  function learnedRequiredRpmAt(temp: number): number | null {
    const bins = learnedBins.value
    if (bins.length === 0) return null
    const first = bins[0]!
    const last = bins[bins.length - 1]!
    if (temp < first.Temp - LEARN_EDGE_C || temp > last.Temp + LEARN_EDGE_C) return null
    if (bins.length === 1 || temp <= first.Temp) return first.Rpm
    if (temp >= last.Temp) return last.Rpm
    for (let i = 0; i < bins.length - 1; i++) {
      const a = bins[i]!
      const b = bins[i + 1]!
      if (temp >= a.Temp && temp <= b.Temp) {
        const ratio = (temp - a.Temp) / (b.Temp - a.Temp || 1)
        return a.Rpm + (b.Rpm - a.Rpm) * ratio
      }
    }
    return last.Rpm
  }

  /**
   * 学习后的等效曲线: 沿整个温度轴逐度采样。
   * 未学区间沿用基础曲线 (delta=0), 因此只要开关打开, 这条线始终可见;
   * 与基础曲线完全重合即表示"尚未学到有效修正"。
   */
  const adaptiveLearnedCurve = computed(() => {
    const state = activeAdaptive.value
    const pts: { temp: number; speed: number; delta: number }[] = []
    if (!state?.Enabled) return pts

    const maxOffset = state.MaxOffsetRpm || 0
    const range = currentTempRange.value
    const lo = Math.ceil(range[0]!)
    const hi = Math.floor(range[1]!)
    for (let t = lo; t <= hi; t += 1) {
      const base = curveRpmAt(currentPoints.value, t)
      const required = learnedRequiredRpmAt(t)
      const delta =
        required === null ? 0 : Math.max(-maxOffset, Math.min(required - base, maxOffset))
      pts.push({
        temp: t,
        speed: Math.max(speedRange[0]!, Math.min(base + delta, speedRange[1]!)),
        delta: Math.round(delta),
      })
    }
    return pts
  })

  const adaptiveLearnedPoints = computed(() =>
    adaptiveLearnedCurve.value.map((p) => `${safeMapX(p.temp)},${safeMapY(p.speed)}`).join(' '),
  )

  /** 学习曲线是否已经明显偏离基础曲线 (>=40 RPM 视为肉眼可见) */
  const learnedHasDeviation = computed(() =>
    adaptiveLearnedCurve.value.some((p) => Math.abs(p.delta) >= 40),
  )

  // ==================== 曲线悬停读数 ====================
  const hoverTemp = ref<number | null>(null)

  const hoverInfo = computed(() => {
    const t = hoverTemp.value
    if (t === null) return null
    const base = Math.round(curveRpmAt(currentPoints.value, t))
    const point = adaptiveLearnedCurve.value.find((p) => p.temp === t)
    const learned = point ? Math.round(point.speed) : null
    const delta = point ? point.delta : 0
    return {
      temp: t,
      base,
      learned,
      delta,
      x: safeMapX(t),
      baseY: safeMapY(base),
      learnedY: learned === null ? null : safeMapY(learned),
    }
  })

  const hoverTooltipStyle = computed(() => {
    const info = hoverInfo.value
    if (!info) return {}
    const flip = info.x > width.value - 230
    return {
      left: `${flip ? info.x - 186 : info.x + 16}px`,
      top: `${padding.top - 8}px`,
    }
  })

  function updateHover(e: MouseEvent) {
    if (!containerRef.value) return
    const rect = containerRef.value.getBoundingClientRect()
    const x = e.clientX - rect.left
    const y = e.clientY - rect.top
    const range = currentTempRange.value
    if (
      x < padding.left - 6 ||
      x > width.value - padding.right + 6 ||
      y < padding.top - 20 ||
      y > height.value - padding.bottom + 6
    ) {
      hoverTemp.value = null
      return
    }
    const t = Math.max(range[0]!, Math.min(unmapX(x), range[1]!))
    hoverTemp.value = Math.round(t)
  }

  /** 学习偏移摘要: 取偏差最大的 4 个分箱显示 */
  const learnedOffsets = computed(() =>
    adaptiveLearnedCurve.value
      .filter((p) => Math.abs(p.delta) >= 10)
      .map((p) => ({ temp: p.temp, delta: p.delta }))
      .sort((a, b) => Math.abs(b.delta) - Math.abs(a.delta))
      .slice(0, 4),
  )

  const adaptiveSummary = computed(() => {
    const state = activeAdaptive.value
    return {
      bins: state?.LearnedBinCount ?? 0,
      maturity: state?.Maturity ?? 0,
      samples: state?.TotalSamples ?? 0,
      offset: state?.CurrentOffsetRpm ?? 0,
      updated: state?.LastUpdateUtc ?? '',
    }
  })

  async function refreshAdaptive() {
    try {
      const res = await AutoFanControl.GetAdaptiveState()
      if (res.Success && res.Data) adaptiveState.value = res.Data
    } catch (e) {
      console.error('Failed to read adaptive fan state:', e)
    }
  }

  function updateAdaptiveConfig(patch: Partial<AdaptiveFanSectionType>) {
    const cfg = adaptiveConfig.value
    if (!cfg) return
    Object.assign(cfg, patch)
    configStore.debouncedSave()
    void refreshAdaptive()
  }

  // ===== THRM 双向联动 =====
  const thrmState = ref<ThrmLinkStateType | null>(null)
  const thrmBusy = ref(false)
  /** 本机是否检测到 THRM Core (BS2PRO / THRM Core 在跑) */
  const thrmDevicePresent = ref(false)
  /** 设备探测中 (避免重复探测) */
  const thrmDetecting = ref(false)
  let thrmTimer: ReturnType<typeof setInterval> | null = null
  let serviceTimer: ReturnType<typeof setInterval> | null = null

  const thrmConfig = computed(() => configStore.config?.Fan?.ThrmLink)
  const THRM_DEFAULTS: ThrmLinkSectionType = {
    Enabled: false,
    AutoEnable: true,
    SyncTargetTemp: true,
    SyncLearnMode: true,
    SyncCurve: true,
    SyncAutoControl: false,
    PollIntervalMs: 2000,
    PreferredSource: 'jiaolong',
  }
  const thrmForm = computed<ThrmLinkSectionType>(() => ({
    ...THRM_DEFAULTS,
    ...(thrmConfig.value ?? {}),
  }))

  /** 真正执行开关动作: 改配置 + 启停后端联动循环 */
  async function applyThrmEnabled(val: boolean) {
    const cfg = thrmConfig.value
    if (!cfg) return
    cfg.Enabled = val
    // 手动开关后即视为用户已接管: 关掉就不再自动开启
    if (!val) cfg.AutoEnable = false
    // 先让后端切运行态 (后端是权威), 再落盘配置。
    // 顺序反了会被后端的 OnConfigApplied 用旧快照覆盖回来。
    try {
      const res = await ThrmLink.SetEnabled(val)
      if (!res.Success) Message.error(res.Message || '联动服务切换失败')
    } catch {
      Message.error('联动服务切换失败，请检查日志')
    }
    await configStore.saveConfig()
    await refreshThrmState()
  }

  const thrmEnabled = computed({
    get: () => !!thrmConfig.value?.Enabled,
    set: async (val: boolean) => {
      await applyThrmEnabled(val)
    },
  })

  /** 配置里 Enabled=true 但进程刚启动时, 补启动联动循环 */
  async function ensureThrmLoopRunning() {
    if (!thrmConfig.value?.Enabled) return
    try {
      const res = await ThrmLink.IsRunning()
      if (res.Success && !res.Data) await ThrmLink.Start()
    } catch {
      // 后端未就绪时忽略, 下次轮询再试
    }
  }

  /**
   * 探测本机是否存在 THRM Core。
   * 逻辑一: 检测到 -> 自动打开联动 (AutoEnable 允许时)
   * 逻辑二: 没检测到 -> 提示用户去【系统设置】页自行开启
   */
  async function detectThrmDevice(autoEnable = true) {
    if (thrmDetecting.value) return
    thrmDetecting.value = true
    try {
      const res = await ThrmLink.DetectDevice()
      const present = !!(res.Success && res.Data?.Present)
      thrmDevicePresent.value = present

      if (present && autoEnable && thrmForm.value.AutoEnable && !thrmConfig.value?.Enabled) {
        await applyThrmEnabled(true)
        Message.success('已检测到 THRM 设备，联动已自动开启')
      }
    } catch (e) {
      console.error('Failed to detect THRM device:', e)
    } finally {
      thrmDetecting.value = false
    }
  }

  async function refreshThrmState() {
    try {
      const res = await ThrmLink.GetState()
      if (res.Success && res.Data) {
        thrmState.value = res.Data
        if (res.Data.DevicePresent) thrmDevicePresent.value = true
        // 后端是运行态的权威: 程序启动时若自动开启了联动, 前端配置快照还是旧的,
        // 这里以后端状态回填, 否则开关显示「关」但其实在跑
        const cfg = thrmConfig.value
        if (cfg && cfg.Enabled !== res.Data.Enabled) {
          cfg.Enabled = res.Data.Enabled
        }
      }
    } catch (e) {
      console.error('Failed to read THRM state:', e)
    }
  }

  function updateThrmConfig(patch: Partial<ThrmLinkSectionType>) {
    const cfg = thrmConfig.value
    if (!cfg) return
    Object.assign(cfg, patch)
    configStore.debouncedSave()
  }

  async function handleThrmAction(action: 'test' | 'push' | 'pull') {
    thrmBusy.value = true
    try {
      const res =
        action === 'test'
          ? await ThrmLink.TestConnection()
          : action === 'push'
            ? await ThrmLink.PushToThrm()
            : await ThrmLink.PullFromThrm()

      if (res.Success) {
        Message.success(res.Message || (action === 'test' ? '连接正常' : '同步完成'))
        if (action !== 'test') {
          await configStore.fetchConfig(true)
          cpuPoints.value = []
          applyProfileToEditor()
        }
      } else {
        Message.error(res.Message || '操作失败')
      }
    } catch {
      Message.error('操作失败，请检查 THRM 是否运行')
    } finally {
      thrmBusy.value = false
      await refreshThrmState()
    }
  }

  async function handleResetAdaptive() {
    adaptiveLoading.value = true
    try {
      const res = await AutoFanControl.ResetAdaptive()
      if (res.Success) {
        Message.success(res.Message || '学习数据已重置')
        await refreshAdaptive()
      } else {
        Message.error(res.Message || '重置失败')
      }
    } catch {
      Message.error('重置失败，请检查日志')
    } finally {
      adaptiveLoading.value = false
    }
  }

  onMounted(async () => {
    if (containerRef.value) {
      resizeObserver = new ResizeObserver((entries) => {
        const entry = entries[0]
        if (entry!.contentRect.width > 0 && entry!.contentRect.height > 0) {
          width.value = entry!.contentRect.width
          height.value = entry!.contentRect.height
        }
      })
      resizeObserver.observe(containerRef.value)
    }

    await checkServiceStatus()
    try {
      if (!configStore.config) {
        await configStore.fetchConfig()
      }
      applyProfileToEditor()
    } catch (e) {
      console.error(e)
    }

    await refreshAdaptive()
    await refreshCurrentTemp()
    await ensureThrmLoopRunning()
    await refreshThrmState()
    // 探测本机是否有 THRM: 有则自动开联动, 没有则提示去系统设置页自行开启
    await detectThrmDevice()
    if (adaptiveTimer) clearInterval(adaptiveTimer)
    adaptiveTimer = setInterval(() => void refreshAdaptive(), 3000)
    if (tempTimer) clearInterval(tempTimer)
    tempTimer = setInterval(() => void refreshCurrentTemp(), 2000)
    if (thrmTimer) clearInterval(thrmTimer)
    thrmTimer = setInterval(() => void refreshThrmState(), 2000)
    // 曲线接管开关以后台真实运行状态为准: 定时同步, 避免启动时序/其它页面操作后显示过期的开关状态
    if (serviceTimer) clearInterval(serviceTimer)
    serviceTimer = setInterval(() => void checkServiceStatus(), 3000)
  })

  onUnmounted(() => {
    resizeObserver?.disconnect()
    if (adaptiveTimer) clearInterval(adaptiveTimer)
    adaptiveTimer = null
    if (tempTimer) clearInterval(tempTimer)
    tempTimer = null
    if (thrmTimer) clearInterval(thrmTimer)
    thrmTimer = null
    if (serviceTimer) clearInterval(serviceTimer)
    serviceTimer = null
  })

  function onDragStart(index: number, e: MouseEvent) {
    if (e.button !== 0) return
    draggingIndex.value = index
    menuVisible.value = false
  }

  function onSvgMouseMove(e: MouseEvent) {
    updateHover(e)
    if (draggingIndex.value === null) return

    const rect = containerRef.value!.getBoundingClientRect()
    const mouseX = e.clientX - rect.left
    const mouseY = e.clientY - rect.top

    let newTemp = Math.round(unmapX(mouseX))
    let newSpeed = Math.round(unmapY(mouseY))

    newSpeed = Math.max(speedRange[0]!, Math.min(newSpeed, speedRange[1]!))

    const idx = draggingIndex.value
    const pointsRef = currentPoints.value
    const range = currentTempRange.value

    const minT = idx === 0 ? range[0] : pointsRef[idx - 1]!.temp + 1
    const maxT = idx === pointsRef.length - 1 ? range[1] : pointsRef[idx + 1]!.temp - 1
    newTemp = Math.max(minT!, Math.min(newTemp, maxT!))

    pointsRef[idx]!.temp = newTemp
    pointsRef[idx]!.speed = newSpeed
  }

  function onDragEnd() {
    draggingIndex.value = null
  }

  function onSvgMouseLeave() {
    draggingIndex.value = null
    hoverTemp.value = null
  }

  const menuStyle = computed(() => ({
    left: `${menuPos.x}px`,
    top: `${menuPos.y}px`,
  }))

  const MENU_WIDTH = 150
  const MENU_HEIGHT = 112

  function openContextMenu(index: number, e: MouseEvent) {
    selectedIndex.value = index
    menuVisible.value = true

    const host = (containerRef.value!.offsetParent as HTMLElement | null) ?? containerRef.value!
    const rect = host.getBoundingClientRect()
    menuPos.x = e.clientX - rect.left + 10
    menuPos.y = e.clientY - rect.top
    if (menuPos.x + MENU_WIDTH > rect.width) {
      menuPos.x = Math.max(0, rect.width - MENU_WIDTH)
    }
    if (menuPos.y + MENU_HEIGHT > rect.height) {
      menuPos.y = Math.max(0, rect.height - MENU_HEIGHT)
    }
  }

  function closeMenu() {
    menuVisible.value = false
  }

  function getMinTemp(index: number) {
    if (index === 0) return currentTempRange.value[0]
    return currentPoints.value[index - 1]!.temp + 1
  }

  function getMaxTemp(index: number) {
    if (index === currentPoints.value.length - 1) return currentTempRange.value[1]
    return currentPoints.value[index + 1]!.temp - 1
  }

  function onAddNode() {
    if (selectedIndex.value === null) return
    const pointsRef = currentPoints.value
    const curr = pointsRef[selectedIndex.value]
    const next = pointsRef[selectedIndex.value + 1]

    if (curr == undefined) return
    if (!next || next.temp <= curr.temp + 1) return

    pointsRef.splice(selectedIndex.value + 1, 0, {
      temp: Math.floor((curr.temp + next.temp) / 2),
      speed: Math.floor((curr.speed + next.speed) / 2),
    })
    closeMenu()
  }

  function onRemoveNode() {
    if (!canDelete.value || selectedIndex.value === null) return
    currentPoints.value.splice(selectedIndex.value, 1)
    closeMenu()
    selectedIndex.value = null
  }

  function openEditModal() {
    if (selectedIndex.value === null) return
    const p = currentPoints.value[selectedIndex.value]
    editForm.temp = p!.temp
    editForm.speed = p!.speed
    showEdit.value = true
    closeMenu()
  }

  function onEditConfirm() {
    if (selectedIndex.value === null) return
    currentPoints.value[selectedIndex.value]!.temp = editForm.temp
    currentPoints.value[selectedIndex.value]!.speed = editForm.speed
    showEdit.value = false
  }

  async function handleRemoveFanClick() {
    // 「移除转速设置」只清手动固定转速(交还 EC), 不影响曲线接管开关本身;
    // 曲线接管是否运行由 isServiceRunning 单独表示, 这里不能顺带把它停掉
    const res = await Fan.RemoveFanSpeed()
    if (res.Success) {
      Message.success(res.Message)
    } else {
      Message.error(res.Message || '取消失败')
    }
  }

  return {
    activeTab,
    currentPoints,
    currentTempRange,
    speedRange,
    padding,
    containerRef,
    width,
    height,
    draggingIndex,
    menuVisible,
    selectedIndex,
    showEdit,
    editForm,
    isServiceRunning,
    serviceLoading,
    canDelete,
    isValidRender,
    onTabChange,
    handleServiceToggle,
    handleRemoveFanClick,
    safeMapX,
    safeMapY,
    polylinePoints,
    polygonPoints,
    onDragStart,
    onSvgMouseMove,
    onDragEnd,
    onSvgMouseLeave,
    hoverInfo,
    hoverTooltipStyle,
    menuStyle,
    openContextMenu,
    closeMenu,
    getMinTemp,
    getMaxTemp,
    onAddNode,
    onRemoveNode,
    openEditModal,
    onEditConfirm,
    adaptiveConfig,
    adaptiveForm,
    fanCurveMerge,
    adaptiveEnabled,
    onAdaptiveFieldChange,
    adaptiveBand,
    adaptiveLearnedCurve,
    learnedHasDeviation,
    learnedBins,
    adaptiveLearnedPoints,
    adaptiveSummary,
    adaptiveLoading,
    updateAdaptiveConfig,
    handleResetAdaptive,
    refreshAdaptive,
    profiles,
    activeProfileName,
    activeProfile,
    profileModalVisible,
    profileManageVisible,
    profileNameInput,
    renamingProfile,
    renameInput,
    openRename,
    cancelRename,
    confirmRename,
    switchProfile,
    openNewProfile,
    createProfile,
    removeProfile,
    handleSaveProfile,
    resetProfileCurve,
    learnMode,
    targetTemp,
    onTargetTempChange,
    spikeFilter,
    smoothLevel,
    learnedOffsets,
    currentTemp,
    currentTempX,
    refreshCurrentTemp,
    thrmState,
    thrmBusy,
    thrmForm,
    thrmEnabled,
    thrmDevicePresent,
    thrmDetecting,
    detectThrmDevice,
    updateThrmConfig,
    handleThrmAction,
    refreshThrmState,
    ensureThrmLoopRunning,
  }
}
