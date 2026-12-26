//! 图形处理器页：实时监控、显卡信息、输出模式、常规频率范围锁定、高级超频（V/F 偏移）。

use iced::widget::{Space, column, row, text};
use iced::{Alignment, Length};
use serde_json::json;

use crate::app::{Act, App, Msg};
use crate::chart::{Sparkline, curve};
use crate::jcfg as J;
use crate::ui::*;
use crate::views::{cols2, scroll_col};

fn monitor_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let s = &app.snap;
    card(
        pal,
        column![
            section_title(pal, "实时监控", pal.accent),
            row![
                metric(pal, "GPU 使用率", format!("{:.0}", s.gpu_util), "%"),
                Space::new().width(Length::Fill),
                metric(pal, "显存使用率", format!("{:.0}", s.gpu_mem_util), "%"),
                Space::new().width(Length::Fill),
                metric(pal, "核心频率", format!("{:.0}", s.gpu_core_clk), "MHz"),
                Space::new().width(Length::Fill),
                metric(pal, "显存频率", format!("{:.0}", s.gpu_mem_clk), "MHz"),
                Space::new().width(Length::Fill),
                metric(pal, "温度", temp_s(s.gpu_temp), "°C"),
                Space::new().width(Length::Fill),
                metric(pal, "风扇", rpm_s(s.gpu_fan_rpm), "RPM"),
            ],
            curve(
                Sparkline::new(
                    app.hist.gpu_usage.slice().iter().copied(),
                    0.0,
                    100.0,
                    pal.accent2,
                    pal.accent2.scale_alpha(0.16),
                    pal.grid,
                )
                .axes("%", pal.dim),
                80.0
            ),
            curve(
                Sparkline::new(
                    app.hist.gpu_temp.slice().iter().copied(),
                    20.0,
                    105.0,
                    pal.ok,
                    pal.ok.scale_alpha(0.16),
                    pal.grid,
                )
                .axes("°C", pal.dim),
                80.0
            ),
        ]
        .spacing(8)
        .width(Length::Fill),
    )
}

fn info_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let s = &app.snap;
    card(
        pal,
        column![
            section_title(pal, "显卡信息", pal.accent2),
            kv(pal, "型号", s.gpu_name.clone()),
            kv(pal, "驱动版本", s.gpu_driver.clone()),
            kv(pal, "显存", format!("{}（{:.0} / {:.0} MiB）", s.gpu_mem_total_txt, s.gpu_mem_used, s.gpu_mem_total_mb)),
            kv(pal, "位宽", s.gpu_bus_width.clone()),
            kv(pal, "核心 / 显存频率", format!("{:.0} / {:.0} MHz", s.gpu_core_clk, s.gpu_mem_clk)),
            kv(pal, "驱动最大频率", format!("{} / {} MHz", s.max_sm_mhz, s.max_mem_mhz)),
            kv(pal, "功耗", format!("{:.1} / {:.0} W", s.gpu_power, s.gpu_power_limit)),
            kv(pal, "温度 / 风扇", format!("{} °C · {} RPM ({}%)", temp_s(s.gpu_temp), rpm_s(s.gpu_fan_rpm), pct_s(s.gpu_fan_pct))),
            kv(pal, "P-State / PCIe", format!("P{} · Gen{} x{}", s.gpu_pstate, s.pcie_gen, s.pcie_width)),
            kv(pal, "节流原因", if s.gpu_throttle.is_empty() { "无".to_string() } else { s.gpu_throttle.clone() }),
        ]
        .spacing(6)
        .width(Length::Fill),
    )
}

fn mode_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    card(
        pal,
        column![
            section_title(pal, "显卡输出模式", pal.warn),
            row![
                pill(
                    pal,
                    "混合输出",
                    app.gpu_mode == 0,
                    Msg::Act(Act::Call { method: "GPU.Set", params: json!({ "mode": 0 }) }),
                ),
                Space::new().width(8),
                pill(
                    pal,
                    "独显直连（重启生效）",
                    app.gpu_mode == 1,
                    Msg::Act(Act::Call { method: "GPU.Set", params: json!({ "mode": 1 }) }),
                ),
            ],
            desc(pal, "独显直连：强制渲染与视频输出始终走独立显卡，切换后需要重启电脑。"),
        ]
        .spacing(9)
        .width(Length::Fill),
    )
}

fn normal_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let g = &app.gpu_normal;
    let rc = app.gpu_range_core;
    let rm = app.gpu_range_mem;
    let cstep = if rc.1 - rc.0 > 1500 { 50 } else { 10 };
    let mstep = if rm.1 - rm.0 > 3000 { 100 } else { 50 };
    let mut col: Vec<El<'a>> = vec![
        section_title(pal, "常规频率设置（范围锁定）", pal.accent),
        desc(pal, format!(
            "驱动范围：核心 {}~{} MHz，显存 {}~{} MHz。滑条右端 = 不封顶（自动跟随驱动上限）。",
            rc.0, rc.1, rm.0, rm.1
        )).into(),
        slider_row(pal, "GPU 最低频率", rc.0, rc.1, g.core_min, cstep, "MHz", |v| Msg::GpuNormal(0, v)).into(),
        slider_row(pal, "GPU 最高频率", rc.0, rc.1, g.core_max, cstep, "MHz", |v| Msg::GpuNormal(1, v)).into(),
        slider_row(pal, "显存最低频率", rm.0, rm.1, g.mem_min, mstep, "MHz", |v| Msg::GpuNormal(2, v)).into(),
        slider_row(pal, "显存最高频率", rm.0, rm.1, g.mem_max, mstep, "MHz", |v| Msg::GpuNormal(3, v)).into(),
        gap(4.0),
        row![
            btn_kind(pal, "应用", Msg::ApplyGpuNormal, BtnKind::Accent, true),
            Space::new().width(8),
            btn(pal, "恢复默认", Msg::ResetGpuNormal),
        ]
        .align_y(Alignment::Center)
        .into(),
    ];
    if !app.gpu_range_loaded {
        col.insert(1, desc(pal, "正在读取驱动频率范围…").into());
    }
    card(pal, column(col).spacing(9).width(Length::Fill))
}

fn advanced_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let a = &app.gpu_adv;
    let st = &app.curve_status;
    let caps = &app.curve_caps;
    let supported = caps.get("Supported").and_then(|v| v.as_bool()).unwrap_or(true);
    let reason = caps.get("Reason").and_then(|v| v.as_str()).unwrap_or("");
    let cmin = J::iv(st, "CoreOffsetMinMhz");
    let cmax = J::iv(st, "CoreOffsetMaxMhz");
    let (cmin, cmax) = if cmax > cmin { (cmin, cmax) } else { (-250, 250) };
    let mmin = J::iv(st, "MemoryOffsetMinMhz");
    let mmax = J::iv(st, "MemoryOffsetMaxMhz");
    let (mmin, mmax) = if mmax > mmin { (mmin, mmax) } else { (0, 1500) };
    let op = st.get("OperatingPoint").cloned().unwrap_or(serde_json::Value::Null);
    let op_txt = if op.is_object() {
        format!("{} mV @ {} MHz", J::iv(&op, "Mv"), J::iv(&op, "Mhz"))
    } else {
        "—".to_string()
    };
    // 应用后 45 秒回读驱动偏移的校验状态：Some(true)=驱动保持偏移，Some(false)=不一致已回滚
    let (verify_txt, verify_col) = match app.gpu_verified {
        Some(true) => ("已验证 · 驱动保持偏移", pal.ok),
        Some(false) => ("验证失败", pal.danger),
        None if a.core_off == 0 && a.mem_off == 0 => ("默认偏移 · 未应用", pal.dim),
        None => ("应用后 45 秒自动校验", pal.dim),
    };
    let mut col: Vec<El<'a>> = vec![
        section_title(pal, "高级超频（V/F 频率偏移）", pal.accent2),
        row![
            badge(
                pal,
                if supported { "曲线调校已就绪" } else { "曲线调校不可用" },
                if supported { pal.ok } else { pal.danger },
            ),
            Space::new().width(Length::Fill),
            desc(pal, if reason.is_empty() { String::new() } else { reason.to_string() }),
        ]
        .align_y(Alignment::Center)
        .into(),
        kv(pal, "当前偏移", format!("核心 {} MHz · 显存 {} MHz", J::iv(st, "CoreOffsetMhz"), J::iv(st, "MemoryOffsetMhz"))),
        row![
            text("验证状态").size(12).color(pal.sub),
            Space::new().width(Length::Fill),
            badge(pal, verify_txt, verify_col),
        ]
        .align_y(Alignment::Center)
        .into(),
        kv(pal, "显存基准频率", format!("{} MHz", J::iv(st, "BaseMemoryClockMhz"))),
        kv(pal, "工作点", op_txt),
        kv(pal, "NVML 最大 SM 频率", format!("{} MHz", J::iv(st, "NvmlMaxSmClockMhz"))),
        row![
            text("预设").size(11).color(pal.dim),
            Space::new().width(Length::Fixed(8.0)),
            column![
                row![
                    pill(pal, "省电 -100/-200", a.core_off == -100 && a.mem_off == -200, Msg::GpuPreset(-100, -200)),
                    Space::new().width(Length::Fixed(6.0)),
                    pill(pal, "默认 0/0", a.core_off == 0 && a.mem_off == 0, Msg::GpuPreset(0, 0)),
                ]
                .width(Length::Fill),
                row![
                    pill(pal, "轻度 +50/+100", a.core_off == 50 && a.mem_off == 100, Msg::GpuPreset(50, 100)),
                    Space::new().width(Length::Fixed(6.0)),
                    pill(pal, "均衡 +100/+200", a.core_off == 100 && a.mem_off == 200, Msg::GpuPreset(100, 200)),
                ]
                .width(Length::Fill),
                row![
                    pill(pal, "激进 +150/+300", a.core_off == 150 && a.mem_off == 300, Msg::GpuPreset(150, 300)),
                    Space::new().width(Length::Fixed(6.0)),
                    Space::new().width(Length::Fill),
                ]
                .width(Length::Fill),
            ]
            .spacing(6)
            .width(Length::Fill),
        ]
        .align_y(Alignment::Center)
        .into(),
        slider_row(pal, "核心偏移", cmin, cmax, a.core_off, 5, "MHz", |v| Msg::GpuAdv(0, v)).into(),
        slider_row(pal, "显存偏移", mmin, mmax, a.mem_off, 10, "MHz", |v| Msg::GpuAdv(1, v)).into(),
        gap(4.0),
        row![
            btn_kind(pal, "应用偏移", Msg::ApplyGpuAdv, BtnKind::Accent, true),
            Space::new().width(8),
            btn(pal, "重置偏移", Msg::ResetGpuAdv),
        ]
        .align_y(Alignment::Center)
        .into(),
        desc(pal, "高级超频只修改核心/显存频率偏移，不影响常规范围锁定；如与范围锁定同时使用，以最后应用的设置为准。应用后 45 秒自动回读驱动偏移做校验，若驱动未保持该偏移会自动回滚默认并提示。预设只是起点，可按需微调后再应用。"),
    ];
    if !supported {
        col.push(desc(pal, "驱动可能已桩化 V/F 曲线接口，偏移应用可能失败。").into());
    }
    card(pal, column(col).spacing(9).width(Length::Fill))
}

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let tab_card = card(
        pal,
        column![
            row![
                pill(
                    pal,
                    "常规设置",
                    !app.gpu_tab_adv,
                    Msg::GpuTab(false),
                ),
                Space::new().width(8),
                pill(
                    pal,
                    "高级超频",
                    app.gpu_tab_adv,
                    Msg::GpuTab(true),
                ),
            ],
            if app.gpu_tab_adv { advanced_card(app, pal) } else { normal_card(app, pal) },
        ]
        .spacing(10)
        .width(Length::Fill),
    );

    let items: Vec<El<'a>> = vec![
        page_title(pal, "GPU 设置", "实时监控 · 频率范围锁定 · 高级超频 · 独显直连"),
        monitor_card(app, pal),
        cols2(vec![info_card(app, pal), mode_card(app, pal)], vec![tab_card]),
    ];
    scroll_col(pal, items, 14.0)
}
