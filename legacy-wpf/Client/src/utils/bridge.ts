import {timing} from '@/utils/timing'

export enum GPUMode {
  HybridMode = 0,
  DiscreteMode = 1,
}

export enum ResultState {
  OFF = 0,
  ON = 1,
}

export type CommandResult<T = void> = {
  Success: boolean
  Message: string
} & (T extends void ? Record<never, never> : { Data: T })

export enum SystemPerMode {
  BalanceMode = 0,
  PerformanceMode = 1,
  QuietMode = 2,
}

export enum RGBKeyboardBrightnessLevel {
  Level_0 = 0,
  Level_1 = 1,
  Level_2 = 2,
  Level_3 = 3,
}

export interface FanSpeedInfo {
  CPUFanSpeed: number
  GPUFanSpeed: number
}

export interface ColorInfo {
  red: number
  green: number
  blue: number
}

export interface SystemOverview {
  CpuName: string
  GpuName: string
  OsVersion: string
  MemoryInfo: string
}

export interface CpuInfo {
  Name: string
  Cores: number
  Threads: number
  BaseFreqMhz: number
}

export interface RangeInfo {
  Min: number
  Max: number
}

/** 检查更新返回: 与后端 UpdateController.Check 的 Data 对应 */
export interface UpdateCheckInfo {
  HasUpdate: boolean
  Current: string
  Latest: string
  Notes: string
  SizeMb: number
  PublishedAt: string
  Reachable: boolean
}

/** 内存 + 固定磁盘使用情况 (主页存储监控) */
export interface StorageDiskInfo {
  Name: string
  Label: string
  TotalBytes: number
  UsedBytes: number
  Percent: number
}

export interface StorageInfo {
  Memory: {
    TotalBytes: number
    UsedBytes: number
    Percent: number
    AvailableBytes?: number
    PageFileTotalBytes?: number
    PageFileUsedBytes?: number
    PageFilePercent?: number
  }
  Disks: StorageDiskInfo[]
}

/** Update.GetInstallProgress().Data — 下载/安装进度快照 */
export interface InstallProgressType {
  /** idle / downloading / launching / error */
  State: string
  Downloaded: number
  Total: number
  /** 0~100 */
  Percent: number
  Message: string
}

export interface VfPoint {
  Mv: number
  Mhz: number
}

export interface GpuCurveCapabilitiesInfo {
  Supported: boolean
  Reason: string
  GpuName: string
  CoreOffsetMinMhz: number
  CoreOffsetMaxMhz: number
}

export interface GpuCurveStatusInfo {
  CoreOffsetMhz: number
  CoreOffsetMinMhz: number
  CoreOffsetMaxMhz: number
  MemoryOffsetMhz: number
  MemoryOffsetMinMhz: number
  MemoryOffsetMaxMhz: number
  BaseMemoryClockMhz: number
  OperatingPoint: VfPoint | null
  /** NVML 驱动最大 SM 频率读数 (MHz): 应用核心偏移后观察其是否随偏移上移,
   * 判定锁频上限动态含偏移 (锁最低频率与超频可共存) 或静态出厂值 (互斥) */
  NvmlMaxSmClockMhz: number | null
}

export interface SmuTelemetry {
  Ppt: number
  Temp: number
  FreqMhz: number
  Usage: number
}

/**
 * WebView2 hostObjects 返回的 Promise 扩展了 toJson(),
 * 实际数据需经 JSON 反序列化 (见 call()).
 */
type HostBridgePromise<T> = Promise<CommandResult<T>> & { toJson(): string }

export interface OsdVolumeState {
  Volume: number
  Muted: boolean
}

export interface OsdLockStates {
  CapsLock: boolean
  NumLock: boolean
  /** EC 读取失败时为 null (未知) */
  FnLock: boolean | null
  /** EC 读取失败时为 null (未知) */
  TouchpadLock: boolean | null
}

/** CPU 物理核心按 CCD 分组的拓扑 */
export interface CpuCoreGroupInfo {
  Index: number
  Name: string
  /** 该分组包含的物理核心序号 (全局编号) */
  Cores: number[]
}

export interface CpuTopologyInfo {
  Cores: number
  Threads: number
  /** 分组来源: die / l3 / single */
  Source: string
  Groups: CpuCoreGroupInfo[]
}

/** THRM 设备探测结果 */
export interface ThrmDeviceInfo {
  /** 本机是否存在 THRM Core (管道可用) */
  Present: boolean
  DeviceName: string
}

/** THRM 散热器遥测 (趋势图用) */
export interface ThrmFanInfo {
  /** 散热器当前风扇转速 (RPM) */
  Rpm: number
  /** 设备名 (如 BS3PRO) */
  DeviceName: string
}

/** 运行记录导出 / 配置备份恢复 / 诊断 */
export interface BackupInfo {
  Path: string
  Name: string
}

export interface BackupListItem {
  Name: string
  SizeBytes: number
  Time: string
}

export interface DiagnosticsResult {
  ReportPath: string
  Checks: { Name: string; Ok: boolean; Detail: string }[]
  Summary: string
}

/** 常用 Bridge 端点类型映射: 与 C# Server 的控制器方法保持一致 */
export interface BridgeApi {
  CPU: {
    SetCpuShortPower(sp: number): HostBridgePromise<void>
    SetCpuLongPower(lp: number): HostBridgePromise<void>
    GetCPUThermometer(): HostBridgePromise<number>
    GetCpuUsage(): HostBridgePromise<number>
    GetCpuInfo(): HostBridgePromise<CpuInfo>
    GetCpuFrequency(): HostBridgePromise<number>
    GetCpuVoltage(): HostBridgePromise<number>
    GetPhysicalCoreCount(): HostBridgePromise<number>
    GetCpuPower(): HostBridgePromise<number>
    SetCPUTempWall(tw: number): HostBridgePromise<void>
    GetCoreTopology(): HostBridgePromise<CpuTopologyInfo>
  }
  Fan: {
    GetFanSpeed(): HostBridgePromise<FanSpeedInfo>
    SetFanSpeed(fanSpeed: number): HostBridgePromise<void>
    RemoveFanSpeed(): HostBridgePromise<void>
    GetLockState(): HostBridgePromise<{Locked: boolean}>
  }
  GPU: {
    Get(): HostBridgePromise<GPUMode>
    Set(mode: GPUMode): HostBridgePromise<void>
  }
  LogoLight: {
    Get(): HostBridgePromise<ResultState>
    Set(state: ResultState): HostBridgePromise<void>
  }
  Keyboard: {
    GetColor(): HostBridgePromise<ColorInfo>
    SetColor(r: number, g: number, b: number): HostBridgePromise<void>
    GetLightBrightness(): HostBridgePromise<RGBKeyboardBrightnessLevel>
    SetLightBrightness(br: RGBKeyboardBrightnessLevel): HostBridgePromise<void>
  }
  PerformanceMode: {
    Get(): HostBridgePromise<SystemPerMode>
    Set(mode: SystemPerMode): HostBridgePromise<void>
  }
  ConfigCtrl: {
    GetConfig(): HostBridgePromise<import('@/types/config').JiaoLongConfigType>
    SetConfig(configJson: string): HostBridgePromise<void>
    ExportConfig(): HostBridgePromise<string>
    ImportConfig(): HostBridgePromise<string>
  }
  AutoStart: {
    Enable(): HostBridgePromise<void>
    Disable(): HostBridgePromise<void>
    IsEnabled(): HostBridgePromise<boolean>
  }
  AutoFan: {
    Start(): HostBridgePromise<void>
    Stop(): HostBridgePromise<void>
    IsRunning(): HostBridgePromise<boolean>
    GetAdaptiveState(): HostBridgePromise<import('@/types/config').AdaptiveFanStatusType>
    ResetAdaptive(): HostBridgePromise<void>
  }
  ThrmLink: {
    Start(): HostBridgePromise<void>
    Stop(): HostBridgePromise<void>
    IsRunning(): HostBridgePromise<boolean>
    GetState(): HostBridgePromise<import('@/types/config').ThrmLinkStateType>
    TestConnection(): HostBridgePromise<string>
    PushToThrm(): HostBridgePromise<void>
    PullFromThrm(): HostBridgePromise<void>
    DetectDevice(): HostBridgePromise<ThrmDeviceInfo>
    SetEnabled(enabled: boolean): HostBridgePromise<void>
    /** THRM 散热器当前风扇转速与设备名, 趋势图用; 未检测到设备时 Success=false */
    GetFanRpm(): HostBridgePromise<ThrmFanInfo>
  }
  Update: {
    Version(): HostBridgePromise<string>
    Check(): HostBridgePromise<UpdateCheckInfo>
    GetInstallProgress(): HostBridgePromise<InstallProgressType>
    Install(useMirror?: boolean): HostBridgePromise<void>
  }
  KeyboardGradient: {
    Start(): HostBridgePromise<void>
    Stop(): HostBridgePromise<void>
    IsRunning(): HostBridgePromise<boolean>
  }
  NvidiaGpu: {
    GetGpuName(gpuIndex?: number): HostBridgePromise<string>
    GetGpuDriverVersion(gpuIndex?: number): HostBridgePromise<string>
    GetGpuDriverDate(gpuIndex?: number): HostBridgePromise<string>
    GetGpuMemoryTotal(gpuIndex?: number): HostBridgePromise<string>
    GetGpuBusWidth(gpuIndex?: number): HostBridgePromise<string>
    GetGpuUtilization(gpuIndex?: number): HostBridgePromise<number>
    GetGpuMemoryUtilization(gpuIndex?: number): HostBridgePromise<number>
    GetGpuCoreClock(gpuIndex?: number): HostBridgePromise<number>
    GetGpuMemoryClock(gpuIndex?: number): HostBridgePromise<number>
    GetGpuTemperature(gpuIndex?: number): HostBridgePromise<number>
    GetGpuFanSpeed(gpuIndex?: number): HostBridgePromise<number>
    GetGpuPower(gpuIndex?: number): HostBridgePromise<number>
    GetGpuCoreClockRange(gpuIndex?: number): HostBridgePromise<RangeInfo>
    GetGpuMemoryClockRange(gpuIndex?: number): HostBridgePromise<RangeInfo>
    LockGpuClock(freq: number, gpuIndex?: number): HostBridgePromise<void>
    LockGpuClock(minFreq: number, maxFreq: number, gpuIndex?: number): HostBridgePromise<void>
    LockGpuClockRange(minFreq: number, maxFreq: number, gpuIndex?: number): HostBridgePromise<void>
    ResetGpuClock(gpuIndex?: number): HostBridgePromise<void>
    LockMemoryClock(freq: number, gpuIndex?: number): HostBridgePromise<void>
    LockMemoryClockRange(minFreq: number, maxFreq: number, gpuIndex?: number): HostBridgePromise<void>
    ResetMemoryClock(gpuIndex?: number): HostBridgePromise<void>
    GetGpuCurveCapabilities(gpuIndex?: number): HostBridgePromise<GpuCurveCapabilitiesInfo>
    GetGpuCurveStatus(gpuIndex?: number): HostBridgePromise<GpuCurveStatusInfo>
    SetGpuOffsets(coreOffsetMhz: number, memoryOffsetMhz: number, gpuIndex?: number): HostBridgePromise<void>
    ResetGpuCurve(gpuIndex?: number): HostBridgePromise<void>
  }
  Power: {
    SetCPUMaxFrequency(mhz: number): HostBridgePromise<void>
    DisableTurbo(): HostBridgePromise<void>
    EnableTurbo(): HostBridgePromise<void>
  }
  SystemInfo: {
    GetSystemOverview(): HostBridgePromise<SystemOverview>
    GetStorageInfo(): HostBridgePromise<StorageInfo>
    OpenUrl(url: string): HostBridgePromise<void>
    GetPowerStatus(): HostBridgePromise<import('@/types/config').PowerStatusType>
  }
  Status: {
    GetStatus(): HostBridgePromise<import('@/types/config').RuntimeStatusType>
  }
  Maintenance: {
    ExportCsv(fileName: string, content: string): HostBridgePromise<string>
    CreateBackup(): HostBridgePromise<BackupInfo>
    ListBackups(): HostBridgePromise<BackupListItem[]>
    RestoreBackup(name: string): HostBridgePromise<{ Name: string; Files: number }>
    RunDiagnostics(): HostBridgePromise<DiagnosticsResult>
  }
  Battery: {
    GetStatus(): HostBridgePromise<import('@/types/config').BatteryStatusType>
    Enable(low: number, high: number, allowInitialDischarge: boolean): HostBridgePromise<import('@/types/config').BatteryStatusType>
    Disable(): HostBridgePromise<import('@/types/config').BatteryStatusType>
    Pause(): HostBridgePromise<import('@/types/config').BatteryStatusType>
    Resume(): HostBridgePromise<import('@/types/config').BatteryStatusType>
    ChargeToFullOnce(): HostBridgePromise<import('@/types/config').BatteryStatusType>
    CancelFullChargeOnce(allowHighSoc: boolean): HostBridgePromise<import('@/types/config').BatteryStatusType>
    ResetChannel(): HostBridgePromise<void>
    GetDiagnostics(): HostBridgePromise<import('@/types/config').EcDiagnosticsType>
    GetHealth(): HostBridgePromise<import('@/types/config').BatteryHealthType>
    GetPowerHistory(): HostBridgePromise<import('@/types/config').BatteryPowerHistoryType>
    GetBatteryHistory(): HostBridgePromise<import('@/types/config').BatteryHistoryType>
    ClearBatteryHistory(): HostBridgePromise<void>
  }
  Scene: {
    Apply(name: string): HostBridgePromise<void>
  }
  Sensor: {
    GetSnapshot(): HostBridgePromise<import('@/types/config').SensorSnapshotType>
  }
  Telemetry: {
    GetHistory(): HostBridgePromise<import('@/types/config').TelemetryHistoryType>
    Clear(): HostBridgePromise<void>
    ExportCsv(): HostBridgePromise<string>
  }
  TempAlert: {
    GetState(): HostBridgePromise<import('@/types/config').TempAlertStateType>
    ClearHistory(): HostBridgePromise<void>
    ExportCsv(): HostBridgePromise<string>
  }
  RyzenSmu: {
    SetStapmLimit(watts: number): HostBridgePromise<void>
    SetStapmTime(seconds: number): HostBridgePromise<void>
    SetFastLimit(watts: number): HostBridgePromise<void>
    SetSlowLimit(watts: number): HostBridgePromise<void>
    SetSlowTime(seconds: number): HostBridgePromise<void>
    SetPptLimitRsmu(watts: number): HostBridgePromise<void>
    SetVrmCurrentMp1(milliamps: number): HostBridgePromise<void>
    SetVrmCurrentRsmu(milliamps: number): HostBridgePromise<void>
    SetEdcLimitMp1(milliamps: number): HostBridgePromise<void>
    SetEdcLimitRsmu(milliamps: number): HostBridgePromise<void>
    SetTempLimitMp1(celsius: number): HostBridgePromise<void>
    SetTempLimitRsmu(celsius: number): HostBridgePromise<void>
    SetPboScalar(value: number): HostBridgePromise<void>
    SetOcClk(mhz: number): HostBridgePromise<void>
    SetPerCoreOcClk(coreIdx: number, mhz: number): HostBridgePromise<void>
    SetOcVolt(millivolts: number): HostBridgePromise<void>
    EnableOc(): HostBridgePromise<void>
    DisableOc(): HostBridgePromise<void>
    SetCurveOptimizerAll(value: number): HostBridgePromise<void>
    SetCurveOptimizerPerCore(coreIdx: number, value: number): HostBridgePromise<void>
    GetSmuTelemetry(): HostBridgePromise<SmuTelemetry>
  }
  Osd: {
    ShowTest(kind: string, value: number): HostBridgePromise<void>
    GetVolume(): HostBridgePromise<OsdVolumeState>
    SetVolume(percent: number): HostBridgePromise<void>
    SetMute(muted: boolean): HostBridgePromise<void>
    GetLockStates(): HostBridgePromise<OsdLockStates>
    SetCapsLock(enabled: boolean): HostBridgePromise<void>
    SetNumLock(enabled: boolean): HostBridgePromise<void>
    SetFnLock(enabled: boolean): HostBridgePromise<void>
    SetTouchpadLock(enabled: boolean): HostBridgePromise<void>
    GetRecentEvents(): HostBridgePromise<import('@/types/config').OsdRecentEventsType>
  }
}

declare global {
  interface Window {
    chrome?: {
      webview?: {
        postMessage: (message: unknown) => unknown
        addEventListener: (type: string, listener: (e: MessageEvent) => void) => void
        removeEventListener: (type: string, listener: (e: MessageEvent) => void) => void
        hostObjects: {
          bridge: BridgeApi
        }
      }
    }
  }
}

/**
 * 惰性获取 WebView2 bridge。
 * 不能在模块顶层直接访问 window.chrome.webview.hostObjects.bridge：
 * 一旦获取失败，整个模块会抛异常导致 main.ts 无法执行、页面白屏。
 * 这里通过 Proxy 在真正调用时才解析，模块加载永不失败；成功获取后缓存引用。
 */
function tauriInvoke<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const internals = (window as any).__TAURI_INTERNALS__
  if (!internals || typeof internals.invoke !== 'function') {
    return Promise.reject(new Error('Tauri 宿主不可用（请通过 JiaoLongControl 桌面程序使用）'))
  }
  return internals.invoke(cmd, args ?? {}) as Promise<T>
}

function windowAction(action: string, direction?: string): void {
  tauriInvoke('window_action', {action, direction: direction ?? null}).catch(() => {})
}

function setHostTheme(isLight: boolean): void {
  tauriInvoke('set_theme', {isLight}).catch(() => {})
}

async function invokeRust(method: string, params: Record<string, unknown>): Promise<string> {
  const line = await tauriInvoke<unknown>('rpc', {method, params})
  if (typeof line !== 'string') throw new Error(`RPC ${method} 响应格式异常`)
  return line
}

/**
 * Rust 常驻后端路由表：method -> 位置参数名（与下方包装函数入参顺序一致）。
 * 仅收录 Rust daemon 已完整实现且状态归属清晰的方法；其余仍走 C# 控制器。
 * 传输失败时会自动回退原 C# 方法并记住离线状态，本会话不再尝试 Rust。
 */
const RUST_ROUTES: Record<string, readonly string[]> = {
  'CPU.SetCpuShortPower': ['sp'],
  'CPU.SetCpuLongPower': ['lp'],
  'CPU.SetCPUTempWall': ['tw'],
  'CPU.GetCPUThermometer': [],
  'CPU.GetCpuUsage': [],
  'CPU.GetCpuInfo': [],
  'CPU.GetCpuFrequency': [],
  'CPU.GetPhysicalCoreCount': [],
  'CPU.GetCoreTopology': [],

  'Fan.GetFanSpeed': [],
  'Fan.SetFanSpeed': ['fanSpeed'],
  'Fan.RemoveFanSpeed': [],
  'Fan.GetLockState': [],

  'GPU.Get': [],
  'GPU.Set': ['mode'],
  'LogoLight.Get': [],
  'LogoLight.Set': ['state'],
  'Keyboard.GetColor': [],
  'Keyboard.SetColor': ['r', 'g', 'b'],
  'Keyboard.GetLightBrightness': [],
  'PerformanceMode.Get': [],
  'KeyboardGradient.Start': [],
  'KeyboardGradient.Stop': [],
  'KeyboardGradient.IsRunning': [],

  'NvidiaGpu.GetGpuName': ['gpuIndex'],
  'NvidiaGpu.GetGpuDriverVersion': ['gpuIndex'],
  'NvidiaGpu.GetGpuDriverDate': ['gpuIndex'],
  'NvidiaGpu.GetGpuMemoryTotal': ['gpuIndex'],
  'NvidiaGpu.GetGpuBusWidth': ['gpuIndex'],
  'NvidiaGpu.GetGpuUtilization': ['gpuIndex'],
  'NvidiaGpu.GetGpuMemoryUtilization': ['gpuIndex'],
  'NvidiaGpu.GetGpuCoreClock': ['gpuIndex'],
  'NvidiaGpu.GetGpuMemoryClock': ['gpuIndex'],
  'NvidiaGpu.GetGpuTemperature': ['gpuIndex'],
  'NvidiaGpu.GetGpuFanSpeed': ['gpuIndex'],
  'NvidiaGpu.GetGpuPower': ['gpuIndex'],
  'NvidiaGpu.GetGpuCoreClockRange': ['gpuIndex'],
  'NvidiaGpu.GetGpuMemoryClockRange': ['gpuIndex'],
  'NvidiaGpu.LockGpuClock': ['freq', 'gpuIndex'],
  'NvidiaGpu.LockGpuClockRange': ['minFreq', 'maxFreq', 'gpuIndex'],
  'NvidiaGpu.ResetGpuClock': ['gpuIndex'],
  'NvidiaGpu.LockMemoryClock': ['freq', 'gpuIndex'],
  'NvidiaGpu.LockMemoryClockRange': ['minFreq', 'maxFreq', 'gpuIndex'],
  'NvidiaGpu.ResetMemoryClock': ['gpuIndex'],

  'Power.SetCPUMaxFrequency': ['mhz'],
  'Power.DisableTurbo': [],
  'Power.EnableTurbo': [],

  'SystemInfo.GetSystemOverview': [],
  'SystemInfo.GetStorageInfo': [],
  'SystemInfo.OpenUrl': ['url'],
  'SystemInfo.GetPowerStatus': [],

  'Status.GetStatus': [],

  'Maintenance.ExportCsv': ['fileName', 'content'],
  'Maintenance.CreateBackup': [],
  'Maintenance.ListBackups': [],
  'Maintenance.RunDiagnostics': [],
  'Maintenance.RestoreBackup': ['name'],
  'ConfigCtrl.GetConfig': [],
  'ConfigCtrl.SetConfig': ['configJson'],
  'ConfigCtrl.ExportConfig': [],
  'ConfigCtrl.ImportConfig': [],

  'AutoStart.Enable': [],
  'AutoStart.Disable': [],
  'AutoStart.IsEnabled': [],

  'Battery.GetStatus': [],
  'Battery.Enable': ['low', 'high', 'allowInitialDischarge'],
  'Battery.Disable': [],
  'Battery.Pause': [],
  'Battery.Resume': [],
  'Battery.ChargeToFullOnce': [],
  'Battery.CancelFullChargeOnce': ['allowHighSoc'],
  'Battery.ResetChannel': [],
  'Battery.GetDiagnostics': [],
  'Battery.GetHealth': [],
  'Battery.GetPowerHistory': [],
  'Battery.GetBatteryHistory': [],
  'Battery.ClearBatteryHistory': [],

  'Telemetry.GetHistory': [],
  'Telemetry.Clear': [],
  'Telemetry.ExportCsv': [],
  'TempAlert.GetState': [],
  'TempAlert.ClearHistory': [],
  'TempAlert.ExportCsv': [],

  'ThrmLink.Start': [],
  'ThrmLink.Stop': [],
  'ThrmLink.IsRunning': [],
  'ThrmLink.GetState': [],
  'ThrmLink.TestConnection': [],
  'ThrmLink.PushToThrm': [],
  'ThrmLink.PullFromThrm': [],
  'ThrmLink.DetectDevice': [],
  'ThrmLink.SetEnabled': ['enabled'],
  'ThrmLink.GetFanRpm': [],

  'Update.Version': [],
  'Update.Check': [],
  'Update.GetInstallProgress': [],
  'Update.Install': ['useMirror'],

  'NvidiaGpu.GetGpuCurveCapabilities': ['gpuIndex'],
  'NvidiaGpu.GetGpuCurveStatus': ['gpuIndex'],
  'NvidiaGpu.SetGpuOffsets': ['coreOffsetMhz', 'memoryOffsetMhz', 'gpuIndex'],
  'NvidiaGpu.ResetGpuCurve': ['gpuIndex'],

  'PerformanceMode.Set': ['mode'],
  'Keyboard.SetLightBrightness': ['br'],
  'CPU.GetCpuPower': [],
  'CPU.GetCpuVoltage': [],
  'Osd.ShowTest': ['kind', 'value'],
  'Osd.GetVolume': [],
  'Osd.SetVolume': ['percent'],
  'Osd.SetMute': ['muted'],
  'Osd.GetLockStates': [],
  'Osd.SetCapsLock': ['enabled'],
  'Osd.SetNumLock': ['enabled'],
  'Osd.SetFnLock': ['enabled'],
  'Osd.SetTouchpadLock': ['enabled'],
  'Osd.GetRecentEvents': [],

  'AutoFan.Start': [],
  'AutoFan.Stop': [],
  'AutoFan.IsRunning': [],
  'AutoFan.GetAdaptiveState': [],
  'AutoFan.ResetAdaptive': [],

  'Scene.Apply': ['name'],
  'Sensor.GetSnapshot': [],


  'RyzenSmu.SetStapmLimit': ['watts'],
  'RyzenSmu.SetStapmTime': ['seconds'],
  'RyzenSmu.SetFastLimit': ['watts'],
  'RyzenSmu.SetSlowLimit': ['watts'],
  'RyzenSmu.SetSlowTime': ['seconds'],
  'RyzenSmu.SetPptLimitRsmu': ['watts'],
  'RyzenSmu.SetVrmCurrentMp1': ['milliamps'],
  'RyzenSmu.SetVrmCurrentRsmu': ['milliamps'],
  'RyzenSmu.SetEdcLimitMp1': ['milliamps'],
  'RyzenSmu.SetEdcLimitRsmu': ['milliamps'],
  'RyzenSmu.SetTempLimitMp1': ['celsius'],
  'RyzenSmu.SetTempLimitRsmu': ['celsius'],
  'RyzenSmu.SetPboScalar': ['value'],
  'RyzenSmu.SetOcClk': ['mhz'],
  'RyzenSmu.SetPerCoreOcClk': ['coreIdx', 'mhz'],
  'RyzenSmu.SetOcVolt': ['millivolts'],
  'RyzenSmu.EnableOc': [],
  'RyzenSmu.DisableOc': [],
  'RyzenSmu.SetCurveOptimizerAll': ['value'],
  'RyzenSmu.SetCurveOptimizerPerCore': ['coreIdx', 'value'],
  'RyzenSmu.GetSmuTelemetry': [],
}

function buildRustParams(names: readonly string[], args: unknown[]): Record<string, unknown> {
  const params: Record<string, unknown> = {}
  for (let i = 0; i < names.length; i++) {
    const name = names[i]
    const v = args[i]
    if (name !== undefined && v !== undefined) params[name] = v
  }
  return params
}

/**
 * 所有控制器方法统一经 Tauri command `rpc` 进入进程内 Rust daemon。
 * 保持与原 WebView2 hostObjects 一致的 { toJson(): Promise<string> } 形状，
 * 上层 page/store 调用方式零改动。
 */
const raw: BridgeApi = new Proxy({} as BridgeApi, {
  get: (_target, controllerProp: string | symbol) => {
    const controller = String(controllerProp)
    return new Proxy(
      {},
      {
        get: (_ctrlTarget, methodProp: string | symbol) => {
          const method = String(methodProp)
          const key = `${controller}.${method}`
          const paramNames = RUST_ROUTES[key]
          return (...args: unknown[]) => ({
            toJson: async (): Promise<string> => {
              if (!paramNames) throw new Error(`RPC 方法未登记: ${key}`)
              return invokeRust(key, buildRustParams(paramNames, args))
            },
          })
        },
      },
    )
  },
})

/**
 * 统一调用入口。
 * 加超时兜底: WebView2 的异步宿主代理在极少数情况下不会 settle
 * (宿主方法里的阻塞调用/COM 异常没被转成 reject), 前端就会永远停在 loading。
 * 这里超时后 reject, 让调用方的 finally 一定能复位 UI。
 */
const CALL_TIMEOUT_MS = 15000

export async function call<T>(
  promise: HostBridgePromise<T>,
  timeoutMs = CALL_TIMEOUT_MS,
): Promise<CommandResult<T>> {
  let timer: number | undefined
  const timeout = new Promise<never>((_, reject) => {
    timer = window.setTimeout(
      () => reject(new Error(`桥调用超时（${timeoutMs}ms），宿主未响应`)),
      timeoutMs,
    )
  })
  try {
    const json = await Promise.race([promise.toJson(), timeout])
    return JSON.parse(json)
  } finally {
    if (timer !== undefined) clearTimeout(timer)
  }
}
const CACHE_TTL_MS = 1000 // 动态监控类：1 秒内复用，保证实时性
const STATIC_TTL_MS = 30 * 1000 // 静态信息类：30S 内复用

const readCache = new Map<string, { result: unknown; ts: number }>()

function cached<T>(
  ttlMs: number,
  key: string,
  exec: () => Promise<CommandResult<T>>,
): Promise<CommandResult<T>> {
  const now = Date.now()
  const hit = readCache.get(key)
  if (hit && now - hit.ts < ttlMs) {
    return Promise.resolve(hit.result as CommandResult<T>)
  }
  const started = performance.now()
  return exec().then((result) => {
    const cost = performance.now() - started
    if (cost > 300) timing(`bridge ${key}`, started)
    readCache.set(key, { result, ts: Date.now() })
    return result
  })
}

function toByte(value: number): number {
  if (!Number.isInteger(value)) {
    throw new Error('必须是整数')
  }
  return value
}

export const CPU = {
  SetCpuShortPower: (sp: number) => call(raw.CPU.SetCpuShortPower(toByte(sp))),
  SetCpuLongPower: (lp: number) => call(raw.CPU.SetCpuLongPower(toByte(lp))),
  SetCPUTempWall: (tw: number) => call(raw.CPU.SetCPUTempWall(toByte(tw))),
  GetCPUThermometer: () =>
    cached(CACHE_TTL_MS, 'CPU.GetCPUThermometer', () => call(raw.CPU.GetCPUThermometer())),
  GetCpuUsage: () => cached(CACHE_TTL_MS, 'CPU.GetCpuUsage', () => call(raw.CPU.GetCpuUsage())),
  GetCpuInfo: () => cached(STATIC_TTL_MS, 'CPU.GetCpuInfo', () => call(raw.CPU.GetCpuInfo())),
  GetCpuFrequency: () =>
    cached(CACHE_TTL_MS, 'CPU.GetCpuFrequency', () => call(raw.CPU.GetCpuFrequency())),
  GetCpuVoltage: () =>
    cached(CACHE_TTL_MS, 'CPU.GetCpuVoltage', () => call(raw.CPU.GetCpuVoltage())),
  GetPhysicalCoreCount: () =>
    cached(STATIC_TTL_MS, 'CPU.GetPhysicalCoreCount', () => call(raw.CPU.GetPhysicalCoreCount())),
  GetCpuPower: () => cached(CACHE_TTL_MS, 'CPU.GetCpuPower', () => call(raw.CPU.GetCpuPower())),
  GetCoreTopology: () =>
    cached(STATIC_TTL_MS, 'CPU.GetCoreTopology', () => call(raw.CPU.GetCoreTopology())),
}

export const Fan = {
  GetFanSpeed: () => cached(CACHE_TTL_MS, 'Fan.GetFanSpeed', () => call(raw.Fan.GetFanSpeed())),
  SetFanSpeed: (fanSpeed: number) =>
    call(raw.Fan.SetFanSpeed(Math.max(0, Math.min(255, Math.round(fanSpeed / 100))))),
  RemoveFanSpeed: () => call(raw.Fan.RemoveFanSpeed()),
  GetLockState: () => call(raw.Fan.GetLockState()),
}

export const GPU = {
  Get: () => call(raw.GPU.Get()),
  Set: (mode: GPUMode) => call(raw.GPU.Set(mode)),
}

export const LogoLight = {
  Get: () => call(raw.LogoLight.Get()),
  Set: (state: ResultState) => call(raw.LogoLight.Set(state)),
}

export const Keyboard = {
  GetColor: () => call(raw.Keyboard.GetColor()),
  SetColor: (r: number, g: number, b: number) =>
    call(raw.Keyboard.SetColor(toByte(r), toByte(g), toByte(b))),
  GetLightBrightness: () => call(raw.Keyboard.GetLightBrightness()),
  SetLightBrightness: (br: RGBKeyboardBrightnessLevel) => call(raw.Keyboard.SetLightBrightness(br)),
}

export const PerformanceMode = {
  Get: () => call(raw.PerformanceMode.Get()),
  Set: (mode: SystemPerMode) => call(raw.PerformanceMode.Set(mode)),
}

export const Boot = {
  Enable: () => call(raw.AutoStart.Enable()),
  Disable: () => call(raw.AutoStart.Disable()),
  IsEnabled: () => call(raw.AutoStart.IsEnabled()),
}

export const AutoFanControl = {
  Start: () => call(raw.AutoFan.Start()),
  Stop: () => call(raw.AutoFan.Stop()),
  IsRunning: () => call(raw.AutoFan.IsRunning()),
  GetAdaptiveState: () => call(raw.AutoFan.GetAdaptiveState()),
  ResetAdaptive: () => call(raw.AutoFan.ResetAdaptive()),
}

export const ThrmLink = {
  Start: () => call(raw.ThrmLink.Start()),
  Stop: () => call(raw.ThrmLink.Stop()),
  IsRunning: () => call(raw.ThrmLink.IsRunning()),
  GetState: () => call(raw.ThrmLink.GetState()),
  TestConnection: () => call(raw.ThrmLink.TestConnection()),
  PushToThrm: () => call(raw.ThrmLink.PushToThrm()),
  PullFromThrm: () => call(raw.ThrmLink.PullFromThrm()),
  DetectDevice: () => call(raw.ThrmLink.DetectDevice()),
  SetEnabled: (enabled: boolean) => call(raw.ThrmLink.SetEnabled(enabled)),
  GetFanRpm: () => call(raw.ThrmLink.GetFanRpm()),
}

export const Update = {
  Version: () => call(raw.Update.Version()),
  Check: () => call(raw.Update.Check()),
  GetInstallProgress: () => call(raw.Update.GetInstallProgress()),
  Install: (useMirror = false) => call(raw.Update.Install(useMirror)),
}

export const KeyboardGradient = {
  Start: () => call(raw.KeyboardGradient.Start()),
  Stop: () => call(raw.KeyboardGradient.Stop()),
  IsRunning: () => call(raw.KeyboardGradient.IsRunning()),
}

type NvidiaGpuRaw = BridgeApi['NvidiaGpu']

/** NvidiaGpu 的只读方法名: 签名为 (gpuIndex?: number) => HostBridgePromise<unknown> */
type NvidiaGpuGetterName = {
  [K in keyof NvidiaGpuRaw]: NvidiaGpuRaw[K] extends (
    gpuIndex?: number,
  ) => HostBridgePromise<unknown>
    ? K
    : never
}[keyof NvidiaGpuRaw]

/** 按方法名生成带缓存的只读包装, 消费侧类型与原手写版一致 */
function gpuCached<K extends NvidiaGpuGetterName>(name: K, ttlMs: number) {
  type Called = NvidiaGpuRaw[K] extends (gpuIndex?: number) => HostBridgePromise<infer T>
    ? (gpuIndex?: number) => Promise<CommandResult<T>>
    : never
  return ((gpuIndex?: number) => {
    const fn = raw.NvidiaGpu[name] as (gpuIndex?: number) => HostBridgePromise<unknown>
    return cached(ttlMs, `NvidiaGpu.${name}(${gpuIndex ?? ''})`, () => call(fn(gpuIndex)))
  }) as Called
}

export const NvidiaGpu = {
  GetGpuName: gpuCached('GetGpuName', STATIC_TTL_MS),
  GetGpuDriverVersion: gpuCached('GetGpuDriverVersion', STATIC_TTL_MS),
  GetGpuDriverDate: gpuCached('GetGpuDriverDate', STATIC_TTL_MS),
  GetGpuMemoryTotal: gpuCached('GetGpuMemoryTotal', STATIC_TTL_MS),
  GetGpuBusWidth: gpuCached('GetGpuBusWidth', STATIC_TTL_MS),
  GetGpuUtilization: gpuCached('GetGpuUtilization', CACHE_TTL_MS),
  GetGpuMemoryUtilization: gpuCached('GetGpuMemoryUtilization', CACHE_TTL_MS),
  GetGpuCoreClock: gpuCached('GetGpuCoreClock', CACHE_TTL_MS),
  GetGpuMemoryClock: gpuCached('GetGpuMemoryClock', CACHE_TTL_MS),
  GetGpuTemperature: gpuCached('GetGpuTemperature', CACHE_TTL_MS),
  GetGpuFanSpeed: gpuCached('GetGpuFanSpeed', CACHE_TTL_MS),
  GetGpuPower: gpuCached('GetGpuPower', CACHE_TTL_MS),
  GetGpuCoreClockRange: gpuCached('GetGpuCoreClockRange', STATIC_TTL_MS),
  GetGpuMemoryClockRange: gpuCached('GetGpuMemoryClockRange', STATIC_TTL_MS),
  GetGpuCurveCapabilities: gpuCached('GetGpuCurveCapabilities', STATIC_TTL_MS),
  LockGpuClock: (freq: number, gpuIndex?: number) =>
    call(raw.NvidiaGpu.LockGpuClock(freq, gpuIndex)),
  LockGpuClockRange: (minFreq: number, maxFreq: number, gpuIndex?: number) =>
    call(raw.NvidiaGpu.LockGpuClockRange(minFreq, maxFreq, gpuIndex)),
  ResetGpuClock: (gpuIndex?: number) => call(raw.NvidiaGpu.ResetGpuClock(gpuIndex)),
  LockMemoryClock: (freq: number, gpuIndex?: number) =>
    call(raw.NvidiaGpu.LockMemoryClock(freq, gpuIndex)),
  LockMemoryClockRange: (minFreq: number, maxFreq: number, gpuIndex?: number) =>
    call(raw.NvidiaGpu.LockMemoryClockRange(minFreq, maxFreq, gpuIndex)),
  ResetMemoryClock: (gpuIndex?: number) => call(raw.NvidiaGpu.ResetMemoryClock(gpuIndex)),
  GetGpuCurveStatus: (gpuIndex?: number) => call(raw.NvidiaGpu.GetGpuCurveStatus(gpuIndex)),
  SetGpuOffsets: (coreOffsetMhz: number, memoryOffsetMhz: number, gpuIndex?: number) =>
    call(raw.NvidiaGpu.SetGpuOffsets(coreOffsetMhz, memoryOffsetMhz, gpuIndex)),
  ResetGpuCurve: (gpuIndex?: number) => call(raw.NvidiaGpu.ResetGpuCurve(gpuIndex)),
}

export const SystemInfo = {
  GetSystemOverview: () =>
    cached(STATIC_TTL_MS, 'SystemInfo.GetSystemOverview', () =>
      call(raw.SystemInfo.GetSystemOverview()),
    ),
  GetStorageInfo: () => call(raw.SystemInfo.GetStorageInfo()),
  OpenUrl: (url: string) => call(raw.SystemInfo.OpenUrl(url)),
  GetPowerStatus: () => call(raw.SystemInfo.GetPowerStatus()),
}

export const Status = {
  GetStatus: () => call(raw.Status.GetStatus()),
}

export const Maintenance = {
  ExportCsv: (fileName: string, content: string) =>
    call(raw.Maintenance.ExportCsv(fileName, content)),
  CreateBackup: () => call(raw.Maintenance.CreateBackup()),
  ListBackups: () => call(raw.Maintenance.ListBackups()),
  RestoreBackup: (name = '') => call(raw.Maintenance.RestoreBackup(name)),
  RunDiagnostics: () => call(raw.Maintenance.RunDiagnostics()),
}

export const Battery = {
  GetStatus: () => call(raw.Battery.GetStatus()),
  Enable: (low: number, high: number, allowInitialDischarge: boolean) =>
    call(raw.Battery.Enable(low, high, allowInitialDischarge)),
  Disable: () => call(raw.Battery.Disable()),
  Pause: () => call(raw.Battery.Pause()),
  Resume: () => call(raw.Battery.Resume()),
  ChargeToFullOnce: () => call(raw.Battery.ChargeToFullOnce()),
  CancelFullChargeOnce: (allowHighSoc: boolean) =>
    call(raw.Battery.CancelFullChargeOnce(allowHighSoc)),
  ResetChannel: () => call(raw.Battery.ResetChannel()),
  GetDiagnostics: () => call(raw.Battery.GetDiagnostics()),
  GetHealth: () => call(raw.Battery.GetHealth()),
  GetPowerHistory: () => call(raw.Battery.GetPowerHistory()),
  GetBatteryHistory: () => call(raw.Battery.GetBatteryHistory()),
  ClearBatteryHistory: () => call(raw.Battery.ClearBatteryHistory()),
}

export const Scene = {
  Apply: (name: string) => call(raw.Scene.Apply(name)),
}

export const Sensor = {
  GetSnapshot: () => call(raw.Sensor.GetSnapshot()),
}

export const Telemetry = {
  GetHistory: () => call(raw.Telemetry.GetHistory()),
  Clear: () => call(raw.Telemetry.Clear()),
  ExportCsv: () => call(raw.Telemetry.ExportCsv()),
}

export const TempAlert = {
  GetState: () => call(raw.TempAlert.GetState()),
  ClearHistory: () => call(raw.TempAlert.ClearHistory()),
  ExportCsv: () => call(raw.TempAlert.ExportCsv()),
}

export const RyzenSmu = {
  SetStapmLimit: (watts: number) => call(raw.RyzenSmu.SetStapmLimit(watts)),
  SetStapmTime: (seconds: number) => call(raw.RyzenSmu.SetStapmTime(seconds)),
  SetFastLimit: (watts: number) => call(raw.RyzenSmu.SetFastLimit(watts)),
  SetSlowLimit: (watts: number) => call(raw.RyzenSmu.SetSlowLimit(watts)),
  SetSlowTime: (seconds: number) => call(raw.RyzenSmu.SetSlowTime(seconds)),
  SetPptLimitRsmu: (watts: number) => call(raw.RyzenSmu.SetPptLimitRsmu(watts)),
  SetVrmCurrentMp1: (milliamps: number) => call(raw.RyzenSmu.SetVrmCurrentMp1(milliamps)),
  SetVrmCurrentRsmu: (milliamps: number) => call(raw.RyzenSmu.SetVrmCurrentRsmu(milliamps)),
  SetEdcLimitMp1: (milliamps: number) => call(raw.RyzenSmu.SetEdcLimitMp1(milliamps)),
  SetEdcLimitRsmu: (milliamps: number) => call(raw.RyzenSmu.SetEdcLimitRsmu(milliamps)),
  SetTempLimitMp1: (celsius: number) => call(raw.RyzenSmu.SetTempLimitMp1(celsius)),
  SetTempLimitRsmu: (celsius: number) => call(raw.RyzenSmu.SetTempLimitRsmu(celsius)),
  SetPboScalar: (value: number) => call(raw.RyzenSmu.SetPboScalar(value)),
  SetOcClk: (mhz: number) => call(raw.RyzenSmu.SetOcClk(mhz)),
  SetPerCoreOcClk: (coreIdx: number, mhz: number) =>
    call(raw.RyzenSmu.SetPerCoreOcClk(coreIdx, mhz)),
  SetOcVolt: (millivolts: number) => call(raw.RyzenSmu.SetOcVolt(millivolts)),
  EnableOc: () => call(raw.RyzenSmu.EnableOc()),
  DisableOc: () => call(raw.RyzenSmu.DisableOc()),
  SetCurveOptimizerAll: (value: number) => call(raw.RyzenSmu.SetCurveOptimizerAll(value)),
  SetCurveOptimizerPerCore: (coreIdx: number, value: number) =>
    call(raw.RyzenSmu.SetCurveOptimizerPerCore(coreIdx, value)),
  GetSmuTelemetry: () =>
    cached(CACHE_TTL_MS, 'RyzenSmu.GetSmuTelemetry', () => call(raw.RyzenSmu.GetSmuTelemetry())),
}
export const Power = {
  SetCPUMaxFrequency: (mhz: number) => call(raw.Power.SetCPUMaxFrequency(mhz)),
  DisableTurbo: () => call(raw.Power.DisableTurbo()),
  EnableTurbo: () => call(raw.Power.EnableTurbo()),
}

export const Osd = {
  ShowTest: (kind: string, value = 0) => call(raw.Osd.ShowTest(kind, value)),
  GetVolume: () => call(raw.Osd.GetVolume()),
  SetVolume: (percent: number) => call(raw.Osd.SetVolume(percent)),
  SetMute: (muted: boolean) => call(raw.Osd.SetMute(muted)),
  GetLockStates: () => call(raw.Osd.GetLockStates()),
  SetCapsLock: (enabled: boolean) => call(raw.Osd.SetCapsLock(enabled)),
  SetNumLock: (enabled: boolean) => call(raw.Osd.SetNumLock(enabled)),
  SetFnLock: (enabled: boolean) => call(raw.Osd.SetFnLock(enabled)),
  SetTouchpadLock: (enabled: boolean) => call(raw.Osd.SetTouchpadLock(enabled)),
  GetRecentEvents: () => call(raw.Osd.GetRecentEvents()),
}

export const Config = {
  GetConfig: () => call(raw.ConfigCtrl.GetConfig()),
  SetConfig: (config: import('@/types/config').JiaoLongConfigType) =>
    call(raw.ConfigCtrl.SetConfig(JSON.stringify(config))),
  ExportConfig: () => call(raw.ConfigCtrl.ExportConfig()),
  ImportConfig: () => call(raw.ConfigCtrl.ImportConfig()),
}
export const Window = {
  Minimize: () => windowAction('minimize'),
  Maximize: () => windowAction('maximize'),
  Drag: () => windowAction('drag'),
  Close: () => windowAction('close'),
  ResizeDrag: (direction: string) => windowAction('resize', direction),
  SetTheme: (isLight: boolean) => setHostTheme(isLight),
}

