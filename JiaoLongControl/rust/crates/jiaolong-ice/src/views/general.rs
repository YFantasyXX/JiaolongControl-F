//! 常规设置页：界面栏目开关、锁定控制、Logo 灯、独显直连、风扇曲线合并。

use iced::widget::{Space, column, row, text};
use iced::{Alignment, Length};
use serde_json::{Value, json};

use crate::app::{Act, App, Msg, Page};
use crate::jcfg as J;
use crate::ui::*;
use crate::views::{cols2, scroll_col};

fn nav_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let mut items: Vec<El<'a>> = vec![
        section_title(pal, "界面栏目", pal.accent),
        desc(pal, "开关控制栏目是否在侧边栏显示。顺序固定；主页、常规设置、系统设置为固定入口，始终保留。"),
    ];
    let mut r = column![].spacing(6);
    for p in Page::ALL {
        if p.fixed() {
            continue;
        }
        let visible = !app.hidden_nav.contains(&p.num());
        r = r.push(
            row![
                crate::icons::icon(p.num() as usize - 1, app.dark, false, 18.0),
                Space::new().width(Length::Fixed(10.0)),
                text(p.title().to_string()).size(12).color(pal.text),
                Space::new().width(Length::Fill),
                toggle(pal, visible, "显示", Msg::ToggleNav(p.num(), !visible)),
            ]
            .align_y(Alignment::Center),
        );
    }
    items.push(r.into());
    card(pal, column(items).spacing(8).width(Length::Fill))
}

fn lock_tile<'a>(app: &'a App, pal: Pal, key: &'static str, label: &'static str, hint: &'static str, method: &'static str) -> El<'a> {
    let v = app.locks.get(key).cloned().unwrap_or(Value::Null);
    let known = v.is_boolean();
    let cur = v.as_bool().unwrap_or(false);
    let state_txt = if !known {
        "未知".to_string()
    } else if cur {
        "已开启".to_string()
    } else {
        "已关闭".to_string()
    };
    let next = !cur;
    let msg = Msg::Act(Act::Call { method, params: json!({ "enabled": next }) });
    btn_fill(
        pal,
        format!("{label}  ·  {}  ·  {hint}", if known { state_txt.as_str() } else { "读取失败" }),
        msg,
        if known && cur { BtnKind::Ok } else { BtnKind::Ghost },
        known && cur,
    )
}

fn locks_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    card(
        pal,
        column![
            section_title(pal, "锁定控制", pal.ok),
            lock_tile(app, pal, "CapsLock", "大写键锁定", "CapsLock", "Osd.SetCapsLock"),
            lock_tile(app, pal, "NumLock", "数字键锁定", "NumLock", "Osd.SetNumLock"),
            lock_tile(app, pal, "FnLock", "功能键锁定", "经 EC 写入", "Osd.SetFnLock"),
            lock_tile(app, pal, "TouchpadLock", "触摸板锁定", "经 EC 写入", "Osd.SetTouchpadLock"),
            desc(pal, "点击切换状态并同步弹出 OSD 提示；功能键/触摸板锁定经 EC 写入，若机型不支持则显示未知。"),
        ]
        .spacing(9)
        .width(Length::Fill),
    )
}

fn device_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let direct = app.gpu_mode == 1;
    card(
        pal,
        column![
            section_title(pal, "设备开关", pal.accent2),
            row![
                toggle(
                    pal,
                    direct,
                    "独显直连（重启生效）",
                    Msg::Act(Act::Call { method: "GPU.Set", params: json!({ "mode": if direct { 0 } else { 1 } }) }),
                ),
                Space::new().width(Length::Fill),
                badge(pal, if direct { "独显直连" } else { "混合输出" }, if direct { pal.accent } else { pal.sub }),
            ]
            .align_y(Alignment::Center),
            desc(pal, "强制系统渲染和视频输出始终通过独立显卡运行；切换后需重启电脑。"),
            gap(4.0),
            row![
                toggle(
                    pal,
                    app.logo_light,
                    "Logo A 壳徽标灯",
                    Msg::Act(Act::Call { method: "LogoLight.Set", params: json!({ "state": if app.logo_light { 0 } else { 1 } }) }),
                ),
                Space::new().width(Length::Fill),
                badge(
                    pal,
                    if app.logo_light { "已点亮" } else { "已熄灭" },
                    if app.logo_light { pal.ok } else { pal.dim },
                ),
            ]
            .align_y(Alignment::Center),
            desc(pal, "控制笔记本电脑 A 面（顶盖）个性化 Logo 氛围指示灯的开启与关闭。"),
            gap(4.0),
            toggle(
                pal,
                J::b(&app.cfg, "Fan.FanCurveMerge"),
                "风扇曲线合并",
                Msg::Cfg("Fan.FanCurveMerge".to_string(), json!(!J::b(&app.cfg, "Fan.FanCurveMerge"))),
            ),
            desc(pal, "启用后【风扇曲线】页面把所有风扇的曲线合并为一条曲线，方便统一调整。"),
        ]
        .spacing(8)
        .width(Length::Fill),
    )
}

fn display_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let cur = app.ui_scale;
    let is = |v: f32| (cur - v).abs() < 0.005;
    card(
        pal,
        column![
            row![
                section_title(pal, "界面缩放", pal.accent),
                Space::new().width(Length::Fill),
                badge(pal, format!("当前 {:.0}%", cur * 100.0), pal.accent),
            ]
            .align_y(Alignment::Center),
            row![
                pill(pal, "100%", is(1.0), Msg::Cfg("App.UiScale".to_string(), json!(1.0))),
                Space::new().width(6),
                pill(pal, "110%", is(1.1), Msg::Cfg("App.UiScale".to_string(), json!(1.1))),
                Space::new().width(6),
                pill(pal, "125%", is(1.25), Msg::Cfg("App.UiScale".to_string(), json!(1.25))),
                Space::new().width(6),
                pill(pal, "150%", is(1.5), Msg::Cfg("App.UiScale".to_string(), json!(1.5))),
            ]
            .align_y(Alignment::Center),
            desc(
                pal,
                "等比缩放全部文字与控件（iced scale factor），立即生效并写入配置 App.UiScale；高 DPI 小屏可调大，觉得界面太挤可调回 100%。",
            ),
        ]
        .spacing(8)
        .width(Length::Fill),
    )
}

fn glossary_card<'a>(pal: Pal) -> El<'a> {
    card(
        pal,
        column![
            section_title(pal, "名词解释", pal.warn),
            kv(pal, "大写 / 数字键锁定", "系统级键盘切换状态，通过模拟按键实现，与物理指示灯同步"),
            kv(pal, "功能键锁定 (Fn Lock)", "切换 F1-F12 与媒体功能键的默认行为，经 EC 直接写入"),
            kv(pal, "触摸板锁定", "启用或禁用触摸板，经 EC 直接写入"),
            kv(pal, "独显直连", "强制渲染与显示输出走独立显卡，需重启生效"),
            kv(pal, "风扇曲线合并", "所有风扇共用同一条温度-转速曲线"),
        ]
        .spacing(9)
        .width(Length::Fill),
    )
}

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let items: Vec<El<'a>> = vec![
        page_title(pal, "常规设置", "设备快捷控制与常用开关"),
        cols2(
            vec![nav_card(app, pal), glossary_card(pal)],
            vec![locks_card(app, pal), device_card(app, pal), display_card(app, pal)],
        ),
    ];
    scroll_col(pal, items, 14.0)
}
