# Fork 说明（自用修改版）

本仓库是 [GaoXanSheng/JiaolongControl](https://github.com/GaoXanSheng/JiaolongControl) 的**个人自用分支**，
在原版基础上增加了「自适应学习风扇曲线」「多套风扇方案」「THRM 外置散热器双向联动」「电池充电阈值」等能力，
并重做了风扇曲线编辑器。

- 上游项目：https://github.com/GaoXanSheng/JiaolongControl
- 本分支：`windows/X86-64`
- 当前版本：见 [Releases](../../releases)；版本号唯一来源是 `JiaoLongControl/JiaoLongControl.csproj` 的 `AppVersion`
- 许可证：与原版一致，MIT（见 [LICENSE.md](LICENSE.md)）

> 除本文件列出的改动外，其余功能均来自上游。硬件控制风险高，本分支不提供任何担保，
> 使用风险自负；出现问题请勿打扰原作者。

---

## 一、为什么要改

原版的「自动风扇控制」做的是三件事：按固定曲线线性插值、EMA 温度平滑（升 0.35 / 降 0.05）、
斜率限速（升 800 / 降 150 RPM/s），再叠加双风扇热管同步系数 0.85。

这套策略手感不错，但曲线本身是静态的：它不会知道在这台机器的这个风道里，
「80℃ 到底需要多少转速」。所以本分支补的是一层**闭环自学习**：在不动用户曲线的前提下，
按实际稳态温度反过来修正转速，让曲线自己收敛到这台机器真正需要的值。

## 二、新增功能

### 1. 自适应学习风扇曲线

在自动温控之上叠加一层学习修正，CPU / GPU 各自独立学习。

| 稳态判定条件 | 值 |
|---|---|
| 判稳窗口 | 15 秒 |
| 窗口内温度极差 | ≤ 1.5℃ |
| 窗口首尾温差 | ≤ 0.75℃（专门滤掉升温途中的"假稳态"） |
| 稳态需持续 | 30 秒后才允许学习 |

| 闭环动作 | 触发条件 | 幅度 |
|---|---|---|
| 加转压温 | 稳态温度 > 目标带上限 | 每次 ≤ 200 RPM，130 RPM/℃ |
| 降速降噪 | 稳态温度 < 目标带下限 | 每次 ≤ 70 RPM（降比升慢，避免抖动） |
| 试探逼近 | 稳态温度在带内 | 每 75 秒试探降 30 RPM，逼近"刚好守住带"的最低转速 |
| 硬保护 | 温度 ≥ 硬保护值 | 无视学习结果直接满速，且该样本不参与学习 |

学习结果按 **2℃ 一个分箱**（40℃ 起，38 个箱）保存，每个箱记录"该温度下压住目标带所需转速"。
输出时对相邻箱插值，并做**双向限幅**（默认 ±1200 RPM），保证学习永远不会把风扇带到离谱的转速。

三条防止"学歪"的硬约束：

- **学习值以曲线值为起点**，不以实际转速为起点 —— 否则偏移会被算进学习值里，形成"越加越高"的正反馈
- **邻箱斜率约束**：相邻已学箱最多相差 500 RPM/2℃，避免曲线长锯齿
- **邻箱派生值**：未学的邻箱按 30 RPM/2℃ 补一个派生值，只用于插值过渡，不参与置信度统计

- 不改写用户曲线，关掉开关立刻完全恢复原行为
- 学习数据单独存 `config/adaptive-fan.json`，不污染 `config.yaml`
- 界面可一键「重置学习」

### 2. 多套风扇方案（Profile）

- 标签式方案切换，即时生效；`＋新建` 从当前曲线复制、「管理」删除（至少保留 1 个）
- 旧配置自动包装成「默认」方案，曲线不丢
- 每个方案各自一套 CPU / GPU 曲线，激活方案决定实际控制用的曲线

### 3. THRM 双向联动（可选）

通过 [THRM](https://github.com/TIANLI0/THRM) 的本地命名管道（`\\.\pipe\THRM-IPC`，协议 3.0，
明文 JSON 换行帧）与飞智散热器控制中心交互：

| 本机 | THRM | 方向 |
|---|---|---|
| 自适应目标温度 | `smartControl.targetTemp` | 双向 |
| 学习倾向 cool/balanced/quiet | `learningBias` | 双向 |
| 激活方案的 CPU 曲线 | `fanCurve` | 双向 |
| 「曲线接管」开关状态 | `autoControl` | 单向（本机 → THRM） |

- 默认每 2 秒轮询一次，指纹比对防回环
- 冲突时按「冲突优先」决定谁覆盖谁
- 提供「测试连接」「推送到 THRM」「从 THRM 拉取」
- 面板显示连接状态、散热器型号、CPU/GPU 温度、散热器转速、THRM 目标与倾向

> 前提：THRM Core 正在运行，且本程序以管理员权限启动（THRM 提权后管道只放行 SYSTEM 与 Administrators）。

### 4. 曲线编辑器改造

- 温度轴扩到 30~110℃，转速轴 0~6800；默认曲线补齐全轴端点，两端不再空白
- **蓝色实线 = 基础曲线，橙色虚线 = 学习后的等效曲线**，绿色框 = 目标温度带
- 学习曲线沿整个温度轴逐度采样：未学区间沿用基础曲线，因此打开开关后这条线**始终可见**；
  与基础曲线完全重合即表示"尚未学到有效修正"，面板会给出对应提示
- 红色竖线 = 当前温度指针（2 秒刷新）
- **鼠标悬停读数**：竖线 + 两条曲线上的落点 + 卡片显示「温度 / 学习曲线 RPM / 基础曲线 RPM / 学习修正」
- 图例标注四种图元，避免"看不到线以为自己没开"
- 自适应面板：学习倾向下拉（偏散热 / 均衡 / 偏静音）+ 目标温度滑块 + 学习偏移 chips + 最大修正量 / 硬保护温度
- 文案修正：原「智能变频」开关改称「曲线接管」（它实际控制的是是否由本程序接替原厂 EC 温控），相关状态与提示一并调整

### 5. 电池充电阈值（独立「电池」页）

- 侧边栏新增「电池」页：读取并展示电量、电源/充放电状态、EC 模式与固件版本，并设置充电上下限（如 60% ~ 80%）
- 写入默认关闭：需先打开「允许写入 EC」（二次确认）才能启用/修改阈值；另有「允许高电量时写入阈值」独立开关（固件只停充、不主动放电）
- 风险控制：参数校验 `0 < 下限 < 上限 ≤ 100`、启用前检查接通电源/电量、提交前后回读校验（mailbox 结果 `0x55` / 模式 / 阈值）；写事务失败或校验不一致立即锁定通道并停止一切 EC 访问，只能人工「重置通道」，不自动重试
- 读取失败（偶发端口超时/EC 忙）不再锁定通道，下一轮轮询自动恢复；端口等待超时放宽到 600ms
- 电量显示优先采用 Windows 系统电量（与任务栏一致），EC `0x847C` 原始读数不一致时以小字标注；主页控制状态条在散热器后显示「充电 60%~80%」
- 协议与安全流程参考 [Zcodeoooo/JiaoLong16Pro-Battery-threshold](https://github.com/Zcodeoooo/JiaoLong16Pro-Battery-threshold)（宝龙达 BM5235 / MRID6 EC mailbox，KBC `0x92/0x93` 事务）；原厂 EC 功耗墙读取因本机读不到有效值已移除

## 三、改动文件清单

仅列核心文件，完整变更以 git 历史为准。

新增（主要）：

| 文件 | 作用 |
|---|---|
| `Server/Core/Controllers/AdaptiveFanCurve.cs` | 学习引擎（分箱、判稳、闭环、限幅），纯逻辑无副作用 |
| `Server/Core/Utils/AdaptiveFanStore.cs` | 学习数据落盘 / 读取 / 清除 |
| `Server/Core/Services/ThrmIpcClient.cs` | THRM 命名管道客户端（短连接、requestId 匹配、跳过事件帧） |
| `Server/Core/Controllers/ThrmLinkController.cs` | THRM 双向同步控制器 |
| `Server/Core/Services/CpuTopologyService.cs` | Windows Die / L3 拓扑探测（CPU 页按 CCD 分区） |
| `Server/Core/Controllers/StatusController.cs` | 控制状态总览（控制权、温度/转速、充电阈值、开机时长） |
| `Server/Core/Controllers/MaintenanceController.cs` | CSV 导出、备份/恢复、一键诊断 |
| `Server/Core/Controllers/BatteryController.cs` | 电池充电阈值与 EC 状态读取（独立「电池」页） |
| `Server/Core/Services/EcKbcChannel.cs` | KBC `0x92/0x93` 事务通道、地址/写入白名单与通道锁定 |
| `Client/src/pages/Battery.vue` | 「电池」页（阈值设置、写入与风险控制） |
| `Client/src/components/common/ControlStatus.vue` | 主页控制状态总览条 |

修改（主要）：

| 文件 | 改动 |
|---|---|
| `Server/Core/Controllers/AutoFanControl.cs` | 叠加学习修正、硬保护、学习采样、按激活方案取曲线、倾向映射、暴露 `GetAdaptiveState` / `ResetAdaptive` |
| `Server/Core/Models/JiaoLongConfig.cs` | 新增 `Fan.Profiles` / `ActiveProfile` / `Adaptive` / `ThrmLink` 配置段；默认曲线扩展到 30~110℃ |
| `Server/Core/Utils/ConfigSerializer.cs` | 旧配置迁移（曲线端点补全、字段兼容） |
| `Server/Interop/Bridge.cs` | 注册并释放 THRM 联动控制器 |
| `Client/src/types/config.ts` | 新增方案、学习、联动相关类型 |
| `Client/src/utils/bridge.ts` | 新增学习与 THRM 的桥接 API |
| `Client/src/composables/useFanCurveEditor.ts` | 方案管理、学习状态轮询、THRM 轮询、悬停读数、坐标轴扩展 |
| `Client/src/pages/FanCurveEditor.vue` | 预设方案栏、自适应面板、双曲线与悬停卡片、THRM 联动卡片 |

另外本分支改用四段版本号（`10.21.16.<本分支修订号>`，当前为 `10.21.16.36`），并把自动更新检查的仓库地址指向本 fork
（否则上游发版会提示升级并装上原版，把这里的功能全部覆盖掉）。

## 四、已知限制

1. **同一温度在不同负载下真实需要的转速不同**，而分箱只保存一个需求值。游戏 / 办公来回切换时学习值会漂移，这是该方法的固有限制，点「重置学习」即可。
2. **学习前 10~20 分钟看不到变化属正常**：需要 30 秒连续稳态，且每个分箱至少 2 个样本才会输出修正。
3. THRM 只有一条曲线，**只同步 CPU 曲线**；超过 5000 RPM 的点会被夹到 5000，不会反向拉高本机值。GPU 曲线留在本地。
4. **未在大量机型上验证**：本分支主要在蛟龙 16 PRO（R9 7845HX + RTX 4070 Laptop）上实测；上游原版在 7945HX + RTX 4060 上开发，本分支未在该组合复测，其他机型不保证。
5. 在「风扇控制」页点「应用设定」会停掉自动温控（锁定固定转速），学习同步暂停，需回曲线编辑器重新打开「曲线接管」。

## 五、使用步骤

1. 以**管理员身份**运行（程序清单已要求，THRM 联动与 EC 写入都依赖它）
2. 打开「风扇曲线编辑器」页，先开右上「曲线接管」总开关 —— 不开这个，曲线不生效、学习也不采样
3. 再开下方「自适应学习」开关，选择学习倾向、设定目标温度（默认 80℃）
4. 正常使用 30~60 分钟，让温度出现稳态段
5. 观察图上的橙色虚线是否逐渐偏离蓝线，面板底部显示已学箱数 / 成熟度 / 当前修正
6. 学偏了点「重置学习」，立刻回到原始曲线

## 六、发布方式（三个包）

> v77 起宿主改为 **Tauri 2（Rust）**，打包链路已整体重写：不再有 `dotnet publish`，
> 产物来自 `cargo build --release`。命令与产物见下表。

发版时执行：

```powershell
# 只打包（target/release 已是最新）
./tools/pack-release.ps1 -Installer
# 先编译 Rust 宿主再打包
./tools/pack-release.ps1 -Build -Installer
# 连带重建 Vue 前端
./tools/pack-release.ps1 -Build -Frontend -Installer
```

产物在 `dist/`：

| 包 | 内容 | 用途 |
|---|---|---|
| `JiaoLongControl-v{版本}-full.zip` | staging 全量（主程序 + WebView2Loader.dll + jlcctl + Drivers，**约 6MB**） | 首次安装、换机、跨版本升级 |
| `JiaoLongControl-v{版本}-update.zip` | 排除 `config/`、`*.pdb`、`WebView2UserData/` | 覆盖到旧版本目录，**不会动你的配置与学习数据** |
| `JiaoLongControl-v{版本}_Setup.exe` | Inno Setup 安装包（简体中文向导，**约 7MB**） | 双击安装；**也是自动更新唯一认的格式** |
| `SHA256SUMS-v{版本}.txt` | 三个产物的 SHA256 与体积 | 校验下载完整性 |

> 相比 WPF 自包含发布（约 74MB），Tauri 版体积降到约 6MB —— 单文件 Rust 可执行文件 +
> 内嵌前端资源，不再携带整套 .NET 运行时。

staging 目录（`dist/stage-tauri/`）结构：

```
JiaoLongControl.exe        主程序（Vue 前端已 embed 进 exe）
WebView2Loader.dll         WebView2 加载器（GNU 目标动态链接，必须随 exe 发布）
jlcctl.exe                 命令行工具（直接调用 jlc-hw 库）
Drivers\Blding\*           EC 内核驱动（dll + sys）
Drivers\PawnIO\*           PawnIO SMU 固件
```

约定：

- **update 包与安装包都不含 `config/`**，覆盖 / 升级安装不会覆盖 `config.yaml` 与 `adaptive-fan.json`，卸载时也不删
- 安装包语言：`tools/lang/ChineseSimplified.isl`（来自 issrc 官方仓库），单语言 → 不弹语言选择框，直接进中文向导
- 安装包文件名必须以 `_Setup.exe` 结尾 —— 这是更新器匹配 Release 附件的规则
- 编译安装包需要 Inno Setup（脚本在 `tools/installer.iss`）：

```powershell
winget install JRSoftware.InnoSetup --scope user
```

脚本会自动在 `%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe`、`Program Files`、`tools/innosetup` 里找编译器；
找不到就跳过安装包，只出两个 zip 并给出提示。也可用 `-IsccPath` 显式指定。

**发布策略（重要）**

当前构建默认是 **BETA**，只出本地包 + 推代码，**不发 GitHub Release**：

| 命令 | 作用 |
|---|---|
| `tools/pack-release.ps1 -Installer` | 只出包，不联网 |
| `tools/publish-release.ps1` | 预演：列出将上传的文件，不做任何事 |
| `tools/publish-release.ps1 -Publish` | 真正建 Release 并上传，需用户明确要求 |

不带 `-Publish` 时只打印清单，避免误发。

自动更新链路：程序启动后请求本仓库 `releases/latest` → 找到 `*_Setup.exe` 附件 → 用户确认后以
`/SILENT /SUPPRESSMSGBOXES /NORESTART` 静默运行。所以要让自动更新生效，**必须在 GitHub Release 上传这个 Setup.exe**。

## 七、版本号规则与同步上游

版本号采用四段：`<上游主>.<上游次>.<上游修订>.<本 fork 修订>`，例如 `10.21.16.1`。

| 场景 | 做法 |
|---|---|
| 本 fork 修 bug / 加小功能 | 只加第四段：`10.21.16.1` → `10.21.16.2` |
| 上游发布新版（如 `10.22.0`） | 合并上游后，前三段改为上游版本，第四段回到 `1`：`10.22.0.1` |

这样做的两个好处：

1. **本 fork 的版本号永远不会越过上游**——前三段始终是上游已经发布过的号码
2. **上游发新版时可以直接对齐**，不用猜自己该编到什么号，也不会出现"fork 版本比上游还大、看起来像抢跑"的情况

`InnoUpdater` 用 `Version.TryParse` 比较，支持四段，`10.21.16.1 > 10.21.16` 成立，
所以自动更新能正确识别"fork 的这一版比上游原版新"。

同步上游时的冲突热点（这三处改得最深，基本必冲突）：

- `Server/Core/Controllers/AutoFanControl.cs` —— 学习层插在控制循环中间
- `Server/Core/Models/JiaoLongConfig.cs` —— `Fan` 段新增了 Profiles / Adaptive / ThrmLink
- `Client/src/composables/useFanCurveEditor.ts`、`pages/FanCurveEditor.vue` —— 界面大部分重写了

同步流程（已固化为脚本，先只检查、确认后再合并）：

```powershell
# 1) 只检查上游有没有新提交（不改工作区）
powershell -ExecutionPolicy Bypass -File tools\sync-upstream.ps1

# 2) 拉取并合并上游，同时按规则把版本号对齐成「上游前三段.1」
powershell -ExecutionPolicy Bypass -File tools\sync-upstream.ps1 -Merge -AlignVersion

# 3) 编译打包验证
./tools/pack-release.ps1 -Build -Installer -DotnetRoot tools\dotnet8
```

脚本行为：

- 自动确保存在 `upstream` 远端（`https://ghfast.top/https://github.com/GaoXanSheng/JiaolongControl.git`，`windows/X86-64` 分支）
- 输出上游最新提交、上游 `AppVersion`、本 fork 版本、待合并/领先提交数
- 已与上游同步时直接退出 0；上游有新提交且未加 `-Merge` 时只提示、不改文件
- `-Merge` 要求工作区干净；有冲突会列出冲突文件并退出 2，等人工解决后再提交
- `-AlignVersion` 读取上游 `AppVersion`，把本仓库 `AppVersion` 改为 `<主>.<次>.<修订>.1`
- 上游发版后**自动更新检测**仍指向本 fork 的 Release（`JiaoLongControl-F`），不会被引导装回上游原版

## 八、致谢

- 上游作者 [GaoXanSheng](https://github.com/GaoXanSheng) 提供了完整的项目骨架、EC 访问层与前端界面
- [THRM](https://github.com/TIANLI0/THRM)（作者 TIANLI0）提供了本地 IPC 接口
- [Zcodeoooo/JiaoLong16Pro-Battery-threshold](https://github.com/Zcodeoooo/JiaoLong16Pro-Battery-threshold)
  提供了宝龙达 BM5235 / MRID6 EC mailbox 电池充电阈值协议（0x92/0x93 KBC 事务、0x8150~0x8154 mailbox、
  安全流程与只读寄存器清单）；本项目的电池充电阈值功能（独立「电池」页）基于其分析重新实现

本项目遵循 MIT 许可证，版权声明与许可声明原样保留。

## 九、v37–v65 更新摘要（相对 10.21.16.36）

- 电池页：暂停/恢复充电、充满一次、过充看门狗与阈值守护、EC 只读诊断、适配器类型、健康度估算（取本次运行满充最高读数）、电池/供电历史记录与 CSV 导出、充电功率/电流曲线
- 新增「传感器」页：CPU/GPU/内存条/硬盘/主板/EC 扩展读数、逐核传感器（SMT 线程负载合并到物理核）、后台遥测曲线与 CSV 导出（轮询仅返回最近 300 点）
- CPU 档位改为可增删改名的动态列表（旧配置自动迁移）；GPU 新增最高频率封顶
- 新增场景一键切换、电源状态联动、配置 JSON 导入导出、命令行切换（`--scene/--cpu/--fan/--power`）
- 界面栏目改为固定顺序，仅保留显示开关；固定入口（主页/常规设置/系统设置）不参与开关
- 修复：GPU 曲线截断、GPU 页取消草稿、CPU 应用校验、powercfg 死锁/超时、场景/联动误写 GPU 配置、逐核幽灵卡片、浅色主题对比度/弹窗文字、侧边栏图标居中、安装向导高 DPI 模糊、窗口白边、WebView2 冷启动慢、遥测空导出
- 移除：WMI 极速散热、Win 键/刷新率/飞行模式 OSD（本机不支持）

## 十、Rust 后端首版（Part 1–3，未接入现有界面）

位置：`JiaoLongControl/rust/`（Cargo workspace，edition 2021，GNU 目标；便携工具链在 `tools/rust`）。
本版只新增 Rust 代码，**未改动任何现有 C#/Vue 文件**，也尚未被 WPF 应用引用（接入属 Part 4）。

- `crates/jlc-hw`（库）：
  - `win.rs` 原始 FFI（kernel32/advapi32/ntdll）、注册表读取、动态库加载、管理员判断、命名互斥量、本地时间
  - `cpu.rs` 逐核使用率（`NtQuerySystemInformation` SystemProcessorPerformanceInformation + SMT 两两合并）、平均频率（`CallNtPowerInformation` ProcessorInformation）、BIOS 型号/基频
  - `sys.rs` 内存（GlobalMemoryStatusEx）、电源（GetSystemPowerStatus）、运行时间
  - `nvml.rs` 运行时加载 nvml.dll：名称/驱动/显存/占用/频率/温度/功耗/上限/风扇%/PState/节流/PCIe/最大频率 + 锁频/锁显存；`PowerManagementLimit` 不可用时回退 `EnforcedPowerLimit`
  - `ec.rs` Blding64 端口 FFI + EC 通道（0x4E/0x4F）+ KBC 0x92 读事务 + TSR6..TSR9（0x841C..0x841F）+ 白名单 KBC 写
  - `pawnio.rs` + `smu.rs` PawnIO 动态加载与 RyzenSMU 模块执行：PMTable（0xB8/0xBC）SVI3 三轨 VRM 温度（1.5s 缓存、`Global\Access_PCI` 互斥）；AM5 SMU 邮箱写指令（STAPM/FAST/SLOW/PPT/温度墙）
  - `config.rs` config.yaml 子集（Cpu/Gpu/Fan/Scenes/PowerLink/Telemetry/TempAlert，PascalCase，缺省兜底）
  - `snapshot.rs` 对齐 `SensorController.GetSnapshot` 的字段结构
  - `control.rs` GPU 封顶（NVML，0=不封顶）、GPU 锁频/显存、powercfg 最大频率/睿频、场景与电源联动应用流程（对齐 ProfileApplier，不改写 cfg.Gpu）
- `crates/jlcctl`：命令行 `snapshot | vrm | ec | lock-gpu | reset-gpu | lock-mem | reset-mem | cpu-max | turbo | cpu-profile | scene | power | smu`
- `crates/jiaolongd`：本地 TCP `127.0.0.1:48610` 换行 JSON-RPC（`{id, Success, Message, Data}`）；方法名对齐 Bridge：`System.Ping`、`Sensor.GetSnapshot`、`NvidiaGpu.LockGpuClockRange/ResetGpuClock/LockMemoryClockRange/ResetMemoryClock`、`Power.SetCPUMaxFrequency/EnableTurbo/DisableTurbo`、`Scene.Apply`、`PowerLink.Apply`、`Config.Get/Reload`、`Telemetry.GetHistory/Clear`、`TempAlert.GetState/ClearHistory`；后台线程每 2s 采样写遥测环形缓冲、温度预警（阈值+回差，内存历史）、电源状态变化触发联动、轮询 `config/cli-command.txt`（scene/cpu/fan/power）

已实测（普通权限）：`jlcctl snapshot`（CPU 12 核 24 线程、EC TSR6 温度、平均频率、逐核负载、RTX 4070 NVML 全部读数+功耗上限 128.8W、内存/电源）、`jlcctl ec`、`jiaolongd` 的 Ping/Snapshot/Telemetry/TempAlert/Config RPC。
权限限制：NVML 锁频写操作返回 code 4 Insufficient Permissions；`pawnio_open` 非管理员返回 0x80070005（VRM 真实读数需管理员验证）。

尚未移植（后续迭代）：CPU 功耗墙/温度墙（现版走固件 WMI MiInterface，不是 SMU）、风扇读写与 AutoFan 曲线接管、LHM 等价项（逐核温度、封装功耗、电压、CCD、SSD 温度）、WMI 内存条/物理硬盘/电池健康、GPU 风扇 RPM、OSD/预警落盘/CSV 导出。

### Rust 后端完善（第二轮，仍属 Part 1–3，未接入界面）

新增/补齐（仍全部在 `JiaoLongControl/rust/`，未改 C#/Vue）：

- `wmi.rs`（新）：零依赖 WMI COM 客户端（`ole32`/`oleaut32` FFI，手写虚表调用）
  - `Wmi::connect(namespace)` → `ExecQuery` → 枚举 → 按列 `IWbemClassObject::Get` 解码 VARIANT（BSTR/I4/UI4/UI8/R8/BOOL/SAFEARRAY(UI1) 等）
  - `call_mi(in_data)`：查询 `MICommonInterface` 实例取 `InstanceName` → `GetObject("MICommonInterface")` 取 `GetMethod("MiInterface")` 入参签名 → `SpawnInstance` + `Put(InData = SAFEARRAY(UI1), CimType 0x2011)` → `ExecMethod` → 读 `OutData`
  - **踩坑记录（重要）**：`IWbemServices` 虚表 `ExecQuery` = 20（中间有 PutClass/DeleteClass/CreateClassEnum/PutInstance 等 8 个类操作，按旧文档写成 14 会调到 PutInstance 直接崩）；`IWbemClassObject` 的 `Get=4, Put=5, SpawnInstance=15, GetMethod=19`；SDK 10.0.26100 头文件里 `IWbemClassObject` 没有 `Invoke`，改用 `IWbemServices::ExecMethod`（虚表 24）；`ConnectServer` 后必须 `CoSetProxyBlanket(RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE, CALL, IMPERSONATE, EOAC_NONE)`，否则本机 WMI 调用返回 `WBEM_E_ACCESS_DENIED (0x80041003)`
- `firmware.rs`（新）：`MiInterface` 固件 EC 方法（32 字节缓冲 `[1]=250读/251写, [3]=方法名`）
  - 读 CPU/GPU 风扇转速（方法 13：`[4..8]` 小端 → GPU/CPU RPM）、极速散热开关读写（方法 20）
  - 写 CPU 功耗墙：`CPUPower`（方法 23）`[4]=2 长期 / 3 短期 / 4 温度墙`，`[5]=值`
  - 无权限（非管理员）时返回带「需要管理员权限（固件 EC 方法 MICommonInterface）」前缀的错误
- `ec.rs` 扩充：
  - EC RAM 写白名单 `0x1060 | 0xC83C | 0xC83D | 0xB20`；`set_cpu_fan_byte`(0xC83C + 0xB20 bit1)、`set_gpu_fan_byte`(0xC83D + 0xB20 bit3)、`reset_fan_speed`(GPU→CPU→清 0xB20)（对齐 Blding64）
  - `charge_summary()` 读 0x83C0/0x8370/0x83A1/0x83A2（对齐 BatteryController.GetChargeSummaryCached）
- `hwinfo.rs`（新）：WMI 只读硬件信息（与现版 SensorController/BatteryController 口径一致）
  - 内存条（Win32_PhysicalMemory，SMBIOSMemoryType 映射 DDR4/DDR5…，5 分钟缓存）
  - 物理硬盘（Win32_DiskDrive，5 分钟缓存）
  - 电池健康（BatteryStaticData / BatteryFullChargedCapacity / BatteryCycleCount / BatteryStatus；5s 缓存；运行内满充容量取最高值）
- `sys.rs`：`logical_disks()`（GetLogicalDriveStringsW/GetDriveTypeW/GetDiskFreeSpaceExW/GetVolumeInformationW，对齐 DriveInfo 固定盘）
- `nvml.rs`：新增 `nvmlDeviceGetFanSpeedRPM`（动态导出，旧驱动缺失时忽略）
- `snapshot.rs`：补齐 `Fans`（EC Rpm）、`ChargeThreshold`、`MemoryModules`、`PhysicalDisks`、`BatteryHealth`、`Storage.Disks`、`Gpu.FanRpm`（优先 EC RPM，其次 NVML RPM）
- `control.rs`：
  - `apply_cpu_profile` 与现版 ProfileApplier.ApplyCpu 对齐：先写 PL1/PL2/温度墙（固件 EC 方法；失败仅告警不中断），再 powercfg 最大频率 + 睿频
  - `set_fan_speed_byte(speed)`（= 前端 RPM/100；先关极速散热，再写 GPU/CPU 风扇 + mask）、`set_fan_speed_rpm(rpm)`、`remove_fan_speed()`
- `crates/jiaolongd`：
  - 新 RPC：`CPU.SetCpuLongPower` / `CPU.SetCpuShortPower` / `CPU.SetCPUTempWall` / `CPU.GetCPUThermometer` / `CPU.GetCpuUsage` / `CPU.GetCpuFrequency`、`Fan.GetLockState` / `Fan.GetFanSpeed` / `Fan.SetFanSpeed` / `Fan.RemoveFanSpeed`、`Battery.GetHealth`、`SystemInfo.GetStorageInfo` / `SystemInfo.GetPowerStatus`
  - 温度预警历史落盘 `config/temp-alert-history.json`（含进行中事件；启动加载时把 `EndedAt==0` 的记录按 `StartedAt` 收尾；`TempAlert.ClearHistory` 写回 `[]`）
  - 遥测样本 `Soc` 填电池百分比、`CpuFan` 填 EC RPM、`GpuFan` 优先 EC/NVML RPM
- `crates/jlcctl`：新增 `fans | fan-speed <rpm> | fan-reset | power-long <w> | power-short <w> | temp-wall <c> | battery | storage`

已实测（普通权限）：`jlcctl storage`（4 个分区、2×16G DDR5 内存条、YMTC/KIOXIA 两块硬盘）、`jlcctl battery`（设计 59990 / 满充 58410 mWh / 健康 97% / 循环 18 次 / 15.4V / 在线）、`snapshot` 新增字段均可读（充电阈值 Enabled 60–80、VRM 仍因 `pawnio_open` 0x80070005 不可读）；`jiaolongd` 新 RPC 全部通过（Battery/Storage/Power/Fan.GetLockState、Fan.SetFanSpeed→RemoveFanSpeed 实测能写 EC 并交还、预警历史文件生成与清空）；`cargo build --release` 无警告（`jiaolongd.exe` 881KB、`jlcctl.exe` 763KB，共约 4.7k 行）。
权限限制（本会话无管理员）：`MICommonInterface` 查询返回 0x80041003（`fans`/`fan-speed`/`power-*`/`temp-wall` 的真机写入待管理员实测），`apply_cpu_profile` 的 PL1/PL2/温度墙只会在管理员下生效（非管理员时仅告警继续设频率/睿频）。

### Rust 后端完善（第三轮：AutoFan 曲线接管 + 自适应学习）

新增 `rust/crates/jlc-hw/src/autofan.rs`（约 1.1k 行，含 3 个单元测试），逐行移植 C# `AutoFanControl.cs` / `AdaptiveFanCurve.cs` / `AdaptiveFanStore.cs`：

- `AdaptiveFanCurve`：40~116℃ 每 2℃ 共 38 分箱学习「压住目标带所需转速」；稳态判定（15s 窗口极差 ≤1.5℃、首尾漂移 ≤0.75℃、持续 ≥30s）、带内试探降噪（惩罚次数、180s 过温回补封锁、每箱试探时间戳）、加转/降转静默期（过热 8s/20s、降温 12s、学习间隔 4s）、步长限幅（+200/-70 RPM）、斜率约束 ±500 RPM、派生邻箱（Samples=0 不计数、单调化）、`import/export bins`、`snapshot`（TargetLow/High/MaxOffset/HardLimit/Bins/LearnedBinCount/TotalSamples/LastUpdateUtc/Maturity/CurrentOffsetRpm）。
- `AutoFan`：1s 周期控制线程（可中断 sleep + stop 标志）；温度取自 EC TSR6 + NVML；尖峰限幅 ±12℃ + EMA（SmoothLevel low/medium/high → alphaUp 0.60/0.35/0.15、alphaDown 0.12/0.05/0.03）；曲线插值（`active_profile` 回退第一个）；`FanCurveMerge` 合并模式 / 非合并共享热管 0.85 联动；自适应偏移叠加与硬保护满速（68）；爬坡限速 +800/-150 RPM/s 写 EC `0xC83C/0xC83D`；学习落盘 `config/adaptive-fan.json`（`{Version:1,Cpu:[],Gpu:[]}`，临时文件改名，Stop/120s 定时，Reset 删除文件）。
- `config.rs`：`FanSection.Adaptive`（`AdaptiveFanSection` 全字段默认值对齐 C#）+ `Config::active_fan_profile()`。
- `win.rs`：`WinSystemTime`、`FileTimeToLocalFileTime/FileTimeToSystemTime`、`format_local_datetime(unix_ms) -> "yyyy-MM-dd HH:mm:ss"`（LastUpdateUtc 用本地时间）。
- `jiaolongd`：`Inner.autofan: Arc<AutoFan>`；新增 RPC `AutoFan.Start / Stop / IsRunning / GetAdaptiveState / ResetAdaptive`；Start 成功清 `fan_locked`（对齐 `FanController.ClearManualLock`）；控制循环通过闭包读 `state.cfg`（实时配置），RPC 中先克隆 `Arc<AutoFan>` / `cfg` 再放锁，避免与线程回读配置互锁。
- `jlcctl`：新增 `adaptive-state`（打印学习快照）、`autofan [seconds]`（测试：运行控制循环 N 秒打印每拍 CPU/GPU 施加字节与转速，结束后 `remove_fan_speed` 交还 EC）。

已验证：
- `cargo test -p jlc-hw --lib autofan` 3/3 通过（曲线插值、稳态过热学习产生正偏移并计入箱/派生箱样本 0、导入导出与插值/不外推）。
- 实机（普通权限）：`JLC_CONFIG=tmpcfg jlcctl autofan 4` 正常施加 CPU/GPU 1500 RPM（57℃/35℃ 曲线段），停止后交还 EC；`adaptive-fan.json` 生成 `{"Version":1,"Cpu":[],"Gpu":[]}`。
- `jiaolongd` RPC 全通过：IsRunning→false；GetAdaptiveState（Enabled/MaxOffset 1200/CPU 70-80/GPU 66-76/HardLimit 99）；SetFanSpeed→Locked true；Start→Locked false、重复 Start 返回运行中、2.6s 后 IsRunning true；Stop/ResetAdaptive（删除落盘）；RemoveFanSpeed 收尾。
- `cargo build --release` 无警告：`jiaolongd.exe` 941KB、`jlcctl.exe` 852KB；Rust 合计 6342 行（15 个 .rs）。未 commit 未推送。

### Rust 后端完善（第四轮：核心能力全量移植 + 性能极限优化）

**配置安全**
- `config.rs`：`Config` 加 `#[serde(flatten)] extra: serde_yaml::Value`，未建模节（Version/App/Battery/Smu/Osd/ThrmLink/Keyboard 等）原样保留并回写；`Config::normalize()` 对齐 C# NormalizeCpuProfiles/NormalizeScenes；`active_fan_profile_ref()` 借用零克隆。
- 单测：真实安装配置加载→序列化→重解析，全部 12 个顶层节保留（7 项 config 单测全过）。

**补全的控制/服务能力（RPC 与现版 Bridge 控制器同名）**
- 固件 EC 方法泛化：`firmware.rs` 支持任意方法号读写（`get_bytes/set_bytes/get_byte/set_byte` + 全部 MethodName 常量）、`get_fan_speeds` 1s 缓存（含失败缓存）；小控制器：PerformanceMode.Get/Set、GPU.Get/Set（旧 GPU 模式）、Keyboard.GetColor/SetColor/GetMode/SetMode/GetLightBrightness/SetLightBrightness、LogoLight.Get/Set、KeyboardGradient.Start/Stop/IsRunning（HSV 渐变循环 + 快照恢复）。
- CPU：GetCpuInfo / GetPhysicalCoreCount / GetCoreTopology（Zen4 双 CCD 等分）/ GetCpuVoltage（如实返回不可用）/ GetCpuPower（不可用）。
- NvidiaGpu：GetGpuName/DriverVersion/DriverDate(WMI)/MemoryTotal/BusWidth/Utilization/MemoryUtilization/CoreClock/MemoryClock/Temperature/FanSpeed（固件 RPM → NVML%→RPM，含 NVML 不支持时的明确报错）/Power/CoreClockRange/MemoryClockRange/LockGpuClock/LockMemoryClock（下限模式）；曲线调校 4 个接口返回未移植说明。
- ConfigCtrl.GetConfig/SetConfig（对象或 JSON 字符串，规范化+落盘+/缓存失效）/ExportConfig（写 exports/*.json）/ImportConfig(path)；SystemInfo.GetSystemOverview/OpenUrl（ShellExecuteW）；Status.GetStatus；AutoStart.Enable/Disable/IsEnabled（schtasks ONLOGON + --boot + HIGHEST + 10s 延迟）；Maintenance.ExportCsv（UTF-8 BOM，8MB 上限）/CreateBackup/ListBackups/RestoreBackup（tar.exe zip，仅备份 config.yaml+adaptive-fan.json，白名单解压，保留 12 份）/RunDiagnostics。
- Battery.GetStatus：读 EC 22 个只读寄存器（0x847C/0x8460/0x83C0/0x8370/0x83A0~A2/0x8150/8152/8153/8154/0x8394/8395/0x837C/837D/0x83C1/0x8410~13）输出前端口径全字段（含固件版本、AcType、AllowWrite 等，取自 flatten 的 Battery 节）。
- RyzenSmu：完整移植按家族（AM5 / FP7+FP8 / FP7+FP8 Strix / FP6）选择邮箱地址与指令；STAPM/FAST/SLOW/PPT/时间、VRM/EDC 电流（MP1/RSMU）、温度墙、PBO Scalar、OC/Per-Core OC/OC Volt/开关、Curve Optimizer（全核/每核含负偏移编码与各家族指令序）、GetSmuTelemetry/GetVrmTelemetry/SendRaw；家族识别解析注册表 Identifier（AMD 家族/型号十进制）+ 品牌串兜底。
- 明确未移植（依赖 UI/外设/非本机可测）：Osd.*、ThrmLink.*、Update.*、Battery 写入状态机与功率/电池历史、NVAPI 曲线调校、LHM 专属 CPU 电压/封装功耗/逐核温度。

**性能优化**
- Release：opt-level=3 + lto=fat + codegen-units=1 + panic=abort + strip（产物体积 1.4MB/1.0MB）。
- jiaolongd：`Arc<Config>` 写时复制（免每次深拷贝）、`RwLock<Inner>`、后台 1s 构建快照并缓存预序列化 JSON（TTL 1.5s）、`cached_snapshot` 单飞锁；`Sensor.GetSnapshot` 热路径直接拼预序列化 JSON 免除 Value 中转；AutoFan 回调零克隆（`Arc<Config>` 借用曲线/自适应节）。
- 硬件层缓存/复用：WMI 按线程复用会话（thread_local `with_session`，避免反复 CoInitialize/ConnectServer/CoSetProxyBlanket）；EC TSR 1.2s 缓存；固件风扇 1s 缓存；VRM 1.5s；电池 5s；CPU identity OnceLock；NVML read_gpu 实测 0.13~0.17ms。
- **EC 驱动 FFI 踩坑（关键）**：`JiaoLongDriver64.dll` 的 `GetBLDPortVal` 实际按 DWORD 写回（C# 声明 `ref byte` 靠栈填充侥幸不崩），Rust 给 1 字节栈变量会踩坏相邻变量/返回 String → release 下随机 `0xC0000007E`/`0xC0000005`/错误信息乱码。修复：8 字节缓冲接收 + 用 `global_asm!` 包装 `jlc_safe_call3` 保存/恢复全部非易失 GPR、XMM6-15、flags 并按 Win64 约定调用；读取前若 OBF=1 先读空数据口清残留。加 `ec_kbc_probe` 硬件测试（`#[ignore]`，手动 `--ignored` 运行）。
- 实测（release，当前机）：
  - `jlcctl bench 100`：snapshot.build 0.80ms/次（缓存热）、serialize 0.037ms（3405B）、EC 单次 KBC 读 4.37ms、NVML read_gpu 0.17ms。
  - daemon e2e：Sensor.GetSnapshot 平均 0.20ms/次（300 次），Ping 0.15ms/次；空闲 CPU 0.39%（单核）、WorkingSet 40MB / Private 25MB、5 线程。
  - 稳定性：release `jlcctl ec` 30 次 + `snapshot` 40 次全部成功，无崩溃、无 -1。


### v75：前端接入 Rust 后端 + 极致性能（Part 4）

**接入方式（双后端，自动回退）**
- 新增 `Server/Core/Services/RustDaemonClient.cs`：后台线程拉起随包的 `jiaolongd.exe --port 48610 --no-alerts --on-demand`（Job Object `KILL_ON_JOB_CLOSE` 保证主程序退出/崩溃即回收）；持久 TCP 连接池（`NoDelay`，池化并发）；启动不阻塞窗口（`TryStart` ~5ms 返回，首个 RPC 自动等待 daemon 就绪）；退出先 `AutoFan.Stop` + `Fan.RemoveFanSpeed` 交还 EC，再 `System.Shutdown`。
- `Bridge.cs`：`RpcInvoke(method, paramsJson)` 经 WebView2 hostObjects 暴露；传输失败返回 `__JLC_RUST_DOWN__` 标记，`EnterFallbackMode` 恢复 C# 后台服务/CLI 轮询；Rust 接管时停用 C# `PowerLinkService` 防止双写硬件。
- `Client/src/utils/bridge.ts`：`raw` Proxy 拦截，`RUST_ROUTES` 表把已移植方法经 `RpcInvoke` 路由到 Rust；未收录方法保持原 C# 控制器；首次失败自动永久回退 C#（调用方零改动）。
- **配置双写同步**：C# 写盘后同步 `Config.Reload` 到 Rust；Rust 落盘（场景/电源联动/CLI）后 C# 1s 巡检检测磁盘变化 → 重载 → 用 C# 序列化回写恢复注释/格式 → `config-changed` 通知前端；`Config.GetConfig` 前先同步磁盘；Rust 保存配置修复了 `Fan.CpuFanCurve/GpuFanCurve/ThrmLink/AutoSwitch` 丢失（flatten 保留原值，并加单测）。
- **结果补齐**：Rust snapshot 抛给前端前由 `RustSnapshotEnricher` 合并后台采样的 LHM 字段（CPU 电压/封装功耗/TctlTdie/CCD/逐核温度/扩展传感器/电池阈值；LHM 采样仅在前端 3s 内有请求时以 1s 节流运行，不阻塞 UI 线程）；`Status.GetStatus` 合并 AppVersion、电池状态机、THRM 状态。遥测与温度预警继续由 C# 负责（OSD 弹窗/LHM 数据完整），Rust 用 `--no-alerts --on-demand` 在窗口隐藏/托盘时零后台轮询（仅首次预热 + 有前端请求后 4s 内刷新）。
- **开机策略**：新增 `System.SelfStart`（Rust daemon 按配置执行 AutoFan/CPU/GPU 频率锁定/SMU BootApplyItems/Curve Optimizer/键盘渐变），C# `SelfStart` 在 Rust 模式下改走 RPC，仅 NVAPI GPU 高级偏移由 C# 应用。Rust CLI 切 CPU 档位补上落盘。
- 未改前端页面代码；未移植模块继续留在 C# 自动回退：`Osd.*`、`ThrmLink.*`、`Update.*`、`Battery` 写入状态机、NVAPI 曲线、`ConfigCtrl` 文件对话框、`AutoStart`、`CPU.GetCpuPower/Voltage`、`PerformanceMode.Set`/`Keyboard.SetLightBrightness`（需触发 C# OSD）。
- **打包**：`JiaoLongControl.csproj` 以 `None Update + Link + CopyToPublishDirectory` 将 `rust/target/release/jiaolongd.exe` 复制到发布根目录（安装包/更新包自动携带）。版本 `10.21.16.75`。

**实测（release，当前机，普通权限）**
- `RustDaemonClient` 测试：`TryStart` 5ms；首 RPC 自动等 daemon；串行 100×`Sensor.GetSnapshot` 平均 0.095ms；4 线程并发 100×Ping 平均 0.083ms；Dispose 后端口关闭。
- daemon RPC（原始 TCP + TCP_NODELAY）：`Sensor.GetSnapshot` 中位 0.17~0.185ms（p95 0.23~0.27ms）；`Ping` 0.11ms；`--on-demand` 闲置 4.5s 后首次快照 0.43ms（按需构建），热缓存 0.185ms；`System.Ping/Status` Version 返回配置中的 `10.21.16.75`。
- `cargo test --workspace --release`：8 passed / 1 ignored（EC 硬件测试）。
- `dotnet publish` + `pack-release.ps1 -Installer` 通过：`dist/JiaoLongControl-v10.21.16.75_Setup.exe`（57.02MB）、full.zip（74.57MB）、update.zip（74.36MB）；zip 内含根目录 `jiaolongd.exe`。


### v76：100% RPC 覆盖（Rust 后端全模块）+ 极致性能

**新增 Rust 模块（`repo/JiaoLongControl/rust/crates/jlc-hw/src/`）**
- `nvcurve.rs`：NVAPI `ClkVfPoints` 曲线调校完整移植（capabilities/status/SetGpuOffsets/ResetGpuCurve；ReadRaw 掩码/偏移、控表/状态表、Pstates20 显存偏移、核心读回校验与失败回滚、能力缓存）。
- `thrm.rs`：THRM Core 命名管道客户端（异步重叠 I/O 连接/读写超时、JSON 帧协议）+ 双向联动状态机（目标温/学习倾向/曲线同步、指纹防回环、PreferredSource、AutoControl、轮询遥测、启动自动开启）。
- `battery.rs`：BM5235/MRID6 EC mailbox 阈值状态机全量移植（ReadSnapshot/校验/GuardStart/CheckMailbox/FinishCommand/WaitNormal/PrepareNativeState/EnableCore/DisableCore/Pause/Resume/ChargeToFullOnce/Cancel；通道 poison/ResetChannel）；充电功率 3s WMI 采样、电池历史 60s 落盘（2000 点）、20s 守护/充满一次检查、诊断寄存器、健康度（WMI）。
- `update.rs`：WinHTTP 直连（无第三方 TLS）并行探测 GitHub REST API + Atom 及其镜像（4 路并行、超时 4.5s）、AppVersion 比较（四段 + .A/.B）、后台分块下载进度、约 1MB 校验、cmd 延迟启动安装包（CREATE_BREAKAWAY_FROM_JOB）+ `update-pending` 让宿主退出。
- `cpupower.rs`：PawnIO `AMDFamily17.bin` 读 MSR 0xC0010299/0xC001029B 计算 CPU 封装功耗；SVI3 遥测电压（+0x04）写入快照 Voltage/Vcore/SocVoltage；RyzenSmu.GetSmuTelemetry 与 CPU.GetCpuPower/Voltage 不再为 0。
- `osd.rs`：CoreAudio COM（MMDeviceEnumerator/IAudioEndpointVolume 原始虚表）音量/静音读写；锁键（GetKeyState/keybd_event + Fn/Touchpad 固件）；HID_EVENT20 WMI 事件订阅（`wmi::watch_events` ExecNotificationQuery 槽 22）最近 30 条；ShowTest/SetVolume/SetMute 经 `osd-command.json` 通知宿主 WPF OSD 浮层。
- `config.rs`/`FanSection`：THRM 配置读写保留原 YAML；`Battery` 配置从 extra 读取。
- 配置文件另存/打开对话框：comdlg32 `GetSaveFileNameW/GetOpenFileNameW`（`extras.rs`），ConfigCtrl.ExportConfig/ImportConfig 全走 Rust。
- WMI 新增 `watch_events` 事件订阅。

**daemon（`jiaolongd`）**
- 新 RPC：Battery.*（全部 13 个）、ThrmLink.*（10 个）、Update.*（4 个）、Osd.*（10 个）、NvidiaGpu 曲线 4 个、AutoStart.*、ConfigCtrl.*、Maintenance.RestoreBackup、Telemetry.*、TempAlert.*（含 ExportCsv）、RingSmu 等；`bridge.ts` RUST_ROUTES 143 条，覆盖全部 128 个 raw 调用（0 遗漏）。
- 后台循环：1s —— 快照/遥测（150 点）/温度预警（新告警写 `temp-alert-osd.json`）；电池节拍（功率 3s/守护 20s/历史 60s）；THRM 轮询（PollIntervalMs）。
- Status.GetStatus 增加 THRM 实时状态与 ChargeFullOnce；TempAlert.ExportCsv 导出到 exports。
- CPU.GetCpuPower/Voltage 读取 Rust 快照（MSR/SVI3），不再依赖 LHM；`--on-demand` 仍在窗口隐藏时零快照轮询。

**宿主（C#/TS）配合**
- `RustDaemonClient` Job Object 增加 `BREAKAWAY_OK`（更新器 cmd 可脱离 Job 存活）。
- `Bridge`：Rust 接管时停用 C# 遥测、温度预警、电池定时器、电源联动；1s 巡检处理 `update-pending`（退出宿主）、`osd-command.json`、`temp-alert-osd.json`（宿主 WPF OSD 浮层显示）；`App.xaml.cs` Rust 模式下跳过 C# THRM 启动。
- `RustSnapshotEnricher`：MergeStatus 仅合并版本号，不再用 C# 电池/THRM 旧状态覆盖；Merge 不拿 LHM 的 0 值覆盖 Rust MSR/SVI3 读数。
- `bridge.ts`：Osd.* / Battery.* / ThrmLink.* / Update.* / ConfigCtrl.* / Photo / Maintenance.RestoreBackup / NVAPI 曲线 / PerformanceMode.Set / Keyboard.SetLightBrightness 全部路由到 Rust。
- 版本 `10.21.16.76`。未 commit/未推送。

**实测（release，普通权限）**
- `cargo test --workspace --release`：8 passed / 1 ignored；`dotnet publish` + `pack-release.ps1 -Installer` 成功，**v10.21.16.76**：Setup 57.09 MB、full 74.68 MB、update 74.47 MB；zip 内 `jiaolongd.exe` 与构建产物 SHA-256 一致。
- RPC 实测：Update.Check 1.45s（4 路并行，检测到 GitHub 最新 v10.21.16.65，返回 HasUpdate=false）；Battery.GetStatus/Diagnostics ~98ms（EC 实读），GetPowerHistory/History 0.1ms；ThrmLink 探测 0.1–0.2ms（无设备）；Osd.GetVolume/SetVolume/SetMute 2–8ms（CoreAudio 实测：30→35→恢复30，静音切换正常）；Osd.GetLockStates/GetRecentEvents 正常（HID_EVENT20 通道 active）；NVIDIA RTX 4070 Laptop 曲线能力 Supported=true、Status 读到 CoreOffset=100MHz/BaseMem=8001MHz/OperatingPoint；NVAPI 写入/Reset 未执行（避免改用户当前超频）。
- 未验证（普通权限）：Battery.Enable/Disable/Pause/Resume/FullOnce（需 AllowWrite+管理员），固件风扇/PowerLimit 写入，VRM/CPU MSR（PawnIO 需管理员），THRM 真机管道，Update.Install 完整下载-重启安装链路。

**仍属宿主 UI 层（非硬件/数据逻辑）**
- WPF OSD 浮层绘制与全局键盘钩子/媒体会话提示（OsdController UI 部分；Rust 负责音量/锁键/事件后端并经 `osd-command.json` 联动）；LHM 详细传感器（逐核温度/CCD/TctlTdie/扩展传感器）由 `RustSnapshotEnricher` 继续补齐。

### v77：宿主迁移到 Tauri 2（Rust 宿主）—— 体积 74MB → 6MB，内存 222MB → 59MB

**为什么换宿主**

WPF 自包含发布要带整套 .NET 运行时（74MB），常驻内存 222MB。硬件控制逻辑已经全部在 Rust 里，
再让 WPF 当宿主等于白背一个运行时。本版把宿主换成 **Tauri 2（ wry / WebView2）**，
Vue 前端与 `config.yaml` 格式完全不变。

**架构**

```
JiaoLongControl.exe (Tauri 2, 单文件)
├── 进程内 daemon (jiaolongd)   ← 零 TCP、零额外进程
├── Vue 3 前端 (embed 进 exe, custom-protocol)
├── 托盘 / 主窗口 / OSD 浮层 ( wry 原生)
└── RPC 桥: 前端 __TAURI_INTERNALS__.invoke('rpc', {method, params})
```

- **进程内 daemon**：`jiaolongd` 改成 lib+bin，宿主用 `start_in_process()` 直接调用，
  不再有独立 `jiaolongd.exe` 进程。仍保留可选 TCP 监听（127.0.0.1:48610）供 `jlcctl` 用。
- **回调替代轮询**：`set_config_changed_hook` / `set_alert_osd_hook` /
  `set_command_hook` / `set_hotkey_hook` —— daemon → 前端的推送走宿主注入的 JS 回调，
  不再靠 1s 轮询配置文件。
- **前端桥**：`Client/src/utils/bridge.ts` 的 `raw` Proxy 全部经 `invokeRust` →
  Tauri command `rpc`，`RUST_ROUTES` 覆盖全部 129 个前端方法；已核对 daemon dispatch
  148 个键，**0 遗漏**。
- **OSD**：`Client/public/osd.html` 自包含透明浮层，音量键 / 锁键事件由 Rust 侧
  CoreAudio COM + HID_EVENT20 提供。

**补齐的 Windows 能力**

| 能力 | 实现 |
|---|---|
| 内核驱动服务加载 / 卸载 | `jlc-hw/src/driver.rs`：advapi32 FFI 直接实现 `OpenSCManager`/`CreateService`/`StartService`/`ControlService`/`DeleteService`，等价 C# `DriverLoader.cs`；`Ec::open()` 先 `ensure_loaded()` 再 `InitializeBldring`；退出时 `shutdown_cleanup()` 停服务 + 删服务，释放 `.sys` 锁（否则升级覆盖报"拒绝访问"） |
| 配置路径 | `JLC_CONFIG` → `C:/Program Files\JiaoLongControl\config\config.yaml` → exe 同目录 `config/config.yaml` → `./config.yaml`，与 WPF 版 `AppContext.BaseDirectory/config` 对齐 |
| GPU 高级偏移开机应用 | 从「主程序应用」下沉到 daemon 内部直接调 `nvcurve::set_gpu_offsets` |
| 单实例 | `tauri-plugin-single-instance`：Windows 上用命名 Mutex + 隐藏事件窗口 + `WM_COPYDATA` 把第二实例参数转发给首实例，首实例 `unminimize/show/set_focus` 恢复窗口 |
| 窗口动作 | 最小化/最大化/关闭用 Tauri 原生 API；拖拽/缩放取 `GA_ROOT` 顶层 HWND 后发 `WM_NCLBUTTONDOWN` |

**构建链路（踩坑记录）**

- **链接器**：MinGW 自带 `ld.exe` 依赖外部 `dlltool` 生成 import lib，且部分环境下
  产物在 pre-main 阶段崩溃（`0xC0000005`）。改用 Rust 自带 `rust-lld`
  （`rust/.cargo/config.toml`：`linker = "rust-lld.exe"` + `rustflags = ["-C", "linker-flavor=ld.lld"]`）。
  注意 `linker-flavor` **不是 cargo 合法键**，写进 `[target.*]` 会报
  `expected a table, but found a string`，只能通过 `rustflags` 传给 rustc。
- **windres**：`tauri-winres` 需要 `windres` 编译 `.rc`（程序清单 / 图标 / 版本信息）。
  用 NDK 的 `llvm-windres` / `llvm-dlltool` 做 shim 放在 `tools/llvm-dlltool/`。
- **windres 预处理**：`llvm-windres` 需要 `clang` 当预处理器，从 Android NDK 里探测
  （`ANDROID_NDK_HOME` → SDK 的 `ndk/` 目录取最高版本）。
- **正式版 / 测试版清单**：`app.manifest`（`requireAdministrator` + `PerMonitorV2`）与
  `app-test.manifest`（`asInvoker`），由 `JLC_TEST_NOADMIN=1` 环境变量切换
  （`build.rs` 读 `cargo:rerun-if-env-changed`）。
- 一键构建脚本：`tools/build-tauri.ps1`（自动探测 cargo / shim / NDK clang）。

**版本号单一来源**

`JiaoLongControl.csproj` 的 `AppVersion`（现 `10.21.16.77`）是唯一版本来源：
`build.rs` 读 csproj → `cargo:rustc-env=JLC_VERSION` → `env!("JLC_VERSION")` 注入 exe。
Rust 侧不再单独维护常量，避免打包脚本与运行时版本不一致（更新检查会比对版本号）。

**打包链路重写**

- `tools/pack-release.ps1`：不再走 `dotnet publish`，改为组装 staging 目录
  （exe + `WebView2Loader.dll` + `jlcctl.exe` + `Drivers/**`）→ full/update zip → Inno Setup。
- `tools/installer.iss`：`PublishDir` 改指 staging 目录；图标改用 Tauri 的 `icons/icon.ico`。
- `tools/publish-release.ps1`：不变，仍读 csproj `AppVersion` 定 tag。
- 修掉更新器一处 bug：Atom feed 路径拼出的安装包名是 `JiaoLongControl-{tag}-Setup.exe`，
  而实际附件名是 `JiaoLongControl-{tag}_Setup.exe`（下划线），导致镜像链路 404。已统一。

**实测（release，R9 7845HX + RTX 4070 Laptop）**

| 指标 | WPF 版 | Tauri 2 版 |
|---|---|---|
| 安装包体积 | 59.9 MB | **7.22 MB** |
| full.zip 体积 | 78.3 MB | **5.8 MB** |
| 宿主常驻 WorkingSet | 222 MB（+ daemon 20MB 独立进程） | **59 MB**（私有约 29MB） |
| 进程数 | 2（宿主 + daemon） | **1** |
| `Sensor.GetSnapshot` | — | 平均 1.22ms / p50 1.1ms / p95 1.6ms（300 次） |

- 单实例唤起验证：第二实例退出码 0，首实例日志出现 `second instance args=[...]` /
  `show_main on main thread done visible=Ok(true)`，且 `IsWindowVisible=1`、
  `GetForegroundWindow == 主窗口`。
- 音量键 OSD 渲染验证通过。
- `cargo build --release -p jiaolong-desktop` 干净通过（仅剩未使用 import 警告，已清）。

### v78：宿主改为 iced 0.14 原生界面（去掉 WebView）

Tauri 2 版在部分机器上主窗口白屏（webview 起不来、无 renderer 进程），
且 WebView2 本身带来 ~59MB 常驻内存和一套无法完全掌控的浏览器进程树。
本版把整个宿主换成 **iced 0.14**（纯 Rust 原生 GUI），彻底去掉 WebView / JS 运行时。

**架构**

```
JiaoLongControl.exe（单文件，4.8 MB）
├── 进程内 daemon（jiaolongd::start_in_process）   ← 零 TCP、零额外进程
├── iced 0.14 界面（tiny-skia 软件光栅，无 GPU 驱动依赖）
└── 主线程 STA + daemon RPC 走 iced tokio 工作线程
```

- **线程模型**（踩坑点）：iced/winit 要求主线程是 STA（`OleInitialize`），
  而 daemon 的 WMI/COM 需要 MTA（`CoInitializeEx` 会返回 `RPC_E_CHANGED_MODE` 让 winit panic）。
  解决：daemon 在工作线程启动；所有 RPC 通过 `Task::perform` 扔到 tokio 线程执行，
  主线程只做数据拷贝与绘制，绝不碰 COM。
- **渲染器**：`tiny-skia` 空闲内存低（WS 56MB / 私有 36MB）但整窗软件光栅滚动每帧 60~80ms 明显卡顿；
  最终改回硬件加速 `wgpu`（`["canvas","tokio","wgpu","crisp","web-colors","image-without-codecs"]`）：
  空闲 CPU 0.031s/5s，滚动几乎零 CPU 占用，动画/滚动 60fps 顺滑；代价是 WS 225MB / 私有 357MB。
- **图表**：`iced::widget::canvas` 自绘 Sparkline（面积填充 + 折线 + 末点高亮），
  历史环形缓冲 120 点，1s 采样一次；几何按数据哈希缓存（`canvas::Cache`），滚动时复用路径。
- **自绘窗口**：`decorations = false`，标题栏拖拽走 `window::drag`，最小化/最大化/关闭走原生命令。
- **配置**：复用 `jlc-hw::config::config_path()`；首次启动自动写默认配置（与 WPF 版同源）。

**文件**

- 新增 `rust/crates/jiaolong-ice/`（`main.rs` / `app.rs` / `ui.rs` / `view.rs` / `chart.rs` / `rpc.rs` / `jcfg.rs` / `views/*.rs`）
- `ui.rs`：统一设计系统（渐变强调色、圆角卡片 / 胶囊标签 / 渐变开关与滑条 / 自定义细滚动条 / 悬停态）
- `view.rs`：自定义标题栏（原版图标 + 窗口按钮）、原版图标侧边栏、页面切换过渡（淡入 + 上移 12px，16ms AnimTick）、Toast 浮动提示、模态遮罩
- `icons.rs` + `assets/*.bin`：原版 PNG 图标（导航 12 页 + 性能模式 3 个 + OSD 7 个 + 应用图标）预着色 RGBA，`OnceLock` 缓存 `image::Handle`
- `osdwin.rs`：原生 Win32 分层窗口 OSD（GDI+ 圆角胶囊绘制、出入场动画、透明度/缩放/位置），支持音量（可拖动滑条/点静音）、键盘背光（可点档位）、媒体（上一曲/播放暂停/下一曲）、锁键/Fn/触摸板/性能模式（附遥测）/温度预警；全局键盘钩子 + WMI HID 事件 + EC 轮询
- `host.rs`：托盘图标与右键菜单（实时读数、性能模式、风扇方案切换、显示界面、开源地址、退出）、关闭到托盘、单实例互斥（CLI 投递不弹窗）、`--boot` 启动最小化、命令行 `--scene/--cpu/--fan/--power`、休眠恢复重放开机策略
- `views/`：12 个页面（主页 / 传感器 / 中央处理器 / 图形处理器 / Ryzen SMU / 电池 / 风扇 / 风扇曲线 / 键盘 / OSD / 常规设置 / 系统设置）
  - `views/trend.rs` + `chart::TrendChart`：实时运行趋势（温度/风扇转速/功耗 多序列、左温度右转速双轴、1~30 分钟时间窗、悬停竖向游标+读数、CSV 导出），挂在主页与风扇页
  - `views/fancurve.rs`：风扇曲线编辑器叠加自适应学习等效曲线（橙色虚线）、目标温度带、当前温度竖线、主要修正点；自适应卡片对齐原版（目标温度/学习倾向/平滑等级/尖峰过滤/成熟度/学习状态）
  - `views/cpu.rs`：补充核心分布（CCD0/CCD1 磁贴）；`jlc-hw` 快照补充逐核当前频率与最大核心频率（CallNtPowerInformation）
- `rust/crates/jiaolong-ice/build.rs`：版本号取自 csproj 的 `AppVersion` → `JLC_VERSION`；
  嵌入 `requireAdministrator` + `PerMonitorV2` 清单（`app.manifest` / `app-test.manifest`）。
- `tools/build-ice.ps1`（原 build-tauri.ps1 改名并去掉前端步骤）
- `tools/pack-release.ps1` / `installer.iss`：不再打包 `WebView2Loader.dll`，staging 目录为 `dist/stage-ice`
- 旧 Tauri 宿主移入 `rust/legacy/tauri-host/`（workspace `exclude`），仅作归档
- `rust/Cargo.toml`：移除 `patched tauri-utils` 与 `jiaolong-desktop` 成员

**性能优化**

- 次要 RPC（PerformanceMode.Get / GPU.Get / Fan.GetLockState / AutoFan.IsRunning）改为每 2 秒查询一次
- 各页面 extras 按 tick 取模分页节流，不再每秒全量拉取
- 页面切换过渡仅在 `trans_t < 1.0` 期间订阅 16ms 动画，结束即停
- 移除按钮/开关/进度条等大面积渐变填充，仅保留细滑条轨道渐变；图表几何缓存
- 最终切换 wgpu 硬件渲染彻底解决滚动卡顿（空闲 CPU 0.031s/5s）

**实测（release，R9 7845HX + RTX 4070 Laptop）**

| 指标 | WPF 版 | Tauri 2 版 | iced 版 |
|---|---|---|---|
| 主程序体积 | 74 MB（自包含） | 9.1 MB | **10.15 MB（wgpu）** |
| 常驻 WorkingSet | 222 MB | 59 MB | **~225 MB** |
| 私有提交内存 | — | 29 MB | **~357 MB** |
| 空闲 CPU（5s 均值，主页） | — | — | **0.031 s / 5 s ≈ 0.6%（单核）** |
| 滚动 CPU | — | — | **≈0（GPU 合成，60fps）** |

**宿主能力（对齐原 WPF 宿主）**

- 关闭按钮隐藏到托盘（后台风扇曲线/OSD/温度预警/电源联动继续运行），退出走托盘菜单
- 单实例：再次启动仅唤起已有窗口；命令行切换只投递命令不弹窗
- 开机自启（计划任务 `--boot`，`App.BootMinimized` 时隐藏启动）
- 窗口尺寸记忆（`App.WindowWidth/WindowHeight`）；EXE 资源/窗口/标题栏使用原版图标
- 命令行 `--scene/--cpu/--fan/--power` 由 daemon 后台消费 `cli-command.txt`

**已知限制**

- 非管理员运行时 EC/风扇读数为 0 或 -1（正式版清单已要求管理员，属正常）。
- 纯 Rust daemon 未移植 LHM：逐核温度 / Tctl·Tdie / CCD 温度 / Tctl 等字段为空（界面显示 "—"），扩展硬件传感器组较少。

---

## v10.21.16.78 更新（UI 细节 / 交互补全，20:10）

- **风扇曲线页恢复拖拽编辑**：新增 `src/curve.rs`（iced canvas 交互画布）：
  左键拖拽节点同时改温度/转速（与相邻点至少 1°C 间隔，转速步进 10 RPM，范围 30~110°C / 0~6800 RPM）；
  双击空白处按坐标添加节点；右键节点删除（至少保留 2 点）；悬停显示参考线与 tooltip（基础曲线 / 学习曲线 / 学习修正）。
  画布带完整坐标轴（30~110°C、0~6800 RPM 刻度与网格）、图例（基础/学习/目标带/当前温度）。
  删除原两列滑条列表；`App` 新增 `Msg::FcMove{idx,temp,speed}`、`Msg::FcInsert{temp,speed}`，`FcAdd` 改为在最大间隙插入中点。
- **键盘 RGB 页按原版还原**：两栏布局（左：预览键盘 52 键 + 快捷预设 6 色卡 + 渐变开关 + RGB 彩色滑条/亮度 Level + 操作栏；右：当前配色色板/十六进制/RGB · 使用说明）。
  `ui.rs` 新增 `slider_color` 按通道着色（红/绿/蓝）；预设卡片带发光色点与选中描边。
- **CPU 页 CO 单位修正**：`核心电压偏移 (CO All)` + 单位「级」改为原版 `核心电压偏移 (CO)`，无单位（值 -50~50），并补充说明文字。
- **所有历史小图补坐标轴**：
  `chart::Sparkline` 支持 `.axes(unit, color)`：左侧 3 个数值刻度（顶/中/底 + 单位）、底部「-120s / 现在」；主页、CPU 使用率/温度历史、GPU 监控、风扇实时、SMU 遥测全部启用。
  `chart::XYChart` 支持 `.with_axes(x_unit, y_unit, color)` + `.seconds_ago()`：四边刻度/网格/轴标题；电池充电功率曲线（mm:ss 相对时间轴）、遥测 CPU/GPU 温度、电池历史电量图启用。
- **消除「莫名其妙的空位」**：`views::cols2` 两列流式布局（列内卡片紧密堆叠，不再按行等高留空）。
  应用于：主页（左：场景/逐核/场景管理；右：系统信息/存储）、电池（左：状态/健康度；右：阈值/功率，诊断全宽）、CPU（左：调节/历史；右：信息/核心分布）、GPU（左：信息/输出模式；右：设置选项卡）、SMU（四卡两列均衡）、传感器、常规设置、系统设置、OSD。
  `ui::kv` 值文本支持自动换行并右对齐，修复长名称（CPU/GPU 型号等）被截断。
- **其它**：系统设置「关于」渲染器文案更新为 wgpu；GitHub 链接按钮文案缩短为「GitHub 仓库」避免半宽溢出。
- 产物：`dist/JiaoLongControl-v10.21.16.78_{full,update}.zip`（5.07MB）、`dist/JiaoLongControl-v10.21.16.78_Setup.exe`（6.05MB），主程序 10.8MB。

---

## v10.21.16.79 更新（品牌修正 + 全局 UI 精修，20:45）

- **去掉显示名里的 -F**：窗口标题 / 托盘 / 加载页 / 关于页 / 安装向导 `MyAppName` 全部改为 `JiaoLong Control`（仓库 URL 保留 `JiaoLongControl-F`）；安装/卸载时迁移并清理旧的 `JiaoLong Control-F.lnk`（开始菜单 + 桌面）。
- **应用图标重制**：`assets/app_icon.rgba` 从 64×64 改为 icon.ico 的 256×256 并加圆角透明蒙版，`window::icon::from_rgba(256,256)` 与 `icons::app_icon` 同步升级，任务栏/标题栏小尺寸更清晰。
- **设计系统升级**（`ui.rs` / `view.rs`）：
  - 新深/浅配色：窗口/内容/侧栏使用极淡纵向渐变，卡片圆角 16 + 纵向渐变 + 柔光阴影。
  - 标题栏 44px：圆角图标 + 半粗标题 + 版本胶囊徽章 + 细分隔线；窗口按钮圆角 hover，标题栏空白区双击可最大化。
  - 侧边栏：分组标签（监控 / 硬件与调校 / 系统）、选中项渐变底 + 左侧渐变指示条 + 辉光、统一图标尺寸/间距；折叠模式显示分隔线。
  - 按钮：主按钮渐变 + 辉光阴影，次按钮/危险/警告 hover 改为同色系增亮（修复 hover 时文字与底色同色不可见）；分段胶囊激活态渐变白字；性能模式大按钮激活态渐变卡片。
  - 开关/滑条/进度条/徽章/输入框/下拉全部统一圆角、粗细与强调色；`section_title` 统一为强调竖条 + 半粗标题；`page_title` 27px 粗体。
  - 字体：自定义字重统一显式指定 `Microsoft YaHei UI`，修复按钮/胶囊中拉丁字母回退成乱码方块的问题。
- **Bug 修复**：传感器读数无效（-1）统一显示 `—`（首页 CPU/GPU 温度与风扇、传感器预警磁贴、CPU/GPU/风扇/SMU 信息、趋势图读数），不再出现 `-1°C / -1 RPM / -1%`。
- 构建：debug/release 通过；1320 宽全页截图核对全部 12 页深色 + 主页/系统设置/风扇曲线浅色主题；产物 `dist/JiaoLongControl-v10.21.16.79_Setup.exe`（6.18MB）与 `-full.zip`/`-update.zip`（5.24MB）。

---

## v10.21.16.79 安装向导精修（21:05）

- `tools/make-installer-assets.py`：
  - 图标源改为 iced 的 `icons/icon.ico`，从 csproj 读取版本号。
  - 左侧竖幅重绘：深蓝底 + 紫/蓝辉光、圆角图标 + 细描边、`JiaoLong / Control`（去掉 -F）、中文标语「硬件调校 · 散热控制」、`Ryzen SMU · EC · RGB`、版本胶囊 `v10.21.16.79`、品牌分隔线与 `YFantasyXX`。
  - 新增圆角矩形抗锯齿绘制（`round_rect`），支持中文 GDI 掩码（Microsoft YaHei UI）。
- `tools/installer.iss`：
  - `WizardStyle=modern dark`（Inno 6.5 深色向导）+ `WizardSizePercent=110` + `WizardImageBackColor=$000F0806`，与深蓝品牌图统一。
  - 新增 `AppComments` / `AppCopyright`、底部 `BeveledLabel`（JiaoLong Control · 本地硬件调校 · 无 WebView / 无遥测）。
  - 重写 [Messages]：窗口标题、欢迎页要点列表、准备页、安装中/完成页、卸载确认（说明保留 config 数据）。
- 产物：`dist/JiaoLongControl-v10.21.16.79_Setup.exe`（6.38 MB），full/update zip 不变（5.24 MB）。

---

## v10.21.16.80 更新（纯 Rust 化 + 隐藏暂停轮询 + 细节 UI，21:25）

- **纯 Rust 工程收口**：
  - 新增 `JiaoLongControl/VERSION`（唯一版本号来源，当前 10.21.16.80）；`build.rs` / `pack-release.ps1` / `publish-release.ps1` / `make-installer-assets.py` 全部改读 VERSION；`sync-upstream.ps1` 仍从上游 csproj 取上游版本，对齐时写 VERSION 前三段 + `.1`。
  - WPF/Vue 源码移入 `legacy-wpf/` 归档（Client/Server/Desktop/csproj/app.manifest + README 说明），删除 node_modules/bin/obj；当前构建链不再引用任何 C#/Vue 文件。
  - README 开发章节改为纯 Rust 说明（iced + 进程内 daemon + jlc-hw + jlcctl）。
- **性能优化**：窗口关闭到托盘或 `--boot` 隐藏启动时 `App.hidden = true`，`subscription` 不再订阅 1s 定时器、`Tick` 直接返回；窗口重新获得焦点（`window::Event::Focused`）自动恢复轮询。隐藏期间 UI 零唤醒（后台 daemon 的 OSD/风扇控制不受影响）。
- **UI**：
  - 主页新增顶部状态条：标题 + 性能模式 / 风扇控制 / CPU·GPU 温度 三个状态胶囊（≥85°C 变警告色）。
  - 所有 `h1` 卡片标题统一为与 `section_title` 相同的强调竖条 + 半粗样式。
  - 新增全局快捷键：`Ctrl+1..9` 切换前 9 个页面、`Ctrl+0` / `Ctrl+,` 打开系统设置、`Esc` 关闭模态弹窗。
- 产物：`dist/JiaoLongControl-v10.21.16.80_{full,update}.zip`（5.25MB）、`dist/JiaoLongControl-v10.21.16.80_Setup.exe`（6.38MB），主程序 11.09MB。

---

## v10.21.16.81 更新（UI 配色/布局精修 + 双 Agent 对抗性审计与加固，19:40）

- **配色/视觉**：
  - 深色重定：页面 `#070A12`、卡片 `#171F30 → #101624`、边框 `rgba(148,163,184,.16)`、次级文字 `#AEBBCC`、轴标签 `#808FA6`、强调色渐变改为紫→靛蓝 `#8B5CF6 → #6366F1`；浅色同步提高轴标签/正文对比。
  - 分段胶囊激活态由高饱和渐变改为「强调色淡底 + 强调描边 + 文字」，降低全屏紫色噪声；仅主按钮/开关/激活竖条保留渐变。
  - `desc` 全局自动换行；卡片阴影/边界加强，解决深色下卡片下半截与背景融在一起的问题。
- **布局修复**：
  - 通用 `slider_row/slider_row_fmt` 滑条 `Fill` 并缩短标签/数值列，修复 CPU/GPU 页滑条只有几十像素、右侧大片空白；末档正确映射到 max（非整步长不再够不到上限）。
  - SMU 分核 Curve Optimizer / Per Core OC 改为每核一行，窄窗下滑条可用；SMU 项“应用”发送 clamp 后数值。
  - 设置页电源联动下拉改为上下两行，修复 1120 宽右列裁切；更新条目日期按字符截取，修复多字节 panic。
  - 键盘页重排：预览 + 当前方案并排、预设通栏、左「通道+操作」/右「渐变+说明」，两列高度平衡。
  - 电池充电曲线时间窗胶囊独立成行；CPU 配置标题栏合并 改名/删除/新建，CPU 拓扑磁贴改单行 `C00..C11`。
- **对抗性审计（2 个并发只读 Agent + 运行时 RPC 攻击脚本）已修复**：
  - RPC 路径限制：`ConfigCtrl.ExportConfig/ImportConfig` 显式 path 仅允许 `exports` 目录纯文件名；导入先做 2MB metadata 预检。
  - SMU/CPU/风扇写入范围校验（拒绝 NaN/Inf 越界）：CPU PL1/PL2 1~255W、温度墙 50~110℃、最大频率 0~6000MHz；风扇档位 0~68；STAPM/Fast/Slow/PPT 0~200W；时间 0~3600s；电流 0~300000mA；温度墙 40~115℃；PBO 1~10；OC 电压 0~1550mV；Curve Optimizer -50~50；逐核索引 0~31；逐核 OC 0~1000MHz。
  - TCP RPC 单行读取上限 1MB（防无换行大流 OOM）；GUI 关闭到托盘保存窗口尺寸改为后台异步（不再阻塞 UI 主线程）。
  - OSD：`Gfx` 补 `Drop` 释放 GDI+ 位图/Graphics；`SelectObject` 恢复旧位图后再删 DIB（修复每帧句柄泄漏）；`load_cfg` 加 400ms TTL 缓存（原 70ms 轮询+键盘钩子每次全量取配置）。
  - 趋势图「导出 CSV」改为点击时后台生成（不再每帧拼接 1800 行 CSV）。
  - 弹窗遮罩 `opaque` 阻止点击穿透；文本输入框自动聚焦 + 回车确认；`Done` 失败复位 `installing`；托盘消息缓冲 8 字节对齐、互斥体创建失败不阻止启动。
  - `thrm.rs` 超时 `CancelIoEx` 后用 `GetOverlappedResult(...,TRUE)` 排空，修复栈上 OVERLAPPED/缓冲区 UAF；`update.rs percent_decode` 改字节十六进制解析（修 UTF-8 切片 panic，含单测）；`config.rs` 保存改 tmp+`.bak`+rename 原子写；`nvcurve.rs` 偏移范围校验（raw_min>raw_max 不再 panic）与 core=0 清理旧 V/F delta；渐变灯线程异常退出后 `stop` 仍恢复原灯效。
  - 运行时攻击脚本实测 14 项 RPC（越界 SMU/CPU/风扇写入、外部路径导入导出、2MB 无换行流、正常快照）全部通过；`cargo test -p jlc-hw --lib` 9 passed / 1 ignored。
- **未处理/残留（需后续）**：内嵌 127.0.0.1 RPC 仍无鉴权（本地低权进程可调用）；`ConfigCtrl.SetConfig` 可直接写高危字段绕过 UI 二次确认；update 包未做 SHA256 校验；LHM 专属传感器（逐核温度/Tctl/CCD）仍未移植。
- 产物：`dist/JiaoLongControl-v10.21.16.81_{full,update}.zip`（5.26MB）、`dist/JiaoLongControl-v10.21.16.81_Setup.exe`（6.38MB），主程序 11.10MB。

## v10.21.16.82 更新（UI 最终打磨，19:52，取代上文 81 的 UI 细节）

- 品牌标题栏：`JiaoLong Control` 名称恢复纯色 13px，右侧版本药丸改用 `accent` 描边/淡紫底，不再是灰扑扑的普通胶囊。
- 侧栏选中项：由整条紫色填充改为「左 3px 渐变指示条 + 6% 强调色淡底 + 半粗白字 + 细描边」，避免侧栏大块发紫。
- 分段胶囊：激活态改为「强调色 16%→9% 渐变 + 强调描边」，与输入文字/边框层次统一；hover 态更明显。
- 主页状态胶囊：`CPU / GPU` 值在窄窗（1120）换行两行挤压，改为单指标 `CPU` 温度；卡片标题右侧型号胶囊字号放大到 10.5。
- 分割线：标题栏/侧栏分隔线改为 28% 可见度，卡片边界与侧栏分区更清晰。
- 版本：`VERSION` → 10.21.16.82；release 主程序 11.10MB，安装包 6.38MB（向导侧幅版本同步 82），full/update zip 5.26MB。

## v10.21.16.82 补充：并发审计摘要

- 由两个只读子 Agent 分别对 `jlc-hw/jiaolongd/jlcctl` 与 `jiaolong-ice` 做对抗审计（共 38 条问题/风险），本轮已修复其中 20+ 项（见 v10.21.16.81 清单），并通过运行时 RPC 攻击脚本与 `cargo test -p jlc-hw --lib`（9 passed / 1 ignored）复核。
- 未闭环（明确记录）：本地 127.0.0.1 RPC 无鉴权、SetConfig 高危字段二次确认、更新包 SHA256 校验、LHM 专属传感器、`App::Boot` 空配置保护、趋势图 hover 独立图层缓存。

### v10.21.16.81 UI 细节最终状态（与 v82 合并）
- 胶囊激活底 16%→9% 强调色 + 62% 描边；侧栏选中项 5.5%/2.5% 强调淡底 + 3px 渐变竖条；版本药丸：强调 14% 底 + 45% 描边 + 半粗文字；输入框 bg `mix(panel_hi,panel,0.35)`；滚动条 idle `mix(panel_hi,bg,0.10)`、hover 强调 60%；标题栏/侧栏分隔线 `mix(border,text,0.22)`。
- 主页 header 第三胶囊改为单指标「CPU 温度」避免 1120 宽度换行；`hot` 仅按 CPU 判定。

### v10.21.16.82 审计修复清单（补充记录，便于后续回归）

| 模块 | 文件 | 修复内容 |
|---|---|---|
| RPC 安全 | jiaolongd/src/lib.rs | 显式导入/导出路径仅允许 exports 目录；导入前 2MB metadata 预检；单行 1MB 上限防 OOM |
| 写入范围 | jiaolongd/src/lib.rs | CPU 功耗/温度墙/最大频率、风扇档位、SMU 全部参数（功耗/时间/电流/温度/PBO/OC/CO/逐核索引）范围校验，拒绝 NaN/Inf |
| 关闭保存 | jiaolong-ice/app.rs | 关闭到托盘改为后台任务写窗口尺寸，不再阻塞主线程 |
| OSD | osdwin.rs | Gfx 实现 Drop 释放 GDI+ 对象；SelectObject 恢复旧位图；load_cfg 400ms TTL 缓存 |
| 趋势导出 | jiaolong-ice/app.rs / views/trend.rs | Msg::TrendExport 点击时才构建 CSV 并后台导出 |
| 弹窗/输入 | view.rs / ui.rs / app.rs | opaque 防穿透；输入框自动聚焦 + 回车提交；Esc 关闭 |
| 更新状态 | app.rs | 安装失败 Done 时复位 installing/update_progress |
| 托盘/单实例 | host.rs | 消息缓冲 8 字节对齐；CreateMutex 失败不阻止启动 |
| THRM | thrm.rs | CancelIoEx 后 GetOverlappedResult 等待排空，修复栈 UAF |
| 更新解析 | update.rs | percent_decode 改字节解析（+单元测试）； | 
| 配置 | config.rs | tmp + .bak + rename 原子写入 |
| NV 曲线 | nvcurve.rs | 范围异常回退默认；core=0 清理旧 V/F delta |
| 渐变灯 | extras.rs | 异常退出后 stop 仍恢复快照；exports_dir() 公开 |

---

## v10.21.16.83 更新（剩余项全部收口：RPC 鉴权 / 更新 SHA256 / 状态护栏 / 传感器补齐 / 性能，20:05）

- **并发 3 Agent 实施**（fix-security / fix-sensors / fix-ui-perf），主线程整合并实测。
- **本地 TCP RPC 鉴权**：daemon 启动用 BCryptGenRandom 生成 32 hex token，写入 `%LOCALAPPDATA%\JiaoLongControl\rpc-<port>.token`（回退配置目录）；TCP 请求必须带顶层 `"token"`，常量时间比对，错误 `未授权：缺少或错误的 RPC token`，同连接 3 次失败断开。GUI 进程内 `rpc_json` 不受影响；`jlcctl` 直调库不受影响。
- **高危配置护栏**：TCP 来源（`trusted=false`，含 ImportConfig）若 `Battery.AllowWrite` false→true 拒绝（要求 `Battery.Enable` 确认流程）；GUI 进程内 trusted 路径正常保存。
- **更新包 SHA256**：`ReleaseInfo` 读 GitHub asset `digest`（sha256:）或 `SHA256SUMS-v{ver}.txt`（64KB/6s 超时），仅允许本仓库 release 域名；`download_and_run` 流式纯 Rust SHA-256 校验，失败删除文件并复位状态；下载上限 256MB；发布脚本上传 `SHA256SUMS-v{ver}.txt` 并按 digest/hash 比较附件。
- **硬件传感器**：`hardware_sensors` 改为真实数据组装（CPU Package 温度/功耗、GPU Core 温度/负载/时钟/功耗/风扇、EC TSR6..9、VRM VDD/SoC/MISC 温度与电压）；`TctlTdie` 对齐 EC TSR6；不伪造逐核温度/CCD/MaxVid（保持 0/—，只读接口不可得）。
- **前端状态/性能**：
  - Boot 配置失败不覆盖旧 cfg、不置 cfg_loaded；首启失败保持加载页并每 2s 自动重试（loading 页显示错误状态/重试文案与 toast）。
  - 保存失败恢复 `cfg_dirty` 自动重试（同错误 toast 去重）；THRM 开关失败回滚；SceneApply 保存失败不再静默；安装进度安装期间全局拉取并带 active 观察防误判；Done 失败复位。
  - 趋势图拆静态/悬停双层 canvas 缓存，序列改 `Arc<Vec<f32>>` 零拷贝切片，hover 不再清空静态曲线缓存。
  - 电池历史 CSV 点击时懒生成；曲线编辑器 CursorLeft 提交最终值，`FcMove/FcInsert` 带目标曲线；自适应有效曲线每页只算一次；浅色主题橙字改深橙 #B45309。
  - 隐藏态 1.5s 低频 `HiddenProbe` 兜底：托盘显示但未聚焦也能恢复轮询。
- **后端稳健性**：AutoFan Start/Stop 串行化修复并发竞态；NVML / CPUPower PawnIO 初始化失败 30s 退避重试；WMI 释放遗漏与对象路径引号转义修复；Battery 状态错误路径不再等锁；传感器逐核行窄窗裁切修复；滑条标签自动换行。
- **测试**：`cargo test -p jlc-hw --lib` 12 passed / 1 ignored；`cargo test -p jiaolongd --lib` 3 passed；运行时 RPC 攻击脚本（无 token/错 token/3 次断开/AllowWrite 提权/越界 SMU/CPU/风扇/路径越界/正常导出快照）全部 PASS；1320/1120 截图核对主机/传感器/风扇/趋势页。
- **产物**：`dist/JiaoLongControl-v10.21.16.83_{full,update}.zip`（5.27MB）、`dist/JiaoLongControl-v10.21.16.83_Setup.exe`（6.40MB），主程序 11.13MB。
- **剩余平台限制**：逐核温度 / CCD1·2 温度 / MaxVid / SSD·内存温度无只读接口，保持 `—`；本地同用户进程仍可读 token（同用户信任边界）。

---

## v10.21.16.84 更新（补齐剩余 4 个温度模块的安全只读接口，20:45）

- **新增 `jlc-hw/src/therm.rs`**：全部只读、固定地址/寄存器/常量、无外部输入；不做任何硬件写入。
  - **CCD1/CCD2 温度**：PawnIO `AMDFamily17.bin` `ioctl_read_smn` 只读 SMN `0x0005_9B08`（Model 0x61 Raphael/Dragon Range、0x44 Granite Ridge）或 `0x0005_9954`（其余 Zen），步进 `0x4`；解码 `(raw & 0xFFF)*0.125 - 305`，要求 bit11 有效位、结果 1..125°C（对齐 LHM `Amd17Cpu` / k10temp）。
  - **MaxVid**：逐逻辑处理器只读 MSR `0xC001_0293`（HW P-State Status）`CurCpuVid[21:14]`，`V = 1.550 - 0.00625*VID` 取全核最大（对齐旧版 LHM `Core #N VID` 聚合）；`SetThreadAffinityMask` 切换后必定恢复原掩码（无法切换时仅读当前核，不错改亲和性）。仅 `ReadMsr`，不写 MSR。
  - **逐核温度**：Zen4 无真实逐核温度传感器；`core_temperature()` 按核心所属 CCD 取对应 Tdie 代理（12 核 = 前 6 核 CCD0 / 后 6 核 CCD1，仅一个 CCD 有效时全核取 CCD0），与 `extras::core_topology` 分组口径一致；`MaxCoreTemp` 取各核代理最大值。不伪造独立数值。
  - **SSD 温度**：`IOCTL_STORAGE_QUERY_PROPERTY(StorageDeviceTemperatureProperty=52)` 只读句柄（`dwDesiredAccess=0`、共享读写删），解析 `STORAGE_TEMPERATURE_DATA_DESCRIPTOR` 复合温度 + 警告/临界上限，`StorageDeviceProperty` 取型号/固件；普通权限可用，非管理员已实测两块 NVMe。
  - **DDR5 内存条温度**：新增随包模块 `Drivers/PawnIO/SmbusPIIX4.bin`（PawnIO 模块，与现有 PawnIO.LICENSE.txt 同许可），`ioctl_piix4_port_sel(0/1)` + `ioctl_smbus_xfer` 只读扫描 SMBus 0x50..0x57：校 SPD Hub `0x00/0x01=0x51/0x18`、`0x05` bit1 支持测温、`0x1A==0` 测温使能、`0x0B & 7 == 0` 当前页为 0（不写 MR11 切页，页非 0 直接跳过），读字寄存器 `0x31`，解码 `0.0625°C` 步进 + bit12 符号位；打开失败 30s 退避，发现列表缓存，读失败下次重扫。
  - 缓存：CPU 1.5s、存储 2s；PawnIO 复用 `cpupower.rs` 的 `AMDFamily17.bin` 句柄与锁（新增 `read_msr_raw/read_smn_raw`）。
- **快照接线（`snapshot.rs`）**：`Ccd1Temp/Ccd2Temp/MaxVid/CoreSensors[].Temperature/MaxCoreTemp` 全部填真实只读值（PawnIO 不可用/无权限时仍为 0 → 前端 `—`）；`hardware_sensors` 追加 `Storage`（Composite/Warning/Critical Temperature，名称含型号/固件）与 `Memory`（`DIMM @0x50` 等，DIMM Temperature）分组。
- **前端**：传感器页 `hw_sensors_card` 按 Type 显示单位（°C/W/V/MHz/RPM/%/x），不再显示 `xx.xx Temperature`；`Vcore / Max VID` 任一为 0 时显示 `—`。
- **顺带修复**：`smu::detect_family` 之前按 Identifier 里所有数字取前两位（`AMD64 Family 25 Model 97` 会误读成 64/25），改为按 `Family`/`Model` 标签后数字解析；本机 7845HX 判定不变（仍 `AM5_V1`）。
- **CLI**：`jlcctl temps` 输出 CCD1/2、MaxVid、SSD（型号/温度/上限）、DDR5 DIMM 温度，便于管理员态实测。
- **测试**：`cargo test -p jlc-hw --lib` 17 passed / 1 ignored（新增 CCD 解码、DDR5 温度解码（含负温）、VID 换算、逐核代理拓扑、Identifier 解析单测）；`cargo check --workspace` 通过；普通权限实测 `jlcctl temps`：SSD 两块 NVMe 读到真实温度与告警上限，CCD/MaxVid 因非管理员无法打开 PawnIO 按设计为 0（不 panic）。
- **待管理员实测**：CCD 寄存器 / 逐核 MSR VID / SMBus SPD5118 三条 PawnIO 路径需管理员（应用本身 `requireAdministrator`，正常运行即具备；`jlcctl temps` 需管理员终端）。
- **产物**：`dist/JiaoLongControl-v10.21.16.84_Setup.exe`（6.41MB）、`full/update.zip`（5.3MB）、`SHA256SUMS-v10.21.16.84.txt`。

---

## v10.21.16.85 更新（THRM 状态自洽 + 曲线节点精确编辑 + UI 动画体系，01:05）

- **THRM 双向联动卡片状态自洽（修「未检测到设备」与开关自相矛盾）**
  - 根因：设置页从未拉取 THRM 状态 —— `fetch_tick` 里 `Page::Settings` 分支是空的，`fetch_page_initial` 只抓 `AutoStart/Backups`，`thrm_present` 恒为 false，卡片永远显示「未检测到设备」；同时 `daemon` 侧 `tick()` 只在联动已 `started` 时刷新 `device_present/connected`，未启用时更不会更新。
  - 修复：`fetch_page_initial` 进页首刷 `ThrmLink.GetState` + `ThrmLink.DetectDevice`；`fetch_tick` 在设置页低频刷新（2s 拉状态、6s 拉探测），风扇曲线页 6s 拉一次探测；`ExtraKind::ThrmState` 同步 `DevicePresent/DeviceName`。
  - 卡片文案分支：设备徽标 `已检测到 {name}` / `未检测到设备`；服务态 `服务运行中/服务未运行`；连接态 `已连接/未连接`；联动开关文案 `联动已关闭` / `已开启 · 等待设备` / `联动已启用` / `已启用 · 未连接`；`已开启联动但未检测到设备` 时追加提示条「接入后会自动开始同步」。
  - 实测：管理员态 daemon 实测 `DevicePresent=true / Connected=true / Running=true / DeviceName=BS3PRO`；非管理员进程无法访问 THRM 命名管道，探测返回「未检测到 THRM Core」，卡片正确显示「已开启 · 等待设备」。
- **风扇曲线节点精确数值编辑（恢复被移除的参数编辑能力）**
  - 画布左键命中节点 → `Msg::FcNodeSel(Some(idx))`，选中节点常驻外光环（r=14 半透明 + r=10.5 粗描边 + 更大实心点），静态层缓存 hash 加入 `selected` 保证选中变化即刷新；单击/双击空白取消选中，双击绘图区仍为添加节点，右键删除。
  - 画布下方新增节点参数栏：未选中时一行提示；选中后显示 `节点 #N` 徽标 + `当前 X°C · Y RPM` + 温度/转速输入框 + `−/＋` 步进（温度 ±1°C、转速 ±100 RPM）+ `应用` / `删除节点` 按钮 + 生效方式与限制说明（30–110°C / 0–6800 RPM、相邻节点至少间隔 1°C）。
  - 数值写入走 `fc_set_point()`：范围钳制 + 与相邻节点保持 ≥1°C 间距，命中即置脏并同步合并模式下的 GPU 曲线；输入框用独立 `Id`（`fc-temp-edit`/`fc-rpm-edit`）与 `on_submit(FcParamApply)`，不与弹窗输入框冲突。
- **UI 动画体系（新增 `anim.rs` 动画时钟）**
  - 自建 `Msg::AnimTick`（真实 dt 推进，`iced::time::every(16ms)` 仅在 `App::animating()` 为真时订阅 → 动画结束自动退订、隐藏到托盘期间零唤醒）。
  - 侧边栏展开/收起：指数缓出（τ=50ms，约 240ms 走完 99%，残差 ≤0.4% 吸附），宽度 78↔236 连续插值，导航文字固定宽 + 裁剪淡入 + 7px 滑入，图标前导偏移插值，分组标签高度 13↔23 过渡，折叠箭头改 canvas 自绘双折线按 `π(1-s)` 旋转（中途不换字形）。
  - 页面切换 0.22s 淡入 + 上移；弹窗 0.16s 遮罩淡入 + 卡片上滑（新增 `Pal::with_alpha` 使强调色渐变/按钮高光同步淡入）；Toast 入场 0.18s 上滑淡入、退场 0.16s 上移淡出；加载页旋转彗星弧 + 呼吸脉冲。
- **测试**：`cargo check -p jiaolong-ice` 通过（仅 jlc-hw/jiaolongd 既有 warning）；实机截图核对设置页 THRM 卡片、风扇曲线页节点参数栏（节点 #1 / 30°C / 1500 RPM）、侧边栏展开动画逐帧（宽度连续过渡、文字淡入淡出）。
- **产物**：`dist/JiaoLongControl-v10.21.16.85_Setup.exe`（6.42MB）、`full/update.zip`（5.31MB）、`SHA256SUMS-v10.21.16.85.txt`；主程序 11,184,128 B（清单 `requireAdministrator`）。

---

## v10.21.16.86 更新（EC 优先取数 + EC 只读扫描 / 三个未接 EC 方法）

- **EC 优先取数**：所有能从 EC 拿到的传感器一律以 EC 为第一来源，非 EC 仅作后备/补充。
  - CPU 封装温度：`EC TSR6` → 新增后备 `EC CPUThermometer`（固件 EC 方法 22，`firmware::get_cpu_thermometer`，1s 缓存），`TemperatureSource` 分别记 `EC` / `EC (CPUThermometer)`；`TctlTdie` 代理与自动风扇控制（`autofan::control_tick`）同步采用该优先级。
  - 风扇转速 / GPU 风扇 RPM / GPU 温度风扇读数：保持 EC 方法 `CPUGPUFanSpeed(13)` 优先（GPU 风扇 RPM 已 EC 优先于 NVML）。
  - 电池阈值/充电状态：保持 EC mailbox `0x8150..0x8154` + `0x83C0/0x8370/0x83A0..0x83A2/0x847C/0x8460` 直读。
  - 快照新增 `Cpu.EcCpuThermometer` 字段；传感器页 CPU 明细新增「EC 温度计 (方法 22)」，扩展传感器 EC 组追加 `EC CPUThermometer`。
- **三个此前只定义未接入的 EC 方法**（`jlc-hw/src/firmware.rs`）：
  - `CPUThermometer = 22` → `get_cpu_thermometer()`，已接入快照 + 自动风扇后备温度源。
  - `MaxFanSpeed = 21` → `get_max_fan_speed_raw()`，固件返回布局未文档化，原样输出 OutData 十六进制供诊断。
  - `RgbKeyboardStatus = 10` → `get_keyboard_status()`。
- **EC 只读扫描（诊断）**：
  - `ec::scan_temps_block()` 只读扫描 `0x8410..=0x841F`（固件版本 `0x8410..13` → 未文档化 `0x8414..0x841B` → TSR6..9 `0x841C..1F`），单地址失败不中断；`0x8414..0x841B` 中 1..150 的值标为「疑似温度（TSR 候选）」。
  - 新 RPC `Maintenance.EcScan`：返回 Block（地址/值/角色/是否疑似温度）+ 方法探测（`CpuThermometer`、`Tsr6..9`、`MaxFanSpeedRaw`、`KeyboardStatus`、`SystemPerMode`、风扇 RPM），纯只读、不写任何寄存器。
  - 系统设置页新增「EC 只读扫描」卡片：`扫描 EC（只读）` 按钮 → 地址表 + 方法探测结果。
  - `jlcctl ec-scan` 同功能命令行入口。
- **测试**：`cargo check` 全工作区通过（仅既有 jlc-hw/jiaolongd warning）；`cargo test -p jlc-hw --lib` 17 passed / 1 ignored；新增字段与 RPC 的实机读数需管理员运行（非管理员返回明确错误，不 panic）。
- **产物**：`dist/JiaoLongControl-v10.21.16.86_{full,update}.zip`、`dist/JiaoLongControl-v10.21.16.86_Setup.exe`、`SHA256SUMS-v10.21.16.86.txt`。

---

## v10.21.16.87 更新（实机 EC 扫描结论落地：TSR2–TSR5 并入取数 + 诊断修正）

依据 v86「EC 只读扫描」实机结果（固件 00.23.00.00；0x8417=0、0x8418..0x841B=45/32/31/31 四路有效温度；TSR6..9=53/39/35/0；CPUThermometer(22)=53 与 TSR6 完全一致；MaxFanSpeed(21) 负载全 0；RgbKeyboardStatus(10)=0；SystemPerMode(8)=1=性能模式）：

- **低段 TSR 并入 EC 取数**：`0x8418..0x841B` 按 `0x8417=TSR1`、`0x841C=TSR6` 的连续布局判定为 **TSR2..TSR5**。
  - `jlc-hw/src/ec.rs`：新增 `TSR_AUX_BASE=0x8418` 与 `tsr_aux_temps()`（只读、1.2s 缓存，失败返回 -1）。
  - `jlc-hw/src/snapshot.rs`：`CpuSnapshot` 新增 `EcTsr2..EcTsr5`；EmbeddedController 扩展组补 `EC TSR2..TSR5`（原只有 TSR6..9 + CPUThermometer）。
  - 前端：`Snap.ec_tsr_aux`，传感器页 CPU 明细新增「EC TSR2/3/4/5（低段）」行；`Maintenance.EcScan` 返回 `Tsr2..Tsr5`。
- **诊断修正**：
  - `get_max_fan_speed_raw()` 改为只返回 OutData 负载 `[4..]`（之前把 MI 协议头 `00 80 00 15` 当数据输出，误导成「有返回」；实测负载全 0 → MaxFanSpeed 单字节无入参时不返回数据，仅保留诊断）。
  - `Maintenance.EcScan` 角色表细化：`0x8414–0x8416` 保留、`0x8417`=TSR1（本机未接）、`0x8418–0x841B`=TSR2..TSR5（实测有效温度）。
  - 设置页 EC 扫描说明与探测行同步补 TSR2/3/4/5。
- **结论**：CPUThermometer 与 TSR6 同值 → 方法 22 是 TSR6 的等效后备（保留作 kbc 读失败时的降级），不是独立第二测量点；RgbKeyboardStatus(10)=0 可能是「键盘背光关闭/无状态」，待与键盘页状态对照。
- **测试**：`cargo check` 四 crate 通过（仅既有 warning）；`cargo test -p jlc-hw --lib` 17 passed / 1 ignored。
- **产物**：`dist/JiaoLongControl-v10.21.16.87_{full,update}.zip`、`dist/JiaoLongControl-v10.21.16.87_Setup.exe`、`SHA256SUMS-v10.21.16.87.txt`。

---

## v10.21.16.88 更新（PL1 黑框修复 + 曲线撤销/复制 + 实时运行点 + 托盘读数 + 场景钩子 + GPU 校验收紧 + EC 宽扫 + 界面缩放 + 诊断复制 + UI 打磨）

- **修复应用 CPU PL1 时闪命令行**：`jlc-hw/src/control.rs` 的 `run_powercfg` 补 `CREATE_NO_WINDOW`（此前每次调用 powercfg 都弹控制台窗口）。
- **曲线编辑（#4）**：撤销/重做栈（上限 40 步，连续拖动 800ms 内归并一步）覆盖拖动 / 插入 / 添加 / 删除 / 参数栏应用 / 步进 / 恢复默认 / 粘贴；节点复制粘贴（Ctrl+C / Ctrl+V，同温度冲突自动找最近空位）；快捷键 Ctrl+Z 撤销、Ctrl+Y 或 Ctrl+Shift+Z 重做；参数栏上方按钮栏（撤销/重做/复制/粘贴，带禁用态）。
- **TSR2..TSR5 用起来（#5）**：性能模式 OSD 遥测附加 EC TSR2–TSR5（`Osd.ShowEcTemps`，默认开，OSD 页可关）；托盘悬停提示显示 EC 四路温度；传感器页「EC TSR2/3/4/5（低段）」。
- **C 曲线实时运行点**：画布叠加当前实际转速落点（发光环点 + 虚线 + 胶囊标签「运行点 53°C · 1173 RPM」，贴近边界自动翻转）/图例「运行点」。
- **D 托盘悬停实时读数**：托盘 `sz_tip` 每 2 秒更新为 CPU/GPU 温度功耗、双风扇 RPM、EC TSR2–TSR5（2s 定时器 + NIM_MODIFY）。
- **B 场景钩子命令**：`SceneProfile.OnActivateCommand`（≤500 字符、单行）场景激活后经系统命令行解释器隐藏窗口后台执行，失败不影响场景应用；首页场景管理加输入框。
- **F GPU 调校预设与验证**：高级超频增加 5 档预设（省电/默认/轻度/均衡/激进）；应用后 45 秒回读驱动偏移做校验，不一致或读取失败自动回滚默认并提示；卡片显示验证状态徽标。
- **E EC 只读宽扫**：只读白名单扩到 `0x8000..=0x85FF` + `0xC800..=0xC8FF`；`ec::scan_wide()` 返回非零项；`Maintenance.EcScan` 返回 `Wide`；设置页 EC 扫描卡片网格展示（前 160 项）+ `jlcctl ec-scan` 输出。
- **界面缩放**：`App.UiScale`（0.85–1.5，默认 1.0），主线程 `.scale_factor()` 即时生效；常规设置页 100/110/125/150% 胶囊。
- **诊断报告复制**：`host::set_clipboard_text`（Win32 剪贴板，重试打开）；设置页一键诊断卡片加「复制报告」按钮；`Maintenance.RunDiagnostics` 返回 `ReportText`。
- **UI 打磨与渲染性能**：样式统一（按钮 hover/pressed、卡片层次、顶栏关闭按钮、toast/modal 细节）与每帧分配削减，详见代码。
- **验证**：`cargo check` 全工作区通过；`cargo test -p jlc-hw --lib` 17 passed；主程序约 11.2MB（requireAdministrator）。
- **产物**：`dist/JiaoLongControl-v10.21.16.88_{full,update}.zip`、`dist/JiaoLongControl-v10.21.16.88_Setup.exe`、`SHA256SUMS-v10.21.16.88.txt`。
- **对抗性复查（独立审查 Agent）后收紧**：
  - GPU 验证改为只对比「实际下发值」而非实时草稿（应用后 45 秒内继续拖动滑条/点预设不再误判回滚）；验证失败保留失败徽标，回滚原因只在对应重置 Done 时消费，避免残留。
  - 托盘悬停提示：窗口可见或光标位于任务栏/托盘溢出区/提示气泡上时才请求快照，隐藏到托盘后恢复「零唤醒」。
  - 场景钩子命令改用单参数 `/S /C "..."` 规避含引号命令被拆散；子进程由后台线程 wait 回收。
  - `Act::SceneApply` 先保存配置再应用场景（刚编辑的钩子命令当次即生效）。
  - 托盘 `SetTimer` 声明签名与 osdwin 统一；`scan_wide` 遇端口超时/0xFF 立刻中止；`CPUThermometer(22)` 仅在 TSR6 失效时才探测（不再每秒 WMI）；`fc_move_mark` 加曲线标识避免跨曲线误归并；`Osd.ShowEcTemps` 缺省值与界面开关一致（缺键=false，默认配置显式 true）。
  - `cargo test -p jlc-hw --lib` 17 passed；release 重建 11,280,896 B（requireAdministrator / 10.21.16.88 校验通过）。

---

## v10.21.16.89 更新（安装向导跟随系统浅色/深色外观）

- 问题：`tools/installer.iss` 写死 `WizardStyle=modern dark`，在浅色 Windows 上安装向导仍是黑底，与「跟随系统」预期不符。
- 修复：改为 `WizardStyle=modern dynamic`（Inno Setup 6.6+：自动按 Windows 系统浅色/深色切换向导外观，主图标/小图/文字色随之适配）；向导图背景色拆分为 `WizardImageBackColor=$00F7F1EE`（浅色，匹配主程序浅色背景 #eef1f7）与 `WizardImageBackColorDynamicDark=$000F0806`（深色，原深蓝黑 #070a12）。左侧品牌竖幅（24 位 BMP）两种主题通用，右上角标（32 位带 alpha）随页眉底色自适应。
- 仅安装向导外观变化，程序本体功能与 v10.21.16.88 一致（版本号同步升到 10.21.16.89）。
- **产物**：`dist/JiaoLongControl-v10.21.16.89_{full,update}.zip`、`dist/JiaoLongControl-v10.21.16.89_Setup.exe`、`SHA256SUMS-v10.21.16.89.txt`。

---

## v10.21.16.90 更新（风扇曲线提示框/标签跟随主题）

- 问题：曲线悬停读数提示框（温度 / 基础曲线 / 学习曲线 / 学习修正）与拖拽数值气泡写死深底色 + 白字（`0x11,0x13,0x19` / `0x0b,0x0e,0x1a`），浅色主题下显示为突兀黑框；运行点胶囊标签在深色主题为亮青底白字，对比度偏低。
- 修复（`jiaolong-ice/src/curve.rs`）：
  - 悬停提示框改为 `pal.panel`（97% 不透明）底 + 主题边框 + 柔和投影；标题 `pal.text`、标签 `pal.dim`；基础曲线值浅色用 `pal.text` / 深色用 `#d8deea`；学习曲线橙色按底色微调（深色提亮 30% 白、浅色混 35% 深字色保证白底可读）；学习修正正负色改用 `pal.danger` / `pal.ok`。
  - 拖拽节点数值气泡同样改为 `pal.panel` 底 + 曲线色描边 + `pal.text` 字。
  - 运行点胶囊改为 `pal.panel` 底 + `live_color` 描边 + `pal.text` 字，深浅主题均清晰。
- 验证：实机分别截取浅色（白底深字带投影）与深色（深底浅字）悬停提示框确认；release 主程序 11,281,408 B（requireAdministrator / 10.21.16.90）。
- 产物：`dist/JiaoLongControl-v10.21.16.90_{full,update}.zip`（5,619,139 B，SHA256 `9D3D232D…034637`）、`Setup.exe`（6,776,331 B，SHA256 `4FEE16C2…AE16EC`）、`SHA256SUMS-v10.21.16.90.txt`。。

---

## v10.21.16.91 更新（托盘右键未响应根治 + GPU 风扇占空比修复 + NVML 风扇 RPM ABI 修正）

- **托盘右键未响应（开机时尤其明显）**
  - 根因：托盘窗口消息线程（`jlc-tray`）上同步执行硬件/RPC 调用 —— `show_tray_menu` 在 `TrackPopupMenu` 之前同步调 `Sensor.GetSnapshot`（缓存过期时会现场执行完整硬件采集并抢 `SNAP_BUILD` 锁，冷启动耗时可达数秒）、`PerformanceMode.Get`（WMI 固件方法）、`ConfigCtrl.GetConfig`；而 v88 新增的托盘 2 秒定时器 `update_tray_tip` 同样在该线程同步调 `Sensor.GetSnapshot`，且在 `TrackPopupMenu` 模态循环内定时器照常派发 → 菜单弹出后被定时器卡住 → Windows 弹「JiaoLongControl.exe 未响应」（与截图现象一致：菜单已开但灰住）。
  - 修复（`jiaolong-ice/src/host.rs`）：
    - 新增 `TrayCache`（快照 / 性能模式 / 配置缓存），后台工作线程 `fetch_tray_cache_now` 负责全部 RPC 拉取（不持锁做 I/O），完成后 `PostMessageW(WM_APP_TRAY_CACHE)` 通知刷新。
    - 托盘线程一律只用 `try_lock` 读缓存，**零同步 RPC**：右键立即用缓存数据弹菜单（未命中显示 `--`/`加载中`），`WM_TIMER` 只在窗口可见或光标在托盘区域时触发后台节流刷新（≥1.5s 间隔，单飞去重）并刷新提示，保持「隐藏到托盘零唤醒」。
    - 菜单动作全部移出托盘线程：切换风扇方案（按菜单 ID 映射原始名称，后台读最新 config 再 SetConfig，完成即刷新缓存）、退出清理、打开开源地址均走后台线程；`TrackPopupMenu` 后补 `WM_NULL`（MSDN 推荐）。
    - `main_window()` 缓存主窗口句柄并用 `IsWindow` 校验，避免托盘每次定时器 `EnumWindows` + `GetWindowTextW`（跨线程 SendMessage）潜在阻塞。
- **GPU 风扇百分比 `-- %` 修复**
  - 实测本机：`nvmlDeviceGetFanSpeed` 返回 `Not Supported (3)`，`nvmlDeviceGetNumFans = 0`，NVAPI `NvAPI_GPU_GetCoolerSettings` 返回 `NVAPI_NOT_SUPPORTED (-104)` —— 该笔记本 GPU 风扇完全由 EC 主板固件控制，显卡驱动 NVML/NVAPI 均不暴露风扇占空比。
  - 参考原厂口径（同方/宝龙达 EC `0xC83C`/`0xC83D` 家族，40 系满转 6000 RPM）：原厂控制台风扇百分比 = `round(RPM / 60)`（实测样本 1965 RPM → 33%）。
  - `snapshot.rs`：`fan_percent` 优先级改为 NVML 百分比（`nvmlDeviceGetFanSpeed` → `nvmlDeviceGetFanSpeed_v2`，仅在 `GetNumFans > 0` 时探测）→ EC 实测 GPU RPM ÷ 60（`gpu_fan_percent_from_rpm`，0..6800 RPM 有效域内）→ NVAPI CoolerSettings 兜底。有 EC RPM 时即可给出与官方控制台一致的 GPU 风扇百分比（如 2829 RPM → 47%）。
  - `fan.rs`：GPU 占空比显示改用 `pct_s()`（无效时显示 `--` 而不是 `-1%`）。
- **顺手修 `nvmlDeviceGetFanSpeedRPM` ABI bug**：NVML 该函数参数是 `nvmlFanSpeedInfo_t { version, fan, speed }`（12 字节，`version = size | (1<<24)` = `0x0100000C`），旧代码只传 4 字节 `u32`（首字段被当版本号校验失败，且存在潜在越界写隐患）。已改为 12 字节结构体并仅在 `GetNumFans > 0` 时调用。
- **测试**：`cargo test -p jlc-hw --lib` 18 passed / 1 ignored（新增 RPM→百分比单测）；测试版托盘实测：右键菜单 **33 ms** 弹出，菜单保持打开 7s（跨越 3 次以上 2s 定时器与后台刷新）**0 个未响应对话框**、主窗口消息响应 0ms、ESC 正常关闭。正式版主程序 11,295,744 B（requireAdministrator / 10.21.16.91）。
- **产物**：`dist/JiaoLongControl-v10.21.16.91_{full,update}.zip`、`dist/JiaoLongControl-v10.21.16.91_Setup.exe`、`SHA256SUMS-v10.21.16.91.txt`。

---

## v10.21.16.93 更新（EC 读取走 ACPI 内存窗口直读）

- **ACPI 核查结论**（本机 DSDT `\_SB.PCI0.LPC0.H_EC`）：`OperationRegion (ECF2, SystemMemory, 0xFE800400, 0xFF)`，字段表 `TSR1..TSR9` 位于偏移 `0x17..0x1F`（即 EC `0x8417..0x841F`）；即 EC RAM 页 `0x8400..0x84FE`（255 字节）映射在物理内存 `0xFE800400`。
- **实现**：
  - 新增 `jlc-hw/src/acpi.rs`：启动时通过 `GetSystemFirmwareTable('ACPI','DSDT')` 读取 DSDT，解析 `SystemMemory` OperationRegion 及其 Field 表（按 `TSR1` 字段位偏移反推 `ec_base`，本机 0x8400），失败返回 None。
  - `ec.rs`：`Ec::open` 成功后用 Blding64 DLL 的 `MapPhysToLin`（40 字节请求结构 `{size, phys_addr, handle, mapped_base, section}`）/`UnmapPhysicalMemory` 映射该窗口（`EcMem`）；`kbc_read` 命中窗口内地址时 `read_volatile` 直读，其余地址（0x8000..0x83FF、0x8500..0x85FF、0xC800..0xC8FF、0xC83C 等）保持 KBC 端口路径；所有写操作（0xC83C/0xC83D/0xB20）仍走端口，逻辑不变；`Drop` 时解除映射。映射/解析失败自动回退纯 KBC，不影响原有功能。
  - `jlcctl ec-scan` 首行输出当前读取通道（内存窗口基址/长度）便于诊断。
- **验证**：`cargo test --release -p jlc-hw --lib` 21 passed / 2 ignored；实机忽略测试 `probe_ec_memory_window` 验证 `acpi::discover()` 返回 `{phys_base: 0xFE800400, len: 255, ec_base: 0x8400}`，映射后直读 `0x8418..0x841D` 与运行中 v91 进程经 KBC 的实时快照一致（46/30/30/28… 动态温度同趋势），解除映射成功。
- **产物**：`JiaoLongControl.exe` 11,300,352 B（requireAdministrator / 10.21.16.93）；`dist/JiaoLongControl-v10.21.16.93_{full,update}.zip` 5,608,601 B（SHA256 `7FCF0B0B…D1DFDB0`）、`Setup.exe` 6,784,870 B（SHA256 `2EDF552E…F938`）、`SHA256SUMS-v10.21.16.93.txt`。

---

## v10.21.16.94 更新（EC 风扇 RPM 直读 + 功耗/温度上限诊断 + 应用内卸载 + 性能优化）

- **风扇 RPM 优先直读 EC**：`firmware::get_fan_speeds` 在 ACPI EC 内存窗口可用时读 `0x849B..0x849E`（`F1HI/F1LO`、`F2HI/F2LO`，大端 16 位；ACPI EC SSDT `WMAA` GET 0x0D00 亦确认 F1/F2 为两组风扇转速），失败才回落 WMI `CPUGPUFanSpeed`。
- **CSPL/FPPT/CTCL 验证并展示**：DSDT `MSPL`/`MFPT` 将 CSPL/FPPT 钳位 45/55W、65/75W 后 ×1000（mW）写入 WMI 遥测；`COMM` 将 CTCL 原值上报。结论：CSPL=持续功耗上限(W, PL1 口径)、FPPT=短时功耗上限(W, PL2 口径)、CTCL=临界温度上限(℃)，非全部温度阈值。诊断报告新增「EC 功耗/温度上限」检查项；`Maintenance.EcScan` 返回 `PowerLimitCspl/Fppt/Ctcl` 并在设置页展示；`jlcctl ec-scan` 同步输出 CSPL/FPPT/CTCL 与 F1/F2 RPM。
- **CFNH 协议反向解析**（产出 `D:/tmp/cfnh_out/REPORT.md`）：实际 WMI 入口为 `\_SB.PCI0.WMID.WMAA`（非方法 CFNH）。`WMAA(Arg2 buffer)`：`FUN1=u16@0` 操作码（GET=0xFA00 / SET=0xFB00）、`FUN2=u16@2` 功能码、`FUN3..5=u8@4..6`；返回 `RETS`：`SGER@0`、`FUTR@2`、`FRD0@4`、`FRD1@6`、`FRD2..4@0x0A..0x12`。功能码：0x0800 ITSM 模式(0/1/2)、0x0900 GPU 模式、0x0B00 FNHK、0x0C00 TOCP、0x0D00 读风扇 RPM、0x0F00 FWDE、0x1000 LEDM、0x1100 RGBR/G/B、0x1200 KBNL、0x1300 ECWR、0x1400 FAAP、0x1500 FASP、0x1600 TSR6、0x1700 CMEN（FUN3=2/3/4 可写 CSPL/FPPT/CTCL）。暂未接入应用写路径（仅只读展示）。
- **应用内卸载**：设置页底部新增「卸载软件」卡片 → 二次确认弹窗 → `host::launch_uninstaller()` 启动安装目录 `unins*.exe /SILENT /NORESTART`，随后正常退出；卸载器清理驱动服务、文件、快捷方式并保留 `config` 数据。
- **性能优化**（多 Agent 审计 + 逐项落地）：
  - `home.rs` 保存场景按钮不再每帧 `app.cfg.clone()`（改为点击时 `Msg::SaveCfgNow`）；`battery.rs` 启用阈值同样改 `Msg::BatEnableNow`，消除 Home/电池页每帧整份配置深克隆。
  - `sensors.rs` 预警历史/遥测/电池历史/读数全部改为借用切片，去除每帧数组及字符串克隆。
  - `curve.rs` 实时运行点从静态层移入动态层，静态曲线缓存不再每秒被温度/转速击穿重绘。
  - `chart.rs` TrendChart 静态层哈希改为 `指针+长度+首尾值`，从每帧 O(6×1800) 降为 O(6)。
  - `firmware.rs` `get_system_per_mode`/`get_gpu_mode` 增加 3s TTL 缓存并在写入后失效，减少每 2 秒一次的 WMI ExecMethod。
- **测试**：`cargo test --release -p jlc-hw --lib` 22 passed / 2 ignored；正式版 11,312,640 B（requireAdministrator / 10.21.16.94）。实机已确认内存读 F1/F2 与 RPC 风扇 RPM 一致（1164↔1158、1237↔1230）。
- **产物**：`dist/JiaoLongControl-v10.21.16.94_{full,update}.zip` 5,612,919 B（SHA256 `D0658B63…78EBCE`）、`Setup.exe` 6,790,059 B（SHA256 `B280AEAA…DB3C19`）、`SHA256SUMS-v10.21.16.94.txt`。

---

## v10.21.16.95 修复（开机 --boot 托盘隐藏启动「未响应 / 打不开」根因）

- **根因 1（主因，UI 线程死锁）**：`host.rs::find_main_cb` 对同进程所有窗口调用 `GetWindowTextW`；Windows 对同进程跨线程窗口会同步 `SendMessage(WM_GETTEXT)`。`--boot` 隐藏启动时 UI 线程每 700/1500ms 执行 `HiddenProbe -> main_window_visible() -> main_window() -> EnumWindows`，遇到 `wgpu Device Class` / NVIDIA 驱动创建的顶层窗口（所属线程不泵消息）即永久阻塞，Windows 判定「未响应」。可见启动走 Tick 分支不调 HiddenProbe，所以关掉重开正常。
  - 修复：`find_main_cb` 跳过同进程非当前线程窗口；主窗口查找不再在托盘线程热路径执行；托盘定时器改用 `main_window_visible_cached()`（仅 `IsWindow`/`IsWindowVisible`，不发消息）；`HiddenProbe` 间隔改 700ms。
- **根因 2（启动阻塞 ~6s，daemon 锁被 THRM 管道 I/O 占住）**：`background_loop` 在 `wstate` 主写锁内调用 `thrm.tick`；THRM Core 无响应时管道 connect/write/read 超时累计约 6s，期间所有 `ConfigCtrl.GetConfig` 等 RPC 拿不到读锁，Boot 延迟 6~7s（冷启动更久，直接放大未响应/加载态）。
  - 修复：`Inner.thrm` 改为独立 `Arc<Mutex<ThrmState>>` + 无阻塞 JSON 视图 `thrm_view`；`ThrmLink.GetState`/`IsRunning`/`Status.GetStatus` 读视图快照；`DetectDevice`/`GetFanRpm` 用 `try_lock` 失败降级返回缓存；`SetEnabled`/`Push`/`Pull`/测试连接只锁 THRM 锁，不再持主状态锁；后端 tick 移出主锁并在结束后刷新视图。实测可见启动 7.5s → 1.5s，隐藏启动 Boot ~1.0s。
- **托盘/显示请求健壮性**：`Shell_NotifyIcon(NIM_MODIFY)` 全部移交独立 `jlc-tray-tip` 工作线程（合并积压、`MENU_OPEN` 期间暂停调用）；`show_main_window()` 改非阻塞 `ShowWindowAsync` + 挂起标记 `SHOW_PENDING`，由主线程 `apply_pending_show()` 兜底（窗口未创建/主线程忙时不丢请求、不跨线程同步阻塞托盘线程）；第二实例唤起也走该路径。
- **启动诊断日志**：`%LOCALAPPDATA%\JiaoLongControl\startup.log`（每次启动截断）：关键启动里程碑、首帧/慢 update/view（≥250ms，最多 30 条）、PANIC hook、托盘菜单开合耗时、窗口显示请求/应用记录。
- **验证**：`cargo test --release -p jlc-hw --lib` 22 passed / 2 ignored；隐藏启动 Boot 完成 ~1.0s、主窗口隐藏时响应 0ms；托盘模拟双击 52ms 显示且响应 0ms；第二实例 158ms 退出并使首实例窗口 159ms 显示；正式版 11,344,384 B（`requireAdministrator` / `10.21.16.95`）。产物：`JiaoLongControl-v10.21.16.95-full/update.zip` 5,629,833 B（SHA256 `96D73D12…2C1B1B31`）、`Setup.exe` 6,798,479 B（SHA256 `B17ED6ED…831643D6`）。

---

## v10.21.16.96 修复（开机/最小化「打不开」二次根因 + 多实例误投 + 并行测试加固）

- **根因 3（`--boot` 由任务计划启动时窗口被隐藏/最小化）**：任务计划启动进程时 `STARTUPINFO.wShowWindow` 会劫持进程第一次 `ShowWindow`，把 iced 的 `visible: true` 变成隐藏或「显示但最小化」；而 `app.hidden` 仍为 false，`HiddenProbe` 不订阅、状态与窗口脱节 → 托盘点「显示界面」也无主线程恢复路径。
  - 修复：`main.rs` 非最小化启动调用 `host::arm_boot_show()`；`host.rs` 新增 `apply_pending_show()` 主线程强制显示并校验（`force_show_verified`：按 `IsWindowVisible/IsIconic` 真实状态最多重试 3 次，纠正被劫持的首次调用）。`WindowId`、`Tick`(1s)、`HiddenProbe`(700ms) 三处消费；`Tick` 发现窗口既不可见又未最小化则转入托盘态（隐藏探针接管）。`main_window_visible()` 口径改为「可见且非最小化」。
- **根因 4（多实例唤起误投）**：第二实例原用 `FindWindow("JLC_TrayHost", NULL)` 全局找托盘窗口，同机有多个实例（正式实例 + 沙箱/测试实例、或不同 `JLC_PORT`）时会把 `WM_APP_SHOW` 投给别的实例；兜底按标题 `JiaoLong Control` 全局找同样歧义。
  - 修复：托盘宿主窗口标题改为实例隔离 `JLC Tray Host <JLC_PORT|default>`，第二实例 `FindWindowW(class, title)` 精确匹配并重试 30×40ms（覆盖首实例托盘窗口尚未创建）；删除标题兜底；`fd` 兜底 `FindWindowW` 增加 `GetWindowThreadProcessId == 当前进程` 校验。
- **状态机细节**：`SHOW_PENDING/SHOW_DEADLINE` 合并为 `Mutex<ShowReq{pending,boot,deadline}>`；启动请求(`boot`)在首次成功显示前不因 TTL 过期放弃；非启动请求若 `apply` 时窗口已处于最小化则丢弃并记 `apply_pending_show dropped (window minimized by user)`（避免把用户刚最小化的窗口拉回）；`Msg::Minimize`、`hide_main_window` 清 pending。第二实例不再 `reset_trace()`（仅首实例清日志），`trace` 整行一次 `write_all` 防并发黏连。
- **性能/效率**（并行性能审计落地）：THRM 未运行时后台循环跳过每秒整份配置深拷贝与视图刷新；风扇曲线「当前温度竖线」移入动态层，不再每秒击穿静态缓存；OSD `notify_perf` 的性能遥测改后台线程（原在 UI 线程同步取快照）；键盘低级钩子只读原子量 `HOOK_TAKEOVER`（原每次按键 `load_cfg` 全量克隆/可能 RPC）；卸载确认退出改后台线程（原 UI 线程 `exit_app` 阻塞）；`Snap::from_json` 克隆等大改项保留建议未动。
- **并行测试（多 Agent，独立沙箱/端口/桌面）**：
  - 功能回归全过：多实例隔离 16/16（A↔C 各自 0 误投，trace 只命中自身托盘）、并发唤起 100/100（p50≈170ms）、开关振荡 30/30、最小化振荡 20/20、随机模糊 60s 45/45 wake、boot 隐藏+第二实例 50/150/400ms 竞态 9/9、启动矩阵 24 组合（bm0 1.22–1.44s；环境重载下首帧抖动经 12s 复测全过）、FAIL-1 残留 pending 复活 6/6 保持最小化（trace 有 dropped 行）、多实例隔离 6/6、并发 20 第二实例 trace 51 行无黏连。
  - 窗口矩阵旧版曾测出 2 项 FAIL（残留 pending 复活、BootMinimized+--boot 50ms 请求丢失）与 S7 误投，本轮全部修复并经复测验证。
  - 工作区单测：`jlc-hw` 22 passed / 2 ignored，`jiaolongd` 3 passed；`jiaolong-ice` 0 单测（E2E 覆盖）。
  - 已知遗留（非本次 bug）：隐藏静置 CPU ≈0.42s/20s（≈2%，来自 daemon 1Hz 温度预警采样 + OSD 线程 70ms 轮询），trace 零新增；如需更极致「隐藏零唤醒」可进一步降采样频率（影响预警时效，未擅自改）。
- **产物**：正式版 `JiaoLongControl.exe` 11,348,992 B（`requireAdministrator` / `10.21.16.96`）；`dist/JiaoLongControl-v10.21.16.96-full.zip` 与 `-update.zip` 5,632,628 B（SHA256 `19C623CB…CB593365`）、`Setup.exe` 6,800,675 B（SHA256 `F00D9DBC…3936C2276`）、`SHA256SUMS-v10.21.16.96.txt`。
