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

export interface CpuProfileEntryType extends CpuProfileDataType {
  Id: string
  Name: string
}

export interface CpuSectionType {
  CpuProfile: string
  Profiles: CpuProfileEntryType[]
}

export interface GpuSectionType {
  GpuClock: number
  MemoryClock: number
  /** 0 = 不封顶 */
  GpuClockMax: number
  /** 0 = 不封顶 */
  MemoryClockMax: number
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
  /** 阈值守护: 发现阈值被重置时自动按 Low/High 重新启用 (需 AllowWrite) */
  GuardEnabled: boolean
}

/** 场景一键切换 */
export interface SceneProfileType {
  Name: string
  CpuProfileId: string
  /** 0 = 不封顶 */
  GpuClockMax: number
  /** 0 = 不封顶 */
  MemoryClockMax: number
  FanProfile: string
}

export interface SceneSectionType {
  ActiveScene: string
  Scenes: SceneProfileType[]
}

/** 电源状态联动 */
export interface PowerLinkSectionType {
  Enabled: boolean
  AcCpuProfileId: string
  BatteryCpuProfileId: string
  AcGpuClockMax: number
  BatteryGpuClockMax: number
  AcMemoryClockMax: number
  BatteryMemoryClockMax: number
  AcFanProfile: string
  BatteryFanProfile: string
}

/** 遥测记录 */
export interface TelemetrySectionType {
  Enabled: boolean
  IntervalMs: number
  Capacity: number
}

export interface JiaoLongConfigType {
  Version: string
  App: AppSectionType
  Cpu: CpuSectionType
  Gpu: GpuSectionType
  Fan: FanSectionType
  Battery: BatterySectionType
  Scenes: SceneSectionType
  PowerLink: PowerLinkSectionType
  Telemetry: TelemetrySectionType
  TempAlert: TempAlertSectionType
  Smu: SmuSectionType
  Osd: OsdSectionType
}

/** 温度预警设置 (与 C# TempAlertSection 保持一致) */
export interface TempAlertSectionType {
  Enabled: boolean
  CpuLimit: number
  GpuLimit: number
  VrmLimit: number
  SsdLimit: number
  Hysteresis: number
  OsdEnabled: boolean
}

export interface TempAlertReadingType {
  Key: string
  Label: string
  Value: number
  Limit: number
  /** normal / warn / alert / na */
  Status: string
}

export interface TempAlertIncidentType {
  Id: string
  Component: string
  Label: string
  Limit: number
  Peak: number
  /** Unix ms */
  StartedAt: number
  /** Unix ms, 0 = 进行中 */
  EndedAt: number
}

export interface TempAlertStateType {
  Enabled: boolean
  OsdEnabled: boolean
  Hysteresis: number
  Limits: {CpuLimit: number; GpuLimit: number; VrmLimit: number; SsdLimit: number}
  Readings: TempAlertReadingType[]
  History: TempAlertIncidentType[]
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
  /** 充电已暂停 (固件策略态 0x02 + 状态 0x31) */
  ChargePaused: boolean
  /** 「充满一次」进行中 (阈值临时取消, 等待恢复) */
  ChargeFullOnce: boolean
  /** CPU 温度来源: EC=EC 原生热电偶 / LHM=EC 不可用时的降级来源 / None */
  CpuTempSource: string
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
  /** 阈值守护是否开启 */
  GuardEnabled: boolean
  /** 守护最近一次消息 / 时间 */
  GuardLastMessage: string
  GuardLastUtc: string
  /** EC 适配器类型原始码 (MethodName.SystemAcType); -1 = 不支持/读取失败 */
  AcType: number
  /** 充电已暂停 (策略态 0x02 + 状态 0x31) */
  Paused: boolean
  /** 「充满一次」进行中及原阈值 */
  FullChargeOnceActive: boolean
  FullChargeOnceLow: number
  FullChargeOnceHigh: number
}

/** 充电功率/电流采样点 (Battery.GetPowerHistory) */
export interface BatteryPowerSampleType {
  /** Unix 毫秒时间戳 */
  T: number
  /** 功率 W: 正值充电 / 负值放电 */
  PowerW: number
  /** 电流 A: 同符号 */
  CurrentA: number
  VoltageV: number
  Soc: number
  AcOnline: boolean
}

export interface BatteryPowerHistoryType {
  Supported: boolean
  IntervalMs: number
  Capacity: number
  Items: BatteryPowerSampleType[]
}

/** HID_EVENT20 热键事件记录 (Osd.GetRecentEvents) */
export interface OsdRecentEventType {
  Time: string
  Code: number
  Hex: string
  Name: string
}

export interface OsdRecentEventsType {
  ChannelActive: boolean
  Items: OsdRecentEventType[]
}

/** EC 只读诊断寄存器项 (Battery.GetDiagnostics) */
export interface EcRegisterItemType {
  Name: string
  Address: string
  /** -1 表示读取失败 */
  Value: number
  Hex: string
  Note: string
}

export interface EcDiagnosticsType {
  DriverReady: boolean
  Poisoned: boolean
  PoisonReason: string
  Error: string
  Items: EcRegisterItemType[]
}

/** 电池 / 供电历史采样点 */
export interface BatteryHistoryPointType {
  T: number
  Time: string
  Soc: number
  OnAc: boolean
  PowerW: number
  CurrentA: number
  VoltageV: number
  HealthPercent: number
  FullMWh: number
  DesignedMWh: number
  CycleCount: number
}

export interface BatteryHistoryType {
  Capacity: number
  File: string
  Items: BatteryHistoryPointType[]
}

/** 传感器总览 (Sensor.GetSnapshot) */
export interface CoreSensorType {
  Index: number
  ClockMhz: number
  LoadPercent: number
  Temperature: number
}

/** 扩展硬件传感器读数 (LHM) */
export interface HardwareSensorReadingType {
  Type: string
  Name: string
  Value: number
}

export interface HardwareSensorGroupType {
  Category: string
  Name: string
  Sensors: HardwareSensorReadingType[]
}

export interface MemoryModuleType {
  Slot: string
  CapacityGb: number
  SpeedMhz: number
  ConfiguredMhz: number
  Manufacturer: string
  PartNumber: string
  MemoryType: string
}

export interface PhysicalDiskType {
  Model: string
  SizeGb: number
  InterfaceType: string
  MediaType: string
}

export interface SensorSnapshotType {
  Timestamp: string
  Uptime: string
  Cpu: {
    Name: string
    Cores: number
    Threads: number
    BaseFreqMhz: number
    Usage: number
    FrequencyMhz: number
    Voltage: number
    Temperature: number
    PackagePower: number
    TemperatureSource: string
    TctlTdie: number
    Ccd1Temp: number
    Ccd2Temp: number
    MaxCoreTemp: number
    MaxCoreClockMhz: number
    Vcore: number
    MaxVid: number
    SocVoltage: number
    ProfileName: string
    Pl1: number
    Pl2: number
    TempWall: number
    MaxFrequencyMhz: number
    Turbo: boolean
    /** EC 内部温度寄存器 TSR6..TSR9 (°C, 读不到为 -1) */
    EcTsr6: number
    EcTsr7: number
    EcTsr8: number
    EcTsr9: number
    /** SVI3 TFN 供电模块 (VRM) 温度 °C, 来自 SMU PMTable, 读不到为 -1 */
    VrmVddTemp: number
    VrmSocTemp: number
    VrmMiscTemp: number
    VrmTableVersion: string
    VrmError: string
    CoreSensors: CoreSensorType[]
  }
  Gpu: {
    Name: string
    DriverVersion: string
    MemoryTotal: string
    BusWidth: string
    Utilization: number
    MemoryUtilization: number
    CoreClock: number
    MemoryClock: number
    Temperature: number
    PowerW: number
    FanRpm: number
    MemoryTotalMb: number
    MemoryUsedMb: number
    MemoryFreeMb: number
    PowerLimitW: number
    FanPercent: number
    PState: number
    Throttle: string
    PcieGen: number
    PcieWidth: number
    MaxSmMhz: number
    MaxMemMhz: number
  }
  Storage: {
    Memory: {
      TotalBytes: number
      UsedBytes: number
      Percent: number
      AvailableBytes: number
      PageFileTotalBytes: number
      PageFileUsedBytes: number
      PageFilePercent: number
    }
    Disks: Array<{Name: string; Label: string; TotalBytes: number; UsedBytes: number; Percent: number}>
  } | null
  MemoryModules: MemoryModuleType[]
  PhysicalDisks: PhysicalDiskType[]
  HardwareSensors: HardwareSensorGroupType[]
  Power: PowerStatusType | null
  BatteryHealth: BatteryHealthType | null
  ChargeThreshold: {Enabled: boolean; Low: number; High: number; Paused: boolean}
  Fans: {CpuRpm: number; GpuRpm: number}
}

/** 遥测采样点 */
export interface TelemetrySampleType {
  T: number
  CpuTemp: number
  CpuPower: number
  CpuUsage: number
  CpuFreq: number
  CpuVolt: number
  GpuTemp: number
  GpuPower: number
  GpuUsage: number
  GpuCoreClock: number
  GpuMemClock: number
  GpuFan: number
  CpuFan: number
  Soc: number
  OnAc: boolean
}

export interface TelemetryHistoryType {
  Enabled: boolean
  IntervalMs: number
  Capacity: number
  /** 后台缓冲中的总点数 (Samples 只返回最近 300 点) */
  Total?: number
  Samples: TelemetrySampleType[]
}

/** 电池健康度 (Battery.GetHealth, Windows WMI) */
export interface BatteryHealthType {
  Supported: boolean
  DesignedCapacityMwh: number
  /** 满充容量 (取本次运行内最高读数, 用于健康度估算) */
  FullChargedCapacityMwh: number
  /** 当前这次 WMI 读到的满充容量原始值 (电量计会波动) */
  RawFullChargedCapacityMwh: number
  /** 健康度百分比 (估算); -1 未知 */
  HealthPercent: number
  /** 循环次数; -1 未知 */
  CycleCount: number
  VoltageMv: number
  ChargeRateMw: number
  DischargeRateMw: number
  PowerOnline: boolean
  Error: string
}



