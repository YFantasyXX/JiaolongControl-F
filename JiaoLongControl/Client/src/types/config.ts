// 与 C# JiaoLongConfig.cs 保持同步
// 新增字段：在 C# 类中加属性，在此 interface 中加对应字段

export interface FanPoint {
  temp: number
  speed: number
}

export type ThemeMode = 'light' | 'dark' | 'system'

export interface AppSectionType {
  BootMinimized: boolean
  BootAdvancedFanControlSystem: boolean
  BootAdvancedCPUSystem: boolean
  BootAdvancedGPUSystem: boolean
  BootSetRyzenSmuCurveOptimizerAll: boolean
  BootSetRyzenSmuCurveOptimizerPerCore: boolean
  BootKeyboardGradient: boolean
  CpuCurveOptimizerPerCore: boolean
  BootGpuUseAdvancedOffsets: boolean
  Theme: ThemeMode
  /** 主窗口记忆宽度 (DIP), 0 = 未记忆, 关闭时写入当前窗口大小 */
  WindowWidth: number
  /** 主窗口记忆高度 (DIP), 0 = 未记忆, 关闭时写入当前窗口大小 */
  WindowHeight: number
}

export interface CpuProfileDataType {
  CpuLongPower: number
  CpuShortPower: number
  CpuTempWall: number
  CpuMaxFrequency: number
  CpuTurbo: boolean
}

export interface CpuSectionType {
  CpuProfile: string
  Default: CpuProfileDataType
  Performance: CpuProfileDataType
  Saving: CpuProfileDataType
  Custom: CpuProfileDataType
}

export interface GpuSectionType {
  GpuClock: number
  MemoryClock: number
  CoreClockOffsetMhz: number
  MemoryClockOffsetMhz: number
}

/** 一套风扇曲线方案 */
export interface FanProfileType {
  Name: string
  CpuFanCurve: FanPoint[]
  GpuFanCurve: FanPoint[]
}

/** THRM 双向联动设置 (与 C# ThrmLinkSection 保持一致) */
export interface ThrmLinkSectionType {
  Enabled: boolean
  /** 启动时检测到 THRM Core 就自动开启联动 */
  AutoEnable: boolean
  SyncTargetTemp: boolean
  SyncLearnMode: boolean
  SyncCurve: boolean
  SyncAutoControl: boolean
  PollIntervalMs: number
  /** jiaolong=本机优先 / thrm=THRM 优先 */
  PreferredSource: string
}

/** THRM 联动实时状态 */
export interface ThrmLinkStateType {
  Enabled: boolean
  Connected: boolean
  DeviceName: string
  CpuTemp: number
  GpuTemp: number
  FanRpm: number
  AutoControl: boolean
  TargetTemp: number
  LearningBias: string
  ActiveProfileName: string
  CurvePointCount: number
  LastSyncUtc: string
  LastError: string
  SuccessCount: number
  FailCount: number
  /** 本机是否检测到 THRM Core (管道存在) */
  DevicePresent: boolean
  /** 联动服务是否在运行 */
  Running: boolean
}

/** 按电源状态自动切换风扇方案 */
export interface FanAutoSwitchSectionType {
  Enabled: boolean
  AcProfile: string
  BatteryProfile: string
}

export interface FanSectionType {
  FanCurveMerge: boolean
  ManualFanSpeed: number
  CpuFanCurve: FanPoint[]
  GpuFanCurve: FanPoint[]
  Adaptive: AdaptiveFanSectionType
  ThrmLink: ThrmLinkSectionType
  ActiveProfile: string
  Profiles: FanProfileType[]
  AutoSwitch: FanAutoSwitchSectionType
}

/** 自适应学习优化设置 (与 C# AdaptiveFanSection 保持一致) */
export interface AdaptiveFanSectionType {
  Enabled: boolean
  CpuTargetLow: number
  CpuTargetHigh: number
  GpuTargetLow: number
  GpuTargetHigh: number
  MaxOffsetRpm: number
  HardLimitTemp: number
  PersistLearning: boolean
  /** cool=偏散热 / balanced=均衡 / quiet=偏静音 */
  LearnMode: string
  /** 稳态目标温度上限 (℃) */
  TargetTemp: number
  /** 温度尖峰过滤: 单次跳变 >12℃ 视为异常跳点, 限幅后才进平滑器 */
  SpikeFilter: boolean
  /** 曲线过渡平滑等级: low=灵敏 / medium=均衡 / high=平滑 */
  SmoothLevel: string
}

/** 单个分箱的学习结果 */
export interface LearnedBinType {
  Temp: number
  Rpm: number
  Samples: number
}

/** 单风扇学习状态 (AutoFan.GetAdaptiveState().Data.Cpu / .Gpu) */
export interface AdaptiveFanStateType {
  Enabled: boolean
  TargetLow: number
  TargetHigh: number
  MaxOffsetRpm: number
  HardLimitTemp: number
  Bins: LearnedBinType[]
  LearnedBinCount: number
  TotalSamples: number
  LastUpdateUtc: string
  Maturity: number
  CurrentOffsetRpm: number
}

export interface AdaptiveFanStatusType {
  Enabled: boolean
  MaxOffsetRpm: number
  Cpu: AdaptiveFanStateType
  Gpu: AdaptiveFanStateType
}

export interface SmuSectionType {
  StapmLimit: number
  StapmTime: number
  FastLimit: number
  SlowLimit: number
  SlowTime: number
  PptLimitRsmu: number
  VrmCurrentMp1: number
  VrmCurrentRsmu: number
  EdcLimitMp1: number
  EdcLimitRsmu: number
  TempLimitMp1: number
  TempLimitRsmu: number
  PboScalar: number
  OcClk: number
  OcVolt: number
  CurveOptimizerAll: number
  CurveOptimizerPerCore: number[]
  BootApplyItems: string[]
}

export type OsdPosition = 'TopCenter' | 'BottomCenter' | 'Custom'

export interface OsdSectionType {
  Enabled: boolean
  ShowVolume: boolean
  ShowLockKeys: boolean
  ShowKeyboardBacklight: boolean
  ShowPerformanceMode: boolean
  ShowPerfTelemetry: boolean
  ShowFnLock: boolean
  ShowTouchpad: boolean
  ShowMedia: boolean
  SuppressNativeVolumeOsd: boolean
  AnimationMs: number
  DurationMs: number
  PollIntervalMs: number
  Position: OsdPosition
  CustomX: number
  CustomY: number
  Opacity: number
  Scale: number
}

/** 电池充电阈值配置 (Battery.AllowWrite 默认 false: 未允许时只能只读查看) */
export interface BatterySectionType {
  AllowWrite: boolean
  Low: number
  High: number
  AllowInitialDischarge: boolean
}

export interface JiaoLongConfigType {
  Version: string
  App: AppSectionType
  Cpu: CpuSectionType
  Gpu: GpuSectionType
  Fan: FanSectionType
  Battery: BatterySectionType
  Smu: SmuSectionType
  Osd: OsdSectionType
}

/** 控制状态总览 (Status.GetStatus) */
export interface RuntimeStatusType {
  Version: string
  /** auto=蛟龙曲线接管 / manual=手动锁定 / ec=原厂 EC 温控 */
  ControlOwner: string
  AutoRunning: boolean
  AdaptiveEnabled: boolean
  ActiveProfile: string
  FanCurveMerge: boolean
  EcDriverReady: boolean
  CpuTemp: number
  GpuTemp: number
  CpuFanRpm: number
  GpuFanRpm: number
  ThrmPresent: boolean
  ThrmConnected: boolean
  ThrmRunning: boolean
  ThrmName: string
  /** 电池充电阈值是否启用 (EC 原生阈值模式 0x48) */
  ChargeThresholdEnabled: boolean
  ChargeLow: number
  ChargeHigh: number
  LastError: string
  LastErrorUtc: string
  LastUpdateUtc: string
  SensorFailStreak: number
  WriteFailCount: number
  FanLastError: string
  /** 系统开机时刻 (yyyy-MM-dd HH:mm:ss) */
  BootTime: string
  /** 已开机秒数 */
  UptimeSeconds: number
}

/** 电源状态 (SystemInfo.GetPowerStatus) */
export interface PowerStatusType {
  Known: boolean
  OnAc: boolean
  HasBattery: boolean
  BatteryPercent: number
}

/** 诊断检查项 */
export interface DiagnosticCheckType {
  Name: string
  Ok: boolean
  Detail: string
}

export interface DiagnosticResultType {
  ReportPath: string
  Checks: DiagnosticCheckType[]
  Summary: string
}

/** 配置备份条目 */
export interface BackupItemType {
  Name: string
  SizeBytes: number
  Time: string
}

/** 电池充电阈值 + EC 状态 (Battery.GetStatus) */
export interface BatteryStatusType {
  /** 本次是否成功读到 EC 快照 */
  Available: boolean
  /** 通道是否已锁定 (上次通讯失败; 需人工重置) */
  Poisoned: boolean
  PoisonReason: string
  Error: string
  /** EC 0x847C 电量读数 */
  Soc: number
  /** Windows 系统电量 (0~100, 与任务栏一致; 未知为 -1) */
  WindowsSoc: number
  AcOnline: boolean
  BatteryPresent: boolean
  Charging: boolean
  Discharging: boolean
  /** EC 模式: 0=默认, 2=策略态, 0x48=固件原生阈值 */
  Mode: number
  State: number
  NativeSubstate: number
  NativeHigh: number
  NativeLow: number
  MailboxCommand: number
  MailboxResult: number
  MailboxHigh: number
  MailboxLow: number
  FirmwareVersion: string
  /** 0x83C1 bit4 关机标志 (只读展示) */
  ShutdownFlag: boolean
  RequestedCurrentZero: boolean
  Raw8394: number
  Raw8395: number
  AllowWrite: boolean
  ConfigLow: number
  ConfigHigh: number
  AllowInitialDischarge: boolean
  DriverReady: boolean
}

