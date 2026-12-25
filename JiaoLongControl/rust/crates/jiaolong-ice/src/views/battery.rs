//! 电池页：充电阈值（EC 0x48 原生阈值）、健康度、充电功率曲线、EC 诊断。

use iced::widget::{Space, column, row, text};
use iced::{Alignment, Length};
use serde_json::{Value, json};

use crate::app::{Act, App, Msg};
use crate::chart::xy;
use crate::jcfg as J;
use crate::ui::*;
use crate::views::{cols2, scroll_col};

fn status_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let s = &app.bat_status;
    let available = J::b(s, "Available");
    let poisoned = J::b(s, "Poisoned");
    let mode = J::iv(s, "Mode");
    let paused = J::b(s, "Paused");
    let full_once = J::b(s, "FullChargeOnceActive");
    let soc = {
        let w = J::iv(s, "WindowsSoc");
        if w >= 0 { w } else { J::iv(s, "Soc") }
    };
    let ac = J::b(s, "AcOnline");
    let mode_txt = match mode {
        0x48 => "阈值已启用（固件原生）",
        0x02 => {
            if paused {
                "充电已暂停（固件策略态）"
            } else {
                "固件策略态"
            }
        }
        0x00 => "默认充电",
        _ => "未知",
    };
    let charge_txt = if paused {
        "已暂停充电"
    } else if full_once {
        "充满一次中"
    } else if J::b(s, "Charging") {
        "充电中"
    } else if J::b(s, "Discharging") {
        "放电中"
    } else {
        "未充放电"
    };
    let mut col: Vec<El<'a>> = vec![
        row![
            section_title(pal, "电池充电阈值（EC 0x48 固件原生）", pal.ok),
            Space::new().width(Length::Fill),
            badge(
                pal,
                if available { mode_txt } else { "未就绪" },
                if available { pal.ok } else { pal.warn },
            ),
        ]
        .align_y(Alignment::Center)
        .into(),
        row![
            text(format!("{soc}")).size(38).color(pal.text),
            text(" %").size(13).color(pal.sub),
            Space::new().width(Length::Fill),
            text(charge_txt).size(12).color(if paused { pal.warn } else { pal.ok }),
        ]
        .align_y(Alignment::End)
        .into(),
        bar_fill(pal, soc as f32),
        kv(pal, "供电", if ac { "已接通电源".to_string() } else { "电池供电".to_string() }),
        kv(pal, "阈值区间", format!("{}% ~ {}%", J::iv(s, "NativeLow"), J::iv(s, "NativeHigh"))),
        kv(pal, "固件状态", format!("Mode=0x{:02X} · State=0x{:02X} · Sub=0x{:02X}", mode, J::iv(s, "State"), J::iv(s, "NativeSubstate"))),
        kv(pal, "EC 适配器", {
            let t = J::iv(s, "AcType");
            if t < 0 { "未识别".to_string() } else { format!("0x{t:02X}") }
        }),
        kv(pal, "固件版本", J::s(s, "FirmwareVersion")),
        kv(pal, "关机标志 0x83C1", if J::b(s, "ShutdownFlag") { "已置位".to_string() } else { "未置位".to_string() }),
    ];
    if poisoned {
        col.push(desc(pal, format!("EC 通道已锁定：{}", J::s(s, "PoisonReason"))).into());
    }
    if !J::s(s, "Error").is_empty() {
        col.push(desc(pal, format!("错误：{}", J::s(s, "Error"))).into());
    }
    if full_once {
        col.push(desc(pal, format!(
            "「充满一次」进行中：临时取消阈值 {}% ~ {}%，充满后自动恢复。",
            J::iv(s, "FullChargeOnceLow"), J::iv(s, "FullChargeOnceHigh")
        )).into());
    }
    card(pal, column(col).spacing(7).width(Length::Fill))
}

fn threshold_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let s = &app.bat_status;
    let available = J::b(s, "Available");
    let poisoned = J::b(s, "Poisoned");
    let ac = J::b(s, "AcOnline");
    let allow_write = J::b(&app.cfg, "Battery.AllowWrite");
    let allow_init = J::b(&app.cfg, "Battery.AllowInitialDischarge");
    let guard = J::b(&app.cfg, "Battery.GuardEnabled");
    let low = app.bat_low;
    let high = app.bat_high;
    let valid = low >= 1 && high <= 100 && low < high;
    let can_enable = available && !poisoned && allow_write && valid && ac;
    let can_restore = available && J::iv(s, "Mode") != 0;

    let mut en_cfg = app.cfg.clone();
    J::set(&mut en_cfg, "Battery.Low", json!(low));
    J::set(&mut en_cfg, "Battery.High", json!(high));

    let mut col: Vec<El<'a>> = vec![
        section_title(pal, "阈值设置", pal.accent),
        toggle(
            pal,
            allow_write,
            "允许写入 EC（默认关闭；开启后可启用/修改阈值）",
            Msg::Cfg("Battery.AllowWrite".to_string(), json!(!allow_write)),
        ).into(),
        slider_row(pal, "停止充电上限", 2, 100, high, 1, "%", |v| Msg::BatDraft(true, v)).into(),
        slider_row(pal, "恢复充电下限", 1, 99, low, 1, "%", |v| Msg::BatDraft(false, v)).into(),
        row![
            text("预设：").size(11).color(pal.dim),
            preset_btn(pal, "60~80", 60, 80),
            Space::new().width(6),
            preset_btn(pal, "40~60", 40, 60),
            Space::new().width(6),
            preset_btn(pal, "50~80", 50, 80),
            Space::new().width(6),
            preset_btn(pal, "80~90", 80, 90),
        ]
        .align_y(Alignment::Center)
        .into(),
        toggle(
            pal,
            allow_init,
            "允许高电量（≥上限）时写入阈值",
            Msg::Cfg("Battery.AllowInitialDischarge".to_string(), json!(!allow_init)),
        ).into(),
        toggle(
            pal,
            guard,
            "阈值守护（阈值被重置时自动重新启用）",
            Msg::Cfg("Battery.GuardEnabled".to_string(), json!(!guard)),
        ).into(),
    ];

    let hint = if poisoned {
        "EC 通道已锁定，请先重置通道".to_string()
    } else if !allow_write {
        "先打开「允许写入 EC」".to_string()
    } else if !valid {
        "需满足 0 < 下限 < 上限 ≤ 100".to_string()
    } else if available && !ac {
        "请接通电源后再启用".to_string()
    } else {
        format!("当前计划：{low}% ~ {high}%（写入前会再次校验，失败不会自动重试）")
    };
    col.push(desc(pal, hint).into());

    let enable_btn: El<'a> = if can_enable {
        btn_kind(
            pal,
            "启用 / 更新阈值",
            Msg::Act(Act::BatEnable { cfg: en_cfg, low, high, allow_initial: allow_init }),
            BtnKind::Accent,
            true,
        )
    } else {
        btn(
            pal,
            "启用 / 更新阈值",
            Msg::Act(Act::BatEnable { cfg: en_cfg, low, high, allow_initial: allow_init }),
        )
    };
    col.push(
        row![
            enable_btn,
            Space::new().width(8),
            btn(pal, "暂停充电", Msg::Act(Act::BatCall("Battery.Pause", json!({})))),
            Space::new().width(8),
            btn(pal, "恢复充电", Msg::Act(Act::BatCall("Battery.Resume", json!({})))),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    col.push(
        row![
            btn(pal, "充满一次", Msg::Act(Act::BatCall("Battery.ChargeToFullOnce", json!({})))),
            Space::new().width(8),
            btn(pal, "取消「充满一次」", Msg::CancelFullOnceConfirm),
            Space::new().width(8),
            btn_warn(pal, "重置 EC 通道", Msg::Act(Act::BatCall("Battery.ResetChannel", json!({})))),
            Space::new().width(8),
            if can_restore {
                btn(pal, "恢复默认充电", Msg::Act(Act::BatCall("Battery.Disable", json!({}))))
            } else {
                btn(pal, "恢复默认充电", Msg::Act(Act::BatCall("Battery.Disable", json!({}))))
            },
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    if J::b(&app.cfg, "Battery.GuardEnabled") {
        let msg = J::s(s, "GuardLastMessage");
        if !msg.is_empty() {
            col.push(kv(pal, "守护最近状态", format!("{msg} · {}", J::s(s, "GuardLastUtc"))).into());
        }
    }
    card(pal, column(col).spacing(9).width(Length::Fill))
}

fn preset_btn<'a>(pal: Pal, label: &'a str, l: i32, h: i32) -> El<'a> {
    btn(pal, label, Msg::BatPreset(l, h))
}

fn health_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let h = &app.bat_health;
    let supported = h.get("Supported").and_then(Value::as_bool).unwrap_or(false);
    if !supported {
        let err = h.get("Error").and_then(Value::as_str).unwrap_or("系统未提供电池健康数据");
        return card(
            pal,
            column![
                section_title(pal, "电池健康度", pal.accent2),
                desc(pal, err.to_string()),
            ]
            .spacing(7)
            .width(Length::Fill),
        );
    }
    let designed = h.get("DesignedCapacityMwh").and_then(Value::as_u64).unwrap_or(0);
    let full = h.get("FullChargedCapacityMwh").and_then(Value::as_u64).unwrap_or(0);
    let raw = h.get("RawFullChargedCapacityMwh").and_then(Value::as_u64).unwrap_or(0);
    let pct = h.get("HealthPercent").and_then(Value::as_i64).unwrap_or(-1);
    let cycles = h.get("CycleCount").and_then(Value::as_i64).unwrap_or(-1);
    let volt = h.get("VoltageMv").and_then(Value::as_i64).unwrap_or(0);
    let c_rate = h.get("ChargeRateMw").and_then(Value::as_i64).unwrap_or(0);
    let d_rate = h.get("DischargeRateMw").and_then(Value::as_i64).unwrap_or(0);
    let rate_txt = if c_rate > 0 {
        format!("充电 {:.1} W", c_rate as f64 / 1000.0)
    } else if d_rate > 0 {
        format!("放电 {:.1} W", d_rate as f64 / 1000.0)
    } else {
        "0.0 W".to_string()
    };
    let hc = if pct >= 85 { pal.ok } else if pct >= 70 { pal.warn } else { pal.danger };
    card(
        pal,
        column![
            section_title(pal, "电池健康度", pal.accent2),
            row![
                text(if pct >= 0 { format!("{pct}") } else { String::from("--") }).size(32).color(hc),
                text(" %").size(12).color(pal.sub),
                Space::new().width(Length::Fill),
                text(rate_txt).size(12).color(pal.sub),
            ]
            .align_y(Alignment::End),
            bar_fill(pal, if pct >= 0 { pct as f32 } else { 0.0 }),
            kv(pal, "满充 / 设计容量", format!("{:.1} / {:.1} Wh", full as f64 / 1000.0, designed as f64 / 1000.0)),
            kv(pal, "当前读数", format!("{:.1} Wh", raw as f64 / 1000.0)),
            kv(pal, "循环次数", if cycles >= 0 { format!("{cycles}") } else { "—".to_string() }),
            kv(pal, "电压", format!("{:.2} V", volt as f64 / 1000.0)),
            desc(pal, "估算值 = 满充容量 ÷ 出厂设计容量，不是实际寿命；满充容量由电量计动态学习，充满至 100% 并静置 1~2 小时后读数更准。"),
        ]
        .spacing(7)
        .width(Length::Fill),
    )
}

fn power_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let ph = &app.bat_power;
    let items = ph.get("Items").and_then(Value::as_array).cloned().unwrap_or_default();
    let win = app.bat_power_win;
    let mut col: Vec<El<'a>> = vec![
        section_title(pal, "充电功率 / 电流曲线", pal.warn),
        row![
            for_win(pal, 5, win),
            Space::new().width(6),
            for_win(pal, 10, win),
            Space::new().width(6),
            for_win(pal, 30, win),
            Space::new().width(6),
            for_win(pal, 60, win),
        ]
        .align_y(Alignment::Center)
        .into(),
    ];
    if items.is_empty() {
        col.push(desc(pal, "暂无采样（WMI 采样间隔约数秒，插电/放电时会自动累积）").into());
    } else {
        let last = items.last().cloned().unwrap_or(Value::Null);
        let last_t = last.get("T").and_then(Value::as_i64).unwrap_or(0);
        let start = last_t - win as i64 * 60_000;
        let pts: Vec<(f32, f32)> = items
            .iter()
            .filter(|p| p.get("T").and_then(Value::as_i64).unwrap_or(0) >= start)
            .map(|p| {
                let t = p.get("T").and_then(Value::as_i64).unwrap_or(0);
                let w = p.get("PowerW").and_then(Value::as_f64).unwrap_or(0.0);
                (((t - start) as f32) / 1000.0, w as f32)
            })
            .collect();
        let mut ymin = -1.0_f32;
        let mut ymax = 1.0_f32;
        for (_, y) in &pts {
            ymin = ymin.min(*y);
            ymax = ymax.max(*y);
        }
        let span = (ymax - ymin).max(4.0);
        let mut chart = crate::chart::XYChart::new(
            pts,
            0.0,
            (win * 60) as f32,
            (ymin - span * 0.15).floor(),
            (ymax + span * 0.15).ceil(),
            pal.ok,
            pal.ok.scale_alpha(0.14),
            pal.grid,
        );
        chart.zero_line = true;
        let chart = chart.with_axes("", "W", pal.dim).seconds_ago();
        col.push(xy(chart, 140.0).into());
        col.push(kv(
            pal,
            "当前",
            format!(
                "{:+.1} W · {:+.2} A · {:.2} V · 电量 {}%",
                last.get("PowerW").and_then(Value::as_f64).unwrap_or(0.0),
                last.get("CurrentA").and_then(Value::as_f64).unwrap_or(0.0),
                last.get("VoltageV").and_then(Value::as_f64).unwrap_or(0.0),
                last.get("Soc").and_then(Value::as_i64).unwrap_or(0),
            ),
        ).into());
        col.push(desc(pal, "正值=充电，负值=放电（最近窗口）。").into());
    }
    card(pal, column(col).spacing(7).width(Length::Fill))
}

fn for_win<'a>(pal: Pal, mins: i32, cur: i32) -> El<'a> {
    pill_fixed(pal, format!("{mins}分"), cur == mins, Msg::BatPowerWin(mins))
}

fn diag_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let d = &app.bat_diag;
    let items = d.get("Items").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut col: Vec<El<'a>> = vec![
        section_title(pal, "EC 只读诊断寄存器", pal.accent2),
        kv(pal, "驱动就绪", if J::b(d, "DriverReady") { "是".to_string() } else { "否".to_string() }),
    ];
    if J::b(d, "Poisoned") {
        col.push(desc(pal, format!("通道已锁定：{}", J::s(d, "PoisonReason"))).into());
    }
    for it in &items {
        let name = J::s(it, "Name");
        let addr = J::s(it, "Address");
        let hex = J::s(it, "Hex");
        let note = J::s(it, "Note");
        col.push(kv(pal, format!("{name} · {addr}"), format!("{hex}  {note}")).into());
    }
    if items.is_empty() {
        col.push(desc(pal, "无诊断数据（需要管理员权限与 EC 驱动就绪）").into());
    }
    card(pal, column(col).spacing(6).width(Length::Fill))
}

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let items: Vec<El<'a>> = vec![
        page_title(pal, "电池", "充电阈值 · 健康度 · 充电功率曲线 · EC 诊断"),
        cols2(
            vec![status_card(app, pal), health_card(app, pal)],
            vec![threshold_card(app, pal), power_card(app, pal)],
        ),
        diag_card(app, pal),
    ];
    scroll_col(pal, items, 14.0)
}
