//! 系统设置页：主题、开机自启、自动应用策略、THRM、电源状态联动、配置备份、诊断、PawnIO、软件更新。

use iced::widget::{Space, column, progress_bar, row, text};
use iced::{Alignment, Length};
use serde_json::{Value, json};

use crate::app::{Act, App, ConfirmKind, Modal, Msg};
use crate::jcfg as J;
use crate::ui::*;
use crate::views::{cols2, scroll_col, two};

fn toggle_card<'a>(app: &'a App, pal: Pal, path: &'static str, title: &'static str, d: &'static str) -> El<'a> {
    let on = J::b(&app.cfg, path);
    card(
        pal,
        column![
            row![
                column![
                    text(title.to_string()).size(13).color(pal.text),
                    text(d.to_string()).size(10).color(pal.dim),
                ]
                .spacing(3)
                .width(Length::Fill),
                Space::new().width(Length::Fixed(12.0)),
                toggle(pal, on, if on { "已启用" } else { "已关闭" }, Msg::Cfg(path.into(), json!(!on))),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(4)
        .width(Length::Fill),
    )
}

fn theme_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let cur = J::s(&app.cfg, "App.Theme");
    card(
        pal,
        column![
            section_title(pal, "界面主题", pal.accent2),
            desc(pal, "选择软件界面配色：白色主题、深色主题，或跟随 Windows 系统深浅色模式自动切换，切换后立即生效。"),
            row![
                pill(pal, "白色主题", cur == "light", Msg::Cfg("App.Theme".to_string(), json!("light"))),
                Space::new().width(8),
                pill(pal, "深色主题", cur == "dark", Msg::Cfg("App.Theme".to_string(), json!("dark"))),
                Space::new().width(8),
                pill(pal, "跟随系统", cur == "system" || cur.is_empty(), Msg::Cfg("App.Theme".to_string(), json!("system"))),
            ],
        ]
        .spacing(9)
        .width(Length::Fill),
    )
}

fn autostart_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let mut col: Vec<El<'a>> = vec![
        section_title(pal, "开机自启", pal.ok),
        row![
            column![
                text("开机自启").size(13).color(pal.text),
                text("随 Windows 启动自动运行，确保硬件策略与自定义风扇曲线实时生效。").size(10).color(pal.dim),
            ]
            .spacing(3)
            .width(Length::Fill),
            Space::new().width(Length::Fixed(12.0)),
            toggle(
                pal,
                app.autostart,
                if app.autostart { "已开启" } else { "已关闭" },
                Msg::AutoStart(!app.autostart),
            ),
        ]
        .align_y(Alignment::Center)
        .into(),
    ];
    if app.autostart {
        col.push(toggle(
            pal,
            J::b(&app.cfg, "App.BootMinimized"),
            "自启时最小化（不弹出主界面）",
            Msg::Cfg("App.BootMinimized".to_string(), json!(!J::b(&app.cfg, "App.BootMinimized"))),
        ).into());
    }
    card(pal, column(col).spacing(9).width(Length::Fill))
}

fn policy_cards<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let mut col: Vec<El<'a>> = vec![section_title(pal, "自启动与自动应用策略", pal.accent)];
    col.push(toggle_card(
        app,
        pal,
        "App.BootAdvancedFanControlSystem",
        "自启动高级风扇控制系统",
        "启用后，后台实时监控硬件温度，并依据【风扇曲线】页面中用户自定义的策略动态调整风扇转速",
    ).into());
    col.push(toggle_card(
        app,
        pal,
        "App.BootAdvancedCPUSystem",
        "CPU 参数自动应用",
        "启动时自动载入并应用【CPU】设置页面中保存的功耗、频率、温度墙等参数",
    ).into());
    col.push(toggle_card(
        app,
        pal,
        "App.CpuCurveOptimizerPerCore",
        "CPU 分核心降压",
        "启用后，【CPU】页面的核心电压偏移由全核滑条替换为分核心降压：应用时逐核心写入 Curve Optimizer",
    ).into());
    col.push(toggle_card(
        app,
        pal,
        "App.BootAdvancedGPUSystem",
        "GPU 参数自动应用",
        "启动时自动载入并应用【GPU】设置页面中保存的核心与显存超频、电压曲线、功耗目标等参数",
    ).into());
    if J::b(&app.cfg, "App.BootAdvancedGPUSystem") {
        col.push(toggle_card(
            app,
            pal,
            "App.BootGpuUseAdvancedOffsets",
            "GPU 自动应用高级超频数值",
            "开机自动应用 GPU 参数时改用【GPU】高级超频中保存的核心/显存频率偏移（V/F 曲线偏移）",
        ).into());
    }
    col.push(toggle_card(
        app,
        pal,
        "App.BootSetRyzenSmuCurveOptimizerAll",
        "RyzenSMU 降压自动应用",
        "启动时自动应用【Ryzen SMU】页面中保存的 Curve Optimizer 降压设定（全核或分核）",
    ).into());
    if J::b(&app.cfg, "App.BootSetRyzenSmuCurveOptimizerAll") {
        col.push(toggle_card(
            app,
            pal,
            "App.BootSetRyzenSmuCurveOptimizerPerCore",
            "RyzenSMU 分核降压模式",
            "启动时逐核心应用【Ryzen SMU】页面中保存的分核心 Curve Optimizer 数值，代替全核偏移",
        ).into());
    }
    col.push(toggle_card(
        app,
        pal,
        "App.BootKeyboardGradient",
        "自启动键盘渐变",
        "开机及睡眠唤醒时自动开启键盘渐变（以启动时键盘当前颜色为锚点循环渐变）",
    ).into());
    column(col).spacing(8).width(Length::Fill).into()
}

fn thrm_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let cfg_on = J::b(&app.cfg, "Fan.ThrmLink.Enabled");
    let auto_on = J::b(&app.cfg, "Fan.ThrmLink.AutoEnable");
    let present = app.thrm_present;
    let running = J::b(&app.thrm_state, "Running");
    let connected = J::b(&app.thrm_state, "Connected");

    // 设备徽标：如实反映检测结果；未检测到时用弱化色，避免鲜红 danger 让人误以为出错
    let dev_badge = if present {
        let name = if app.thrm_name.is_empty() { "THRM Core" } else { app.thrm_name.as_str() };
        badge(pal, format!("已检测到 {name}"), pal.ok)
    } else {
        badge(pal, "未检测到设备", pal.dim)
    };

    // 联动开关文案随真实状态变化，杜绝「未检测到设备 + 联动已启用」的自相矛盾
    let link_label = if !cfg_on {
        "联动已关闭"
    } else if !present {
        "已开启 · 等待设备"
    } else if connected {
        "联动已启用"
    } else {
        "已启用 · 未连接"
    };

    let mut col: Vec<El<'a>> = vec![
        row![
            section_title(pal, "THRM 双向联动", pal.warn),
            Space::new().width(Length::Fill),
            dev_badge,
        ]
        .align_y(Alignment::Center)
        .spacing(8)
        .into(),
        desc(pal, "与飞智 BS 系列散热器控制中心（THRM Core）双向同步：目标温度、学习倾向与风扇曲线自动保持一致。检测到本机存在 THRM 设备时会自动开启。").into(),
    ];

    // 运行状态徽标：仅在联动开启或设备存在时展示，避免无关状态下堆砌信息
    if cfg_on || present {
        col.push(
            row![
                text("服务状态").size(11).color(pal.dim),
                badge(pal, if running { "服务运行中" } else { "服务未运行" }, if running { pal.ok } else { pal.dim }),
                Space::new().width(6),
                badge(pal, if connected { "已连接" } else { "未连接" }, if connected { pal.ok } else { pal.warn }),
            ]
            .align_y(Alignment::Center)
            .spacing(6)
            .into(),
        );
    }

    // 两个开关独占一行：左「自动开启」、右「联动开关」，窄列下也不会被挤成竖排
    col.push(
        row![
            toggle(pal, auto_on, "自动开启", Msg::Cfg("Fan.ThrmLink.AutoEnable".to_string(), json!(!auto_on))),
            Space::new().width(Length::Fill),
            toggle(pal, cfg_on, link_label, Msg::ThrmToggle(!cfg_on)),
        ]
        .align_y(Alignment::Center)
        .spacing(10)
        .into(),
    );

    // 已开启联动但设备缺席：给出明确提示，解释开关为何尚未生效
    if cfg_on && !present {
        col.push(
            iced::widget::container(
                row![
                    dot(pal.warn, 6.0),
                    Space::new().width(6),
                    text("已开启联动但未检测到设备，接入后会自动开始同步。")
                        .size(10.5)
                        .color(pal.warn)
                        .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                ]
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .width(Length::Fill)
            .style(move |_| iced::widget::container::Style {
                background: Some(mix(pal.panel, pal.warn, 0.10).into()),
                border: iced::Border { color: mix(pal.border, pal.warn, 0.35), width: 1.0, radius: 8.0.into() },
                ..Default::default()
            })
            .into(),
        );
    }

    card(pal, column(col).spacing(9).width(Length::Fill))
}

fn powerlink_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let enabled = J::b(&app.cfg, "PowerLink.Enabled");
    let cpu_opts: Vec<Opt> = {
        let mut v = vec![Opt { value: String::new(), label: "不切换".to_string() }];
        for p in J::arr(&app.cfg, "Cpu.Profiles") {
            v.push(Opt { value: J::s(p, "Id"), label: J::s(p, "Name") });
        }
        v
    };
    let fan_opts: Vec<Opt> = {
        let mut v = vec![Opt { value: String::new(), label: "不切换".to_string() }];
        for p in J::arr(&app.cfg, "Fan.Profiles") {
            let n = J::s(p, "Name");
            v.push(Opt { value: n.clone(), label: n });
        }
        v
    };

    let side = |prefix: &'static str, title: &'static str| -> El<'a> {
        column![
            text(title).size(12).color(pal.text),
            row![
                desc(pal, "CPU 档位"),
                Space::new().width(Length::Fill),
                pick_v(pal, cpu_opts.clone(), Some(J::s(&app.cfg, &format!("PowerLink.{prefix}CpuProfileId"))), move |v| Msg::Cfg(format!("PowerLink.{prefix}CpuProfileId"), json!(v))),
            ]
            .align_y(Alignment::Center)
            .spacing(6),
            row![
                desc(pal, "风扇方案"),
                Space::new().width(Length::Fill),
                pick_v(pal, fan_opts.clone(), Some(J::s(&app.cfg, &format!("PowerLink.{prefix}FanProfile"))), move |v| Msg::Cfg(format!("PowerLink.{prefix}FanProfile"), json!(v))),
            ]
            .align_y(Alignment::Center)
            .spacing(6),
            slider_row(pal, "GPU 核心上限 (0=不封顶)", 0, 4000, J::iv(&app.cfg, &format!("PowerLink.{prefix}GpuClockMax")), 50, "MHz", move |v| Msg::Cfg(format!("PowerLink.{prefix}GpuClockMax"), json!(v))),
            slider_row(pal, "显存上限 (0=不封顶)", 0, 12000, J::iv(&app.cfg, &format!("PowerLink.{prefix}MemoryClockMax")), 100, "MHz", move |v| Msg::Cfg(format!("PowerLink.{prefix}MemoryClockMax"), json!(v))),
        ]
        .spacing(7)
        .width(Length::Fill)
        .into()
    };

    card(
        pal,
        column![
            row![
                section_title(pal, "电源状态联动（CPU / GPU / 风扇）", pal.accent),
                Space::new().width(Length::Fill),
                toggle(pal, enabled, if enabled { "已启用" } else { "已关闭" }, Msg::Cfg("PowerLink.Enabled".to_string(), json!(!enabled))),
            ]
            .align_y(Alignment::Center),
            desc(pal, "检测到接通电源 / 改用电池时，自动应用对应 CPU 档位、GPU 频率封顶和风扇方案（后端每 5 秒检测一次）。"),
            two(side("Ac", "接通电源"), side("Battery", "使用电池")),
        ]
        .spacing(9)
        .width(Length::Fill),
    )
}

fn backup_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let latest = app.backups.first();
    let latest_txt = match latest {
        Some(b) => {
            let sz = b.get("SizeBytes").and_then(Value::as_u64).unwrap_or(0);
            format!(
                "最近 {} · {} KB",
                b.get("Time").and_then(Value::as_str).unwrap_or(""),
                (sz / 1024).max(1)
            )
        }
        None => "暂无备份".to_string(),
    };
    card(
        pal,
        column![
            section_title(pal, "配置与学习数据备份", pal.accent2),
            desc(pal, "把风扇方案、全部设置和自适应学习数据（config.yaml / adaptive-fan.json）打包到程序目录的 backups 文件夹；支持一键恢复最近备份。"),
            desc(pal, latest_txt),
            row![
                btn(pal, "导出配置", Msg::Act(Act::ExportCfg)),
                Space::new().width(6),
                btn(pal, "导入配置", Msg::Act(Act::ImportCfg)),
                Space::new().width(6),
                btn(pal, "备份配置", Msg::Act(Act::CreateBackup)),
            ]
            .align_y(Alignment::Center),
            row![
                desc(pal, "恢复操作会覆盖当前设置与自适应学习数据。"),
                Space::new().width(Length::Fill),
                btn_warn(pal, "恢复最近备份", Msg::ModalOpen(Modal::Confirm(ConfirmKind::RestoreBackup))),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(9)
        .width(Length::Fill),
    )
}

fn diag_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let mut col: Vec<El<'a>> = vec![row![
        section_title(pal, "一键诊断报告", pal.accent),
        Space::new().width(Length::Fill),
        btn_kind(pal, "复制报告", Msg::DiagCopy, BtnKind::Ghost, true),
        Space::new().width(6),
        btn(pal, "运行诊断", Msg::Act(Act::RunDiag)),
    ]
    .align_y(Alignment::Center)
    .into()];
    col.push(desc(pal, "检查管理员权限、驱动、PawnIO、THRM 连接和温度/转速读取，生成脱敏报告（不含用户名/序列号）。结果可一键复制到剪贴板发给开发者。").into());
    if let Some(checks) = app.diag.get("Checks").and_then(Value::as_array) {
        for c in checks {
            let ok = c.get("Ok").and_then(Value::as_bool).unwrap_or(true);
            let name = c.get("Name").and_then(Value::as_str).unwrap_or("");
            let detail = c.get("Detail").and_then(Value::as_str).unwrap_or("");
            col.push(
                row![
                    text(if ok { "✓" } else { "✕" }).size(12).color(if ok { pal.ok } else { pal.danger }).width(Length::Fixed(18.0)),
                    text(name.to_string()).size(12).color(pal.text).width(Length::Fixed(180.0)),
                    text(detail.to_string()).size(11).color(pal.sub),
                ]
                .align_y(Alignment::Center)
                .into(),
            );
        }
        let report = app.diag.get("ReportPath").and_then(Value::as_str).unwrap_or("");
        if !report.is_empty() {
            col.push(desc(pal, format!("报告已保存：{report}")).into());
        }
    }
    card(pal, column(col).spacing(6).width(Length::Fill))
}

fn ec_scan_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let mut col: Vec<El<'a>> = vec![row![
        section_title(pal, "EC 只读扫描", pal.warn),
        Space::new().width(Length::Fill),
        btn(pal, "扫描 EC（只读）", Msg::Act(Act::EcScan)),
    ]
    .align_y(Alignment::Center)
    .into()];
    col.push(desc(pal, "只读扫描 EC RAM 0x8410–0x841F（固件版本 / 保留 / TSR1–TSR9），并宽扫 0x8000–0x85FF 与 0xC800–0xC8FF 的非零寄存器（约 4–10 秒，含风扇控制区；期间风扇控制会短暂排队），同时探测三种 EC 方法：CPUThermometer(22)、MaxFanSpeed(21)、RgbKeyboardStatus(10)。不写任何寄存器。").into());
    let scan = &app.ec_scan;
    if !scan.is_object() {
        col.push(desc(pal, "点击右上角「扫描 EC」开始；结果会列出每个地址的读数与含义，用于发现未文档化的温度通道。").into());
        return card(pal, column(col).spacing(6).width(Length::Fill));
    }
    let ready = scan.get("EcReady").and_then(Value::as_bool).unwrap_or(false);
    if !ready {
        let err = scan.get("EcError").and_then(Value::as_str).unwrap_or("");
        col.push(kv_colored(pal, "EC 访问", if err.is_empty() { "失败".to_string() } else { err.to_string() }, pal.danger));
    }
    if let Some(block) = scan.get("Block").and_then(Value::as_array) {
        for b in block {
            let addr = b.get("AddrHex").and_then(Value::as_str).unwrap_or("");
            let val = b.get("Value").and_then(Value::as_i64);
            let role = b.get("Role").and_then(Value::as_str).unwrap_or("");
            let cand = b.get("Candidate").and_then(Value::as_bool).unwrap_or(false);
            let val_txt = match val {
                Some(v) => format!("{v} (0x{:02X})", v & 0xFF),
                None => "读取失败".to_string(),
            };
            let mut r = row![
                text(addr.to_string()).size(11).color(pal.sub).width(Length::Fixed(58.0)),
                text(val_txt).size(11).color(if cand { pal.ok } else { pal.text }).width(Length::Fixed(96.0)),
                text(role.to_string()).size(11).color(pal.dim),
            ]
            .align_y(Alignment::Center);
            if cand {
                r = r.push(Space::new().width(6));
                r = r.push(text("→ 疑似温度".to_string()).size(11).color(pal.ok));
            }
            col.push(r.into());
        }
    }
    // 宽扫非零寄存器：新 daemon 才返回 Wide 字段；旧 daemon 无此字段则整段跳过
    if let Some(wide) = scan.get("Wide").and_then(Value::as_array) {
        let n = wide.len();
        if n == 0 {
            col.push(desc(pal, "宽扫未发现非零寄存器。").into());
        } else {
            col.push(
                desc(
                    pal,
                    format!("宽扫非零寄存器（{n} 项；0xC8xx 属风扇控制区，可能是 PWM 占空比 / 目标转速）"),
                )
                .into(),
            );
            let shown = n.min(160);
            // 每格等宽填充（4 列自适应卡片宽度）；末排不足 4 项时用空占位补齐，保证列对齐
            let cell = |w: Option<&Value>| -> El<'a> {
                match w {
                    Some(w) => {
                        let addr = w.get("AddrHex").and_then(Value::as_str).unwrap_or("");
                        let val = w.get("Value").and_then(Value::as_i64).unwrap_or(0);
                        text(format!("{addr}={val}")).size(11).color(pal.sub).width(Length::Fill).into()
                    }
                    None => Space::new().width(Length::Fill).into(),
                }
            };
            for chunk in wide[..shown].chunks(4) {
                col.push(
                    row![
                        cell(chunk.first()),
                        cell(chunk.get(1)),
                        cell(chunk.get(2)),
                        cell(chunk.get(3)),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center)
                    .into(),
                );
            }
            if n > shown {
                col.push(
                    desc(pal, format!("…另有 {} 项未显示（可在 jlcctl ec-scan 查看全部）", n - shown)).into(),
                );
            }
        }
    }
    let probe = |key: &str, err_key: &str, unit: &str| -> Option<String> {
        match scan.get(key).and_then(Value::as_i64) {
            Some(v) => Some(format!("{v}{unit}")),
            None => scan
                .get(err_key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|e| format!("失败：{e}")),
        }
    };
    col.push(
        desc(
            pal,
            format!(
                "EC 方法探测 · CPUThermometer(22)={} · TSR2/3/4/5={}/{}/{}/{} · TSR6/7/8/9={}/{}/{}/{} · MaxFanSpeed(21)={} · RgbKeyboardStatus(10)={} · SystemPerMode(8)={} · 风扇 CPU/GPU={}/{} RPM",
                probe("CpuThermometer", "CpuThermometerError", "°C").unwrap_or_else(|| "—".to_string()),
                scan.get("Tsr2").and_then(Value::as_i64).unwrap_or(-1),
                scan.get("Tsr3").and_then(Value::as_i64).unwrap_or(-1),
                scan.get("Tsr4").and_then(Value::as_i64).unwrap_or(-1),
                scan.get("Tsr5").and_then(Value::as_i64).unwrap_or(-1),
                scan.get("Tsr6").and_then(Value::as_i64).unwrap_or(-1),
                scan.get("Tsr7").and_then(Value::as_i64).unwrap_or(-1),
                scan.get("Tsr8").and_then(Value::as_i64).unwrap_or(-1),
                scan.get("Tsr9").and_then(Value::as_i64).unwrap_or(-1),
                scan.get("MaxFanSpeedRaw").and_then(Value::as_str).filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("失败：{}", scan.get("MaxFanSpeedError").and_then(Value::as_str).unwrap_or(""))),
                probe("KeyboardStatus", "KeyboardStatusError", "").unwrap_or_else(|| "—".to_string()),
                probe("SystemPerMode", "", "").unwrap_or_else(|| "—".to_string()),
                scan.get("FanCpuRpm").and_then(Value::as_i64).unwrap_or(0),
                scan.get("FanGpuRpm").and_then(Value::as_i64).unwrap_or(0),
            ),
        )
        .into(),
    );
    if let (Some(c), Some(f), Some(t)) = (
        scan.get("PowerLimitCspl").and_then(Value::as_i64),
        scan.get("PowerLimitFppt").and_then(Value::as_i64),
        scan.get("PowerLimitCtcl").and_then(Value::as_i64),
    ) {
        col.push(
            desc(
                pal,
                format!("EC 功耗/温度上限：持续功耗 CSPL {c} W · 短时功耗 FPPT {f} W · 临界温度 CTCL {t} ℃（寄存器 0x84F6–0x84F8，仅展示不改写）"),
            )
            .into(),
        );
    }
    card(pal, column(col).spacing(6).width(Length::Fill))
}

fn update_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let info = &app.update_info;
    let has_update = info.get("HasUpdate").and_then(Value::as_bool).unwrap_or(false);
    let latest = info.get("Latest").and_then(Value::as_str).unwrap_or("");
    let notes = info.get("Notes").and_then(Value::as_str).unwrap_or("");
    let size_mb = info.get("SizeMb").and_then(Value::as_f64).unwrap_or(0.0);
    let published = info.get("PublishedAt").and_then(Value::as_str).unwrap_or("");

    let mut col: Vec<El<'a>> = vec![
        row![
            section_title(pal, "软件更新", pal.ok),
            Space::new().width(Length::Fill),
            text(format!("当前 v{}", app.version)).size(11).color(pal.dim),
            Space::new().width(10),
            btn(pal, "检查更新", Msg::Act(Act::UpdateCheck)),
        ]
        .align_y(Alignment::Center)
        .into(),
        desc(pal, "同时通过 GitHub REST API 与 Release Atom 源两种方式检测新版本（各自带国内镜像兜底），可直接下载并静默安装（安装时程序会退出，完成后自动重新打开）。").into(),
    ];

    if app.installing || !app.update_progress.is_null() {
        let pr = &app.update_progress;
        let state = J::s(pr, "State");
        let pct = J::f(pr, "Percent") as f32;
        let downloaded = J::f(pr, "Downloaded");
        let total = J::f(pr, "Total");
        let msg = J::s(pr, "Message");
        if state != "idle" && (!msg.is_empty() || app.installing) {
            let state_txt = match state.as_str() {
                "launching" => "启动安装程序…",
                "done" => "安装程序已启动",
                "downloading" => "下载中",
                _ => "准备下载…",
            };
            let size_txt = if total > 0.0 {
                format!("{:.1} / {:.1} MB", downloaded / 1_048_576.0, total / 1_048_576.0)
            } else if downloaded > 0.0 {
                format!("已下载 {:.1} MB", downloaded / 1_048_576.0)
            } else {
                String::new()
            };
            col.push(
                row![
                    text(state_txt).size(11).color(pal.sub),
                    Space::new().width(Length::Fill),
                    text(format!("{size_txt}  {:.0}%", pct)).size(11).color(pal.dim),
                ]
                .align_y(Alignment::Center)
                .into(),
            );
            col.push(progress_bar(0.0..=100.0, pct.clamp(0.0, 100.0)).girth(Length::Fixed(6.0)).into());
        }
    }

    if info.is_object() {
        if has_update {
            col.push(
                row![
                    badge(pal, format!("发现新版本 {latest}"), pal.ok),
                    Space::new().width(8),
                    desc(pal, format!("{} MB · {}", size_mb, published.chars().take(10).collect::<String>())),
                    Space::new().width(Length::Fill),
                    btn_kind(pal, "更新", Msg::UpdateInstall(false), BtnKind::Accent, true),
                    Space::new().width(6),
                    btn(pal, "镜像更新", Msg::UpdateInstall(true)),
                ]
                .align_y(Alignment::Center)
                .into(),
            );
            if !notes.trim().is_empty() {
                col.push(
                    iced::widget::container(text(notes.to_string()).size(11).color(pal.sub))
                        .padding(10)
                        .width(Length::Fill)
                        .style(move |_| iced::widget::container::Style {
                            background: Some(pal.panel_hi.into()),
                            border: iced::Border { color: pal.border, width: 1.0, radius: 8.0.into() },
                            ..Default::default()
                        })
                        .into(),
                );
            }
        } else if info.get("Reachable").and_then(Value::as_bool).unwrap_or(false) {
            col.push(badge(pal, "已是最新版本", pal.ok).into());
        }
    }

    col.push(
        row![
            desc(pal, "开源地址"),
            Space::new().width(6),
            btn(
                pal,
                "GitHub 仓库",
                Msg::Act(Act::Call {
                    method: "SystemInfo.OpenUrl",
                    params: json!({ "url": "https://github.com/YFantasyXX/JiaoLongControl-F" }),
                }),
            ),
            Space::new().width(6),
            btn(
                pal,
                "查看 Release",
                Msg::Act(Act::Call {
                    method: "SystemInfo.OpenUrl",
                    params: json!({ "url": "https://github.com/YFantasyXX/JiaoLongControl-F/releases" }),
                }),
            ),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    card(pal, column(col).spacing(9).width(Length::Fill))
}

fn pawnio_card<'a>(pal: Pal) -> El<'a> {
    card(
        pal,
        column![
            section_title(pal, "PawnIO 驱动", pal.warn),
            desc(pal, "Ryzen SMU 功能需要 PawnIO 内核驱动。请从官网下载安装 PawnIO 后重启应用；安装完成后本软件会自动连接系统 PawnIO 服务。"),
            row![
                btn_kind(
                    pal,
                    "前往官网下载",
                    Msg::Act(Act::Call { method: "SystemInfo.OpenUrl", params: json!({ "url": "https://pawnio.eu/" }) }),
                    BtnKind::Accent,
                    true,
                ),
            ],
        ]
        .spacing(9)
        .width(Length::Fill),
    )
}

fn about_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    card(
        pal,
        column![
            section_title(pal, "关于", pal.accent2),
            kv(pal, "版本", app.version.clone()),
            kv(pal, "配置文件", app.config_path.clone()),
            kv(pal, "渲染器", "iced 0.14 · wgpu 硬件渲染（无 WebView / 无 JS 运行时）"),
            row![btn(pal, "重新加载配置与快照", Msg::RefreshAll)],
        ]
        .spacing(7)
        .width(Length::Fill),
    )
}

fn uninstall_card<'a>(pal: Pal) -> El<'a> {
    card(
        pal,
        column![
            section_title(pal, "卸载软件", pal.danger),
            row![
                desc(pal, "移除 JiaoLong Control 主程序、内核驱动服务与快捷方式（安装目录 config 下的配置与自适应学习数据会保留）。"),
                Space::new().width(Length::Fill),
                btn_danger(pal, "卸载 JiaoLong Control", Msg::ModalOpen(Modal::Confirm(ConfirmKind::Uninstall))),
            ]
            .align_y(Alignment::Center)
            .spacing(10),
        ]
        .spacing(9)
        .width(Length::Fill),
    )
}

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let items: Vec<El<'a>> = vec![
        page_title(pal, "系统设置", "管理 JiaoLongControl 的全局参数、自启动行为及显示偏好。"),
        cols2(
            vec![theme_card(app, pal), policy_cards(app, pal), diag_card(app, pal), ec_scan_card(app, pal)],
            vec![autostart_card(app, pal), thrm_card(app, pal), backup_card(app, pal), update_card(app, pal), pawnio_card(pal)],
        ),
        powerlink_card(app, pal),
        about_card(app, pal),
        uninstall_card(pal),
    ];
    scroll_col(pal, items, 14.0)
}
