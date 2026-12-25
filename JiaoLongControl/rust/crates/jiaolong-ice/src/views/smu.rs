//! Ryzen SMU 页：功耗/电流/温度/超频参数、Curve Optimizer（全核 + 分核）、单核超频、遥测。

use iced::widget::{Space, column, row, slider, text};
use iced::{Alignment, Length};
use serde_json::{json, Value};

use crate::app::{Act, App, Msg};
use crate::chart::{Sparkline, curve};
use crate::jcfg as J;
use crate::ui::*;
use crate::views::{cols2, scroll_col};

struct SmuItem {
    key: &'static str,
    label: &'static str,
    min: i32,
    max: i32,
    step: i32,
    unit: &'static str,
    method: &'static str,
    param: &'static str,
}

const POWER_ITEMS: &[SmuItem] = &[
    SmuItem { key: "StapmLimit", label: "STAPM 长期功耗上限", min: 0, max: 200, step: 1, unit: "W", method: "RyzenSmu.SetStapmLimit", param: "watts" },
    SmuItem { key: "StapmTime", label: "STAPM 时间窗口", min: 0, max: 3600, step: 30, unit: "s", method: "RyzenSmu.SetStapmTime", param: "seconds" },
    SmuItem { key: "FastLimit", label: "Fast 瞬时功耗上限", min: 0, max: 200, step: 1, unit: "W", method: "RyzenSmu.SetFastLimit", param: "watts" },
    SmuItem { key: "SlowLimit", label: "Slow 持续功耗上限", min: 0, max: 200, step: 1, unit: "W", method: "RyzenSmu.SetSlowLimit", param: "watts" },
    SmuItem { key: "SlowTime", label: "Slow 功耗时间窗口", min: 0, max: 3600, step: 30, unit: "s", method: "RyzenSmu.SetSlowTime", param: "seconds" },
    SmuItem { key: "PptLimitRsmu", label: "PPT 功耗限制 (RSMU)", min: 0, max: 200, step: 1, unit: "W", method: "RyzenSmu.SetPptLimitRsmu", param: "watts" },
];

const CURRENT_ITEMS: &[SmuItem] = &[
    SmuItem { key: "VrmCurrentMp1", label: "VRM 持续电流限制 (MP1)", min: 0, max: 300_000, step: 1000, unit: "mA", method: "RyzenSmu.SetVrmCurrentMp1", param: "milliamps" },
    SmuItem { key: "VrmCurrentRsmu", label: "VRM 持续电流限制 (RSMU)", min: 0, max: 300_000, step: 1000, unit: "mA", method: "RyzenSmu.SetVrmCurrentRsmu", param: "milliamps" },
    SmuItem { key: "EdcLimitMp1", label: "EDC 瞬间电流限制 (MP1)", min: 0, max: 300_000, step: 1000, unit: "mA", method: "RyzenSmu.SetEdcLimitMp1", param: "milliamps" },
    SmuItem { key: "EdcLimitRsmu", label: "EDC 瞬间电流限制 (RSMU)", min: 0, max: 300_000, step: 1000, unit: "mA", method: "RyzenSmu.SetEdcLimitRsmu", param: "milliamps" },
];

const THERMAL_ITEMS: &[SmuItem] = &[
    SmuItem { key: "TempLimitMp1", label: "温度墙限制 (MP1)", min: 40, max: 115, step: 1, unit: "℃", method: "RyzenSmu.SetTempLimitMp1", param: "celsius" },
    SmuItem { key: "TempLimitRsmu", label: "温度墙限制 (RSMU)", min: 40, max: 115, step: 1, unit: "℃", method: "RyzenSmu.SetTempLimitRsmu", param: "celsius" },
];

const CLOCK_ITEMS: &[SmuItem] = &[
    SmuItem { key: "PboScalar", label: "PBO 倍率上限选择", min: 1, max: 10, step: 1, unit: "x", method: "RyzenSmu.SetPboScalar", param: "value" },
    SmuItem { key: "OcClk", label: "超频核心频率偏移", min: -500, max: 500, step: 25, unit: "MHz", method: "RyzenSmu.SetOcClk", param: "mhz" },
    SmuItem { key: "OcVolt", label: "超频核心电压设定", min: 0, max: 1550, step: 5, unit: "mV", method: "RyzenSmu.SetOcVolt", param: "millivolts" },
];

fn item<'a>(app: &'a App, pal: Pal, it: &'static SmuItem) -> El<'a> {
    let val = J::iv(&app.cfg, &format!("Smu.{}", it.key));
    let boot = J::arr(&app.cfg, "Smu.BootApplyItems")
        .iter()
        .any(|x| x.as_str() == Some(it.key));
    let step = it.step.max(1);
    let hi = ((it.max - it.min + step - 1) / step).max(1);
    let clamped = val.clamp(it.min, it.max);
    let idx = ((clamped - it.min) / step).min(hi);
    column![
        row![
            text(it.label.to_string()).size(12).color(pal.sub),
            Space::new().width(Length::Fill),
            text(format!("{clamped} {}", it.unit)).size(12).color(pal.text),
            Space::new().width(Length::Fixed(10.0)),
            check(pal, boot, "开机", Msg::SmuBoot(it.key, !boot)),
            Space::new().width(Length::Fixed(6.0)),
            btn(
                pal,
                "应用",
                Msg::Act(Act::Call { method: it.method, params: json!({ it.param: clamped }) }),
            ),
        ]
        .align_y(Alignment::Center),
        slider(0..=hi, idx, move |v: i32| Msg::Cfg(format!("Smu.{}", it.key), json!((it.min + v * step).min(it.max))))
            .step(1)
            .width(Length::Fill),
    ]
    .spacing(4)
    .into()
}

fn group_card<'a>(app: &'a App, pal: Pal, title: &'a str, items: &'static [SmuItem], accent: iced::Color) -> El<'a> {
    let mut col: Vec<El<'a>> = vec![section_title(pal, title, accent)];
    for it in items {
        col.push(item(app, pal, it));
        col.push(gap(2.0));
    }
    card(pal, column(col).spacing(8).width(Length::Fill))
}

fn telemetry_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let s = &app.snap;
    let vrm = &app.vrm_tel;
    let vrm_ok = vrm.get("Supported").and_then(Value::as_bool).unwrap_or(false);
    let mut col: Vec<El<'a>> = vec![
        section_title(pal, "实时遥测", pal.ok),
        row![
            metric(pal, "PPT 功耗", format!("{:.1}", s.cpu_power), "W"),
            Space::new().width(Length::Fill),
            metric(pal, "温度", temp_s(s.cpu_temp), "°C"),
            Space::new().width(Length::Fill),
            metric(pal, "频率", format!("{:.0}", s.cpu_freq), "MHz"),
            Space::new().width(Length::Fill),
            metric(pal, "负载", format!("{:.0}", s.cpu_usage), "%"),
        ]
        .into(),
        curve(
            Sparkline::new(
                app.hist.smu_ppt.slice().iter().copied(),
                0.0,
                120.0,
                pal.accent2,
                pal.accent2.scale_alpha(0.16),
                pal.grid,
            )
            .axes("W", pal.dim),
            72.0
        )
        .into(),
        curve(
            Sparkline::new(
                app.hist.smu_temp.slice().iter().copied(),
                20.0,
                105.0,
                pal.warn,
                pal.warn.scale_alpha(0.16),
                pal.grid,
            )
            .axes("°C", pal.dim),
            72.0
        )
        .into(),
        desc(pal, "上：PPT 功耗 (W)　下：温度 (°C)"),
    ];
    if vrm_ok {
        col.push(kv(pal, "VRM 温度（VDD / SOC / MISC）", format!(
            "{:.1} / {:.1} / {:.1} °C",
            J::f(vrm, "VddTemp"), J::f(vrm, "SocTemp"), J::f(vrm, "MiscTemp")
        )).into());
    } else {
        let err = vrm.get("Error").and_then(Value::as_str).unwrap_or("表未初始化");
        col.push(desc(pal, format!("VRM 遥测不可用：{err}")).into());
    }
    card(pal, column(col).spacing(8).width(Length::Fill))
}

fn die_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let info = &app.cpu_info;
    let name = info.get("Name").and_then(Value::as_str).unwrap_or("AMD Ryzen");
    let cores = info.get("Cores").and_then(Value::as_i64).unwrap_or(0);
    let threads = info.get("Threads").and_then(Value::as_i64).unwrap_or(0);
    card(
        pal,
        column![
            section_title(pal, "Ryzen 芯片架构", pal.accent),
            kv(pal, "处理器", name),
            kv(pal, "核心 / 线程", format!("{cores} / {threads}")),
            kv(pal, "物理核心数", format!("{}", app.phys_cores)),
            kv(pal, "Curve Optimizer", format!("全核 {} · 分核独立", J::iv(&app.cfg, "Smu.CurveOptimizerAll"))),
            desc(pal, "Curve Optimizer 负值为降压（温度更低），正值为超频。分核数值在下方矩阵中逐核应用。"),
        ]
        .spacing(7)
        .width(Length::Fill),
    )
}

fn clocks_footer<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let _ = app;
    row![
        btn_ok(pal, "启用超频", Msg::Act(Act::Call { method: "RyzenSmu.EnableOc", params: json!({}) })),
        Space::new().width(8),
        btn_danger(pal, "禁用超频", Msg::Act(Act::Call { method: "RyzenSmu.DisableOc", params: json!({}) })),
    ]
    .align_y(Alignment::Center)
    .into()
}

fn curve_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let all = J::iv(&app.cfg, "Smu.CurveOptimizerAll");
    let n = app.smu_co.len().max(1);
    let mut col: Vec<El<'a>> = vec![
        section_title(pal, "Curve Optimizer 曲线优化", pal.warn),
        row![
            text("All Core Offset（全核心偏移量）").size(12).color(pal.sub),
            Space::new().width(Length::Fill),
            text(format!("{all}")).size(12).color(pal.text),
            Space::new().width(8),
            btn(
                pal,
                "应用",
                Msg::Act(Act::Call {
                    method: "RyzenSmu.SetCurveOptimizerAll",
                    params: json!({ "value": all }),
                }),
            ),
        ]
        .align_y(Alignment::Center)
        .into(),
        slider(-100..=100, all.clamp(-100, 100), |v| Msg::Cfg("Smu.CurveOptimizerAll".to_string(), json!(v)))
            .step(1)
            .width(Length::Fill)
            .into(),
        gap(4.0),
        row![
            text("分核心偏移矩阵").size(12).color(pal.text),
            Space::new().width(Length::Fill),
            btn(pal, "−", Msg::SmuCoreAdjust(-1)),
            Space::new().width(4),
            text(format!("{} 核", app.phys_cores)).size(11).color(pal.dim),
            Space::new().width(4),
            btn(pal, "+", Msg::SmuCoreAdjust(1)),
        ]
        .align_y(Alignment::Center)
        .into(),
    ];

    // 每核一行：保证窄窗口下滑条可用宽度
    for i in 0..n {
        let v = app.smu_co.get(i).copied().unwrap_or(0);
        col.push(
            row![
                text(format!("CORE {i:02}")).size(11).color(pal.dim).width(Length::Fixed(58.0)),
                slider(-50..=50, v.clamp(-50, 50), move |nv| Msg::SmuCoDraft(i, nv))
                    .step(1)
                    .width(Length::Fill),
                text(format!("{v:>4}")).size(11).color(pal.text).width(Length::Fixed(36.0)),
                btn(pal, "✓", Msg::SmuCoApply(i)),
            ]
            .align_y(Alignment::Center)
            .spacing(6)
            .into(),
        );
    }
    col.push(gap(4.0));
    col.push(
        row![
            desc(pal, "分核数值仅在点击 ✓ 时写入 SMU 并保存配置（开机自启使用已保存值）。"),
        ]
        .into(),
    );
    card(pal, column(col).spacing(7).width(Length::Fill))
}

fn per_core_oc_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let n = app.smu_oc.len().max(1);
    let mut col: Vec<El<'a>> = vec![
        section_title(pal, "Per Core OC Clocks（单核超频限制）", pal.accent),
        desc(pal, "逐核写入 OC 频率上限；应用前请先在「时钟与超频」面板启用超频。"),
    ];
    for i in 0..n {
        let v = app.smu_oc.get(i).copied().unwrap_or(0);
        col.push(
            row![
                text(format!("CORE {i:02}")).size(11).color(pal.dim).width(Length::Fixed(58.0)),
                slider(0..=40, (v / 25).clamp(0, 40), move |nv| Msg::SmuOcDraft(i, nv * 25))
                    .step(1)
                    .width(Length::Fill),
                text(format!("{v:>4}")).size(11).color(pal.text).width(Length::Fixed(38.0)),
                btn(
                    pal,
                    "✓",
                    Msg::Act(Act::Call {
                        method: "RyzenSmu.SetPerCoreOcClk",
                        params: json!({ "coreIdx": i, "mhz": v }),
                    }),
                ),
            ]
            .align_y(Alignment::Center)
            .spacing(6)
            .into(),
        );
    }
    card(pal, column(col).spacing(7).width(Length::Fill))
}

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let clocks = card(
        pal,
        column![
            group_inner(app, pal, "时钟与超频 (Clocks & OC)", CLOCK_ITEMS, pal.accent2),
            gap(6.0),
            clocks_footer(app, pal),
        ]
        .spacing(6)
        .width(Length::Fill),
    );

    let items: Vec<El<'a>> = vec![
        page_title(pal, "Ryzen SMU", "高级电源、电流及温度限制调整 (AMD Ryzen 平台专用)"),
        cols2(
            vec![
                die_card(app, pal),
                group_card(app, pal, "功耗限制 (Power Limits)", POWER_ITEMS, pal.accent2),
                group_card(app, pal, "温度控制 (Thermal Control)", THERMAL_ITEMS, pal.danger),
                curve_card(app, pal),
            ],
            vec![
                telemetry_card(app, pal),
                group_card(app, pal, "电流限制 (Current Limits)", CURRENT_ITEMS, pal.accent),
                clocks,
                per_core_oc_card(app, pal),
            ],
        ),
    ];
    scroll_col(pal, items, 14.0)
}

fn group_inner<'a>(app: &'a App, pal: Pal, title: &'a str, items: &'static [SmuItem], color: iced::Color) -> El<'a> {
    let mut col: Vec<El<'a>> = vec![section_title(pal, title, color)];
    for it in items {
        col.push(item(app, pal, it));
        col.push(gap(2.0));
    }
    column(col).spacing(8).width(Length::Fill).into()
}
