//! OSD 页：开关项、显示位置与动效参数、音量控制、预览测试、EC 热键事件面板。

use iced::widget::{Space, column, row, text};
use iced::{Alignment, Length};
use serde_json::{Value, json};

use crate::app::{Act, App, Msg};
use crate::jcfg as J;
use crate::ui::*;
use crate::views::{cols2, scroll_col};

fn cfg_toggle<'a>(app: &'a App, pal: Pal, path: &'static str, label: &'static str, desc_txt: &'static str) -> El<'a> {
    let on = J::b(&app.cfg, path);
    let mut items: Vec<El<'a>> = vec![
        toggle(pal, on, label, Msg::Cfg(path.into(), json!(!on))).into(),
    ];
    if !desc_txt.is_empty() {
        items.push(
            container_desc(pal, desc_txt),
        );
    }
    card(pal, column(items).spacing(4).width(Length::Fill))
}

fn container_desc<'a>(pal: Pal, s: &'a str) -> El<'a> {
    use iced::widget::container;
    container(text(s).size(10).color(pal.dim))
        .padding([0, 0])
        .width(Length::Fill)
        .into()
}

fn switches_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let mut items: Vec<El<'a>> = vec![section_title(pal, "开关与显示项目", pal.accent2)];
    let rows: &[(&str, &str, &str)] = &[
        ("Osd.Enabled", "启用 OSD 屏幕显示", "按键时在屏幕指定位置弹出胶囊指示器，无需重启即时生效"),
        ("Osd.ShowVolume", "音量指示", "音量增大/减小/静音时显示音量条；停留期间可直接拖动调整或点击静音"),
        ("Osd.SuppressNativeVolumeOsd", "屏蔽系统原生音量弹窗", "接管音量键，改由本程序调整音量并显示自绘 OSD"),
        ("Osd.ShowLockKeys", "锁定键状态", "大写锁定 / 数字锁定 / 滚动锁定"),
        ("Osd.ShowKeyboardBacklight", "键盘背光档位", "调整键盘背光时显示当前档位"),
        ("Osd.ShowPerformanceMode", "性能模式切换", "切换性能模式时显示当前模式名称"),
        ("Osd.ShowPerfTelemetry", "性能模式附带遥测", "模式 OSD 附带 CPU/GPU 温度与双风扇转速"),
        ("Osd.ShowEcTemps", "遥测附带 EC 温度", "性能模式 OSD 的遥测行追加 EC 低段温度通道 TSR2–TSR5（0x8418–0x841B），仅在性能模式遥测里附带显示"),
        ("Osd.ShowFnLock", "功能键 (Fn) 锁定", "Fn 锁定状态变化提示"),
        ("Osd.ShowTouchpad", "触摸板锁定", "触摸板锁定状态变化提示"),
        ("Osd.ShowMedia", "媒体播放提示", "系统有程序开始播放或切歌时显示曲名与歌手"),
    ];
    for (path, label, d) in rows {
        let on = J::b(&app.cfg, path);
        items.push(toggle(pal, on, *label, Msg::Cfg((*path).into(), json!(!on))).into());
        items.push(desc(pal, *d).into());
        items.push(gap(4.0));
    }
    card(pal, column(items).spacing(4).width(Length::Fill))
}

fn layout_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let pos = J::s(&app.cfg, "Osd.Position");
    let mut items: Vec<El<'a>> = vec![
        section_title(pal, "显示位置", pal.accent),
        row![
            pill_fixed(pal, "顶部居中", pos == "TopCenter", Msg::Cfg("Osd.Position".to_string(), json!("TopCenter"))),
            Space::new().width(8),
            pill_fixed(pal, "底部居中", pos == "BottomCenter", Msg::Cfg("Osd.Position".to_string(), json!("BottomCenter"))),
            Space::new().width(8),
            pill_fixed(pal, "自定义", pos == "Custom", Msg::Cfg("Osd.Position".to_string(), json!("Custom"))),
        ]
        .align_y(Alignment::Center)
        .into(),
    ];
    if pos == "Custom" {
        items.push(slider_row(pal, "水平位置 (0~100%)", 0, 100, J::iv(&app.cfg, "Osd.CustomX"), 1, "%", |v| Msg::Cfg("Osd.CustomX".to_string(), json!(v))).into());
        items.push(slider_row(pal, "垂直位置 (0~100%)", 0, 100, J::iv(&app.cfg, "Osd.CustomY"), 1, "%", |v| Msg::Cfg("Osd.CustomY".to_string(), json!(v))).into());
    }
    items.push(gap(6.0));
    items.push(section_title(pal, "动效与缩放", pal.accent2).into());
    items.push(slider_row(pal, "出入场时长", 200, 3000, J::iv(&app.cfg, "Osd.AnimationMs"), 20, "ms", |v| Msg::Cfg("Osd.AnimationMs".to_string(), json!(v))).into());
    items.push(slider_row(pal, "显示时长", 500, 5000, J::iv(&app.cfg, "Osd.DurationMs"), 100, "ms", |v| Msg::Cfg("Osd.DurationMs".to_string(), json!(v))).into());
    items.push(slider_row(pal, "面板不透明度", 30, 100, J::iv(&app.cfg, "Osd.Opacity"), 1, "%", |v| Msg::Cfg("Osd.Opacity".to_string(), json!(v))).into());
    items.push(slider_row(pal, "界面缩放", 100, 200, J::iv(&app.cfg, "Osd.Scale"), 5, "%", |v| Msg::Cfg("Osd.Scale".to_string(), json!(v))).into());
    items.push(slider_row(pal, "EC 状态轮询间隔", 500, 5000, J::iv(&app.cfg, "Osd.PollIntervalMs"), 100, "ms", |v| Msg::Cfg("Osd.PollIntervalMs".to_string(), json!(v))).into());
    items.push(desc(pal, "原生 Fn 热键优先经 HID_EVENT20 事件通道即时检测；轮询间隔仅在事件通道不可用时兜底。").into());
    card(pal, column(items).spacing(8).width(Length::Fill))
}

fn volume_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let mut items: Vec<El<'a>> = vec![
        row![
            section_title(pal, "系统音量", pal.ok),
            Space::new().width(Length::Fill),
            badge(
                pal,
                if app.muted { "已静音".to_string() } else { format!("{}%", app.volume) },
                if app.muted { pal.danger } else { pal.ok },
            ),
        ]
        .align_y(Alignment::Center)
        .into(),
        slider_row(pal, "音量", 0, 100, app.volume, 1, "%", Msg::Vol).into(),
        row![
            btn(
                pal,
                if app.muted { "取消静音" } else { "静音" },
                Msg::Act(Act::Call { method: "Osd.SetMute", params: json!({ "muted": !app.muted }) }),
            ),
            Space::new().width(8),
            btn(pal, "读取当前音量", Msg::VolRefresh),
        ]
        .align_y(Alignment::Center)
        .into(),
    ];
    items.push(gap(4.0));
    items.push(text("OSD 预览").size(12).color(pal.text).into());
    items.push(
        row![
            btn(pal, "音量指示", Msg::OsdPreview("volume", 55)),
            Space::new().width(6),
            btn(pal, "锁定键", Msg::OsdPreview("lock", 0)),
            Space::new().width(6),
            btn(pal, "键盘背光", Msg::OsdPreview("keyboard", 2)),
            Space::new().width(6),
            btn(pal, "性能模式", Msg::OsdPreview("perf", 1)),
            Space::new().width(6),
            btn(pal, "媒体播放", Msg::OsdPreview("media", 0)),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    card(pal, column(items).spacing(9).width(Length::Fill))
}

fn events_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let ev = &app.events;
    let active = J::b(ev, "ChannelActive");
    let items = ev.get("Items").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut col: Vec<El<'a>> = vec![
        row![
            section_title(pal, "EC 热键事件（HID_EVENT20 最近记录）", pal.warn),
            Space::new().width(Length::Fill),
            badge(
                pal,
                if active { "事件通道已激活" } else { "事件通道未激活" },
                if active { pal.ok } else { pal.dim },
            ),
        ]
        .align_y(Alignment::Center)
        .into(),
    ];
    if items.is_empty() {
        col.push(desc(pal, "暂无热键事件").into());
    }
    for it in items.iter().rev().take(16) {
        col.push(
            kv(
                pal,
                format!("{} · {}", J::s(it, "Time"), J::s(it, "Hex")),
                format!("{} ({} · 0x{:X})", J::s(it, "Name"), J::s(it, "Name"), J::iv(it, "Code")),
            )
            .into(),
        );
    }
    card(pal, column(col).spacing(6).width(Length::Fill))
}

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let items: Vec<El<'a>> = vec![
        page_title(pal, "OSD 屏幕显示", "按音量键、锁定键等时在屏幕指定位置即时显示状态，完成后悄然隐去。"),
        cols2(
            vec![switches_card(app, pal), events_card(app, pal)],
            vec![layout_card(app, pal), volume_card(app, pal)],
        ),
    ];
    scroll_col(pal, items, 14.0)
}
