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

发版时执行：

```powershell
# 只打包（发布目录已是最新）
./tools/pack-release.ps1 -Installer
# 先编译再打包（本地没装 SDK 时用工作区里那份）
./tools/pack-release.ps1 -Build -Installer -DotnetRoot ../tools/dotnet8
```

产物在 `dist/`：

| 包 | 内容 | 用途 |
|---|---|---|
| `JiaoLongControl-v{版本}-full.zip` | publish 全量（**自包含，约 74MB**） | 首次安装、换机、跨版本升级 |
| `JiaoLongControl-v{版本}-update.zip` | 排除 `config/`、`*.pdb`、`*.xml`、`*.log` | 覆盖到旧版本目录，**不会动你的配置与学习数据** |
| `JiaoLongControl-v{版本}_Setup.exe` | Inno Setup 安装包（简体中文向导，约 56MB） | 双击安装；**也是自动更新唯一认的格式** |
| `SHA256SUMS-v{版本}.txt` | 三个产物的 SHA256 与体积 | 校验下载完整性 |

约定：

- **自包含发布**：`RuntimeIdentifier=win-x64` + `SelfContained=true`，运行时随包携带，目标机器**不需要预装 .NET 8 桌面运行时**。代价是体积从 16MB 涨到 74MB —— 框架依赖型会被 apphost 拦下并弹 "You must install or update .NET"，对解压即用的工具不可接受
- **update 包与安装包都不含 `config/`**，覆盖 / 升级安装不会覆盖 `config.yaml` 与 `adaptive-fan.json`，卸载时也不删
- 安装包语言：`tools/lang/ChineseSimplified.isl`（来自 issrc 官方仓库），单语言 → 不弹语言选择框，直接进中文向导
- 安装包文件名必须以 `_Setup.exe` 结尾 —— 这是 `InnoUpdater` 匹配 Release 附件的规则

编译安装包需要 Inno Setup（脚本在 `tools/installer.iss`）：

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
