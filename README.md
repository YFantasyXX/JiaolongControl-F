<h1 align="center">JiaoLongControl</h1>

> **注意：这是个人自用 Fork**
>
> 本分支在上游基础上增加了「自适应学习风扇曲线」「多套风扇方案」「THRM 外置散热器双向联动」与「电池充电阈值」，
> 并重做了风扇曲线编辑器。完整改动清单、参数说明与已知限制见 **[FORK-NOTES.md](FORK-NOTES.md)**。
>
> 上游项目（原版）：https://github.com/GaoXanSheng/JiaolongControl · 作者：[GaoXanSheng](https://github.com/GaoXanSheng)
>
> 除 FORK-NOTES 列出的部分外，其余功能与文档均来自上游；硬件控制风险自负，请勿就本分支的问题打扰原作者。
>
> 电池充电阈值（宝龙达 EC mailbox）的协议参考：[Zcodeoooo/JiaoLong16Pro-Battery-threshold](https://github.com/Zcodeoooo/JiaoLong16Pro-Battery-threshold)


<p align="center">
  <strong>蛟龙 16 PRO 笔记本控制中心</strong><br>
  <em>上游：基于 7945HX + RTX 4060 版本开发，理论兼容其他 16 PRO [2023] 版本</em><br>
  <em>本 Fork：<strong>Ryzen 9 7845HX + RTX 4070 Laptop</strong> 实机验证（同为蛟龙 16 PRO [2023] 平台）</em>
</p>

> **机型说明（与原作者的区分）**
>
> 上面第一行是**原作者 GaoXanSheng** 的开发机型（7945HX + RTX 4060）。
> 本分支的维护者机器是 **R9 7845HX + RTX 4070 Laptop**，因此本分支的适配与验证都基于这套配置：
>
> - 显卡频率滑块上限取自 NVML 驱动上限（4070 Laptop 为 3105MHz），不再被标称睿频 1980MHz 卡住
> - 风扇曲线、自适应学习参数在 7845HX + 4070 上实测收敛
> - 7945HX / 4060 组合仍按上游逻辑运行，但**未在本分支复测**
>
> 反馈本分支的问题时请注明你的 CPU / GPU 型号，否则无法判断是上游逻辑还是本分支改动导致。

<p align="center">
  <img src="Doc/Main.png" alt="主界面" width="800" />
</p>

<p align="center">
  <a href="https://qm.qq.com/q/4ase4LoAJi">
    <img src="https://img.shields.io/badge/QQ%20群-蛟龙工具箱问题反馈-EB1923?logo=tencentqq&logoColor=white" alt="QQ Group">
  </a>
  <img src="https://img.shields.io/badge/Rust-1.100-000000?logo=rust" alt="Rust">
  <img src="https://img.shields.io/badge/iced-0.14-2E7D32" alt="iced">
  <img src="https://img.shields.io/badge/UI-Rust%20原生界面-333333?logo=rust" alt="Rust UI">
  <img src="https://img.shields.io/badge/license-MIT-green" alt="License">
</p>

---

## 使用说明

1. 从 [Releases](../../releases) 下载最新安装包
2. 运行安装程序（Inno Setup）；Ryzen SMU 功能需自行安装 [PawnIO](https://pawnio.eu/) 运行时（安装包不附带）
3. 启动后会在系统托盘显示图标，右键可显示主界面或退出
4. 在系统设置页可配置开机自启和启动最小化；在常规设置页可快捷切换各类锁定状态

> **注意：** 修改硬件参数有一定风险，请确保理解各项设置的含义后再操作。使用前建议备份当前配置。Curve Optimizer 降压过度可能导致死机 / 蓝屏，请从小幅度开始逐核验证。

---

## 开发

> 本分支已重构为**纯 Rust 应用**：**iced 0.14 原生界面 + 进程内 Rust daemon + Rust 硬件层**
> （无 WebView、无 JS、无 .NET 运行时），全部源码在 `JiaoLongControl/rust/`，配置文件格式保持不变。
> 迁移细节与性能数据见 [FORK-NOTES.md](FORK-NOTES.md) 的「iced 原生宿主」章节。

```bash
# 构建 iced 宿主（Windows GNU 工具链，自动探测 cargo / windres / NDK clang）
./tools/build-ice.ps1

# 打包（full zip / update zip / Inno Setup 安装包）
./tools/pack-release.ps1 -Build -Installer

# 发布 GitHub Release
./tools/publish-release.ps1 -Publish
```

- 界面层：`crates/jiaolong-ice`（iced 0.14，纯 Rust；daemon 在进程内运行，零 TCP、零额外进程）
- 硬件访问层：`crates/jlc-hw`（EC / 内核驱动、PawnIO SMU、NVAPI、电池、温度墙、THRM）
- 调试 SMU 功能请安装 PawnIO；EC / 风扇功能依赖随包分发的 `JiaoLongDriver64` 驱动
- 程序清单要求**管理员权限**运行（硬件访问所需）
- 配置文件位于程序目录 `config/config.yaml`，字段含义见文件内注释
- 旧的 WPF/Vue 源码已移至 `legacy-wpf/` 归档（不参与构建），`rust/crates/legacy-tauri-host/` 同样仅存档

### 版本号规则

版本号唯一来源是 `JiaoLongControl/VERSION`（如 `10.21.16.8`），构建脚本、安装包与运行时版本均自动读取。

本分支使用**四段**版本号，前三位与上游一致、第四位是本分支的修订号：

| 段位 | 含义 | 示例（10.21.16.8） |
| --- | --- | --- |
| 第一位 | 破坏性更新 | `10` |
| 第二位 | 小功能改进 | `21` |
| 第三位 | bug 修复 | `16` |
| 第四位 | 本分支（fork）修订号 | `8` |

规则：

- 前三位永远跟随上游 `TheOriginalAuthor` 的最新发布版本，**不会越过上游版本号**；
  上游发新版时把前三位改成上游值、第四位回到 `1`。
- 第四位只统计本分支自己的改动：每提交一版自用修订就 +1，与上游的段位含义无关。
- `InnoUpdater` / 界面内检查更新用四段比较，`10.21.16.8 > 10.21.16` 成立，
  所以自用版本能被正确识别为"比上游新"。
- 上游更新时用 `tools\sync-upstream.ps1 -Merge -AlignVersion` 一键拉取、合并并自动对齐版本号，
  详见 [FORK-NOTES.md](FORK-NOTES.md) 第七节。

---

## 致谢

- [GaoXanSheng/JiaolongControl](https://github.com/GaoXanSheng/JiaolongControl) — 上游项目与 EC 访问层
- [TIANLI0/THRM](https://github.com/TIANLI0/THRM) — THRM 本地 IPC 接口
- [Zcodeoooo/JiaoLong16Pro-Battery-threshold](https://github.com/Zcodeoooo/JiaoLong16Pro-Battery-threshold) — 电池充电阈值 / 宝龙达 BM5235·MRID6 EC mailbox 协议与安全约束参考

---

## 许可证

[MIT](LICENSE.md) © 2025 GaoXanSheng

---

<p align="center">
  <sub>使用风险自负 · 非官方工具 · 与机械革命/清华同方无关联</sub>
</p>
