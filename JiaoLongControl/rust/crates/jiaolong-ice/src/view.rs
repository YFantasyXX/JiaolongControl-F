//! 根视图：品牌标题栏、渐变侧边栏、页面切换过渡、浮动提示与模态弹窗。

use iced::widget::canvas::{self, Geometry, LineCap, LineJoin, Path, Stroke};
use iced::widget::{Space, button, column, container, mouse_area, opaque, row, stack, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Point, Rectangle, Renderer, Shadow, Theme, Vector, mouse};

use crate::anim::{ease_out_cubic, lerp};
use crate::app::{App, ConfirmKind, Modal, Msg, Page, TextPurpose};
use crate::icons;
use crate::ui::{BtnKind, Pal, btn_kind, dot, fnt, gap, hgap, input, lin, lin_h, mix, with_a};
use crate::views;

const SIDE_COLLAPSED_W: f32 = 78.0;
const SIDE_EXPANDED_W: f32 = 236.0;
/// 侧边栏展开态导航文字的可用宽度（按钮内容 187 - 图标 19 - 间距 12）
const NAV_LABEL_W: f32 = 156.0;

pub fn view(app: &App) -> Element<'_, Msg> {
    let pal = Pal::of(app.dark);
    if !app.cfg_loaded {
        return loading_view(app, pal);
    }

    let t = ease_out_cubic(app.trans_t);
    // 过渡结束后直接复用原调色板：省去每帧 18 次颜色混合，并避免 mix(bg, c, 1.0) 的浮点舍入偏差
    let faded = if t >= 1.0 { pal } else { pal.fade(t) };
    let page: Element<'_, Msg> = views::view(app, faded);
    // 页面切换：内容从下方 12px 处上移归位（配合配色淡入）
    let slide = ((1.0 - t) * 12.0).round();
    let page_wrapped: Element<'_, Msg> = if slide > 0.5 {
        column![gap(slide), container(page).height(Length::Fill)]
            .height(Length::Fill)
            .width(Length::Fill)
            .into()
    } else {
        page
    };

    let content_bg: Background = content_bg(pal);
    let content = container(page_wrapped)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(content_bg), ..Default::default() });

    let side_div = container(Space::new().width(Length::Fill).height(Length::Fill)).width(Length::Fixed(1.0)).style(move |_| {
        container::Style { background: Some(mix(pal.border, pal.text, 0.22).into()), ..Default::default() }
    });
    let main_col = column![
        titlebar(app, pal),
        row![sidebar(app, pal), side_div, content],
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let base: Element<'_, Msg> = container(main_col)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(pal.bg.into()), ..Default::default() })
        .into();

    // 绝大多数帧没有浮层：直接返回 base，不做 Vec 分配
    if app.toast.is_none() && app.modal.is_none() {
        return base;
    }
    let mut layers: Vec<Element<'_, Msg>> = Vec::with_capacity(3);
    layers.push(base);
    if let Some((msg, is_err)) = &app.toast {
        layers.push(toast_overlay(pal, msg.as_str(), *is_err, app.toast_t, app.toast_out_t));
    }
    if app.modal.is_some() {
        layers.push(modal_overlay(app, pal));
    }
    stack(layers).width(Length::Fill).height(Length::Fill).into()
}

fn content_bg(pal: Pal) -> Background {
    pal.bg_grad()
}

/// 加载页旋转进度环（canvas 自绘）：旋转彗星弧 + 呼吸扫角 + 彗头亮点；
/// 相位由 app.spin_t 驱动，加载完成后 AnimTick 停止推进（不订阅即静止）。
struct LoadingRing {
    t: f32,
    color: Color,
    color2: Color,
    track: Color,
}

/// 用折线逼近圆弧（避免额外 angle 类型依赖；足够细，视觉与真弧一致）
fn arc_path(center: Point, radius: f32, a0: f32, a1: f32, segs: usize) -> Path {
    Path::new(|p| {
        let n = segs.max(1);
        for i in 0..=n {
            let k = i as f32 / n as f32;
            let a = a0 + (a1 - a0) * k;
            let pt = Point::new(center.x + radius * a.cos(), center.y + radius * a.sin());
            if i == 0 {
                p.move_to(pt);
            } else {
                p.line_to(pt);
            }
        }
    })
}

impl canvas::Program<Msg> for LoadingRing {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let c = Point::new(bounds.width / 2.0, bounds.height / 2.0);
        let r = (bounds.width.min(bounds.height) / 2.0 - 5.0).max(8.0);
        let width = 3.0;
        // 底环
        frame.stroke(
            &Path::circle(c, r),
            Stroke::default().with_color(self.track).with_width(2.0),
        );
        // 呼吸内圈（极淡，随相位放大/淡出）
        let breath = 0.5 + 0.5 * (self.t * 2.6).sin();
        frame.stroke(
            &Path::circle(c, r - 7.0 - breath * 1.6),
            Stroke::default().with_color(with_a(self.color, 0.08 + 0.10 * breath)).with_width(1.2),
        );
        // 旋转彗星：头亮尾淡（分段色带，无叠加重影）
        let head = self.t * 5.2;
        let sweep = 1.10 + 0.24 * (self.t * 2.6).sin();
        let parts = 5;
        for i in 0..parts {
            let f0 = i as f32 / parts as f32;
            let f1 = (i + 1) as f32 / parts as f32;
            let a0 = head - sweep * (1.0 - f0);
            let a1 = head - sweep * (1.0 - f1);
            let col = mix(self.color2, self.color, 0.20 + 0.80 * f0);
            let alpha = 0.10 + 0.88 * f1.powf(1.5);
            frame.stroke(
                &arc_path(c, r, a0, a1, 8),
                Stroke::default().with_color(with_a(col, alpha)).with_width(width),
            );
        }
        // 彗头亮点
        let hp = Point::new(c.x + r * head.cos(), c.y + r * head.sin());
        frame.fill(&Path::circle(hp, 5.0), with_a(self.color, 0.26));
        frame.fill(&Path::circle(hp, 2.6), mix(self.color, Color::WHITE, 0.35));
        vec![frame.into_geometry()]
    }
}

fn loading_view(app: &App, pal: Pal) -> Element<'_, Msg> {
    let t = app.spin_t;
    let breath = 0.5 + 0.5 * (t * 2.6).sin();
    let ring = canvas::Canvas::new(LoadingRing {
        t,
        color: pal.accent,
        color2: pal.accent2,
        track: mix(pal.border, pal.text, 0.10),
    })
    .width(Length::Fixed(104.0))
    .height(Length::Fixed(104.0));
    // 图标外发光随呼吸相位轻微明暗/扩散
    let icon = container(icons::app_icon(64.0)).style(move |_| container::Style {
        shadow: Shadow {
            color: with_a(pal.accent, 0.32 + 0.24 * breath),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 20.0 + 10.0 * breath,
        },
        ..Default::default()
    });
    let ring_layer = container(ring)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill);
    let icon_layer = container(icon)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill);
    let hero: Element<'_, Msg> = stack(vec![ring_layer.into(), icon_layer.into()])
        .width(Length::Fixed(104.0))
        .height(Length::Fixed(104.0))
        .into();
    let status_col = with_a(pal.sub, 0.72 + 0.28 * breath);
    let status: Element<'_, Msg> = if app.boot_failed {
        row![
            dot(pal.danger, 7.0),
            Space::new().width(Length::Fixed(7.0)),
            text("配置读取失败，正在自动重试（每 2 秒）…").size(12).color(pal.danger),
        ]
        .align_y(Alignment::Center)
        .into()
    } else {
        text("正在加载配置与硬件数据…").size(12).color(status_col).into()
    };
    let err_box: Element<'_, Msg> = if let Some((msg, is_err)) = app.toast.as_ref() {
        let colr = if *is_err { pal.danger } else { pal.ok };
        container(
            text(msg.as_str())
                .size(11)
                .color(colr)
                .line_height(1.5)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        )
        .padding([9, 18])
        .max_width(580.0)
        .style(move |_| container::Style {
            background: Some(mix(pal.panel, colr, 0.10).into()),
            border: Border { color: mix(pal.border, colr, 0.45), width: 1.0, radius: 10.0.into() },
            ..Default::default()
        })
        .into()
    } else {
        Space::new().height(Length::Fixed(0.0)).into()
    };
    container(
        column![
            hero,
            gap(14.0),
            text("JiaoLong Control").size(24).color(pal.text).font(fnt(iced::font::Weight::Bold)),
            gap(2.0),
            container(text(format!("v{}", app.version)).size(11).color(pal.sub)).padding([3, 12]).style(move |_| container::Style {
                background: Some(mix(pal.panel, pal.accent, 0.12).into()),
                border: Border { color: mix(pal.border, pal.accent, 0.42), width: 1.0, radius: 999.0.into() },
                ..Default::default()
            }),
            gap(12.0),
            status,
            gap(6.0),
            err_box,
        ]
        .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .style(move |_| container::Style { background: Some(pal.bg_grad()), ..Default::default() })
    .into()
}

fn titlebar<'a>(app: &'a App, pal: Pal) -> Element<'a, Msg> {
    let ver = container(
        text(format!("v{}", app.version))
            .size(10)
            .color(if pal.dark { mix(pal.text, pal.accent, 0.35) } else { pal.accent })
            .font(fnt(iced::font::Weight::Semibold)),
    )
    .padding([2, 8])
    .style(move |_| container::Style {
        background: Some(mix(pal.panel, pal.accent, 0.14).into()),
        border: Border { color: mix(pal.border, pal.accent, 0.45), width: 1.0, radius: 999.0.into() },
        ..Default::default()
    });

    let brand = row![
        icons::app_icon(20.0),
        hgap(11.0),
        text("JiaoLong Control")
            .size(13)
            .color(pal.text)
            .font(fnt(iced::font::Weight::Semibold)),
        hgap(9.0),
        ver,
    ]
    .align_y(Alignment::Center);

    let drag = mouse_area(
        container(brand)
            .padding([0, 18])
            .height(Length::Fixed(44.0))
            .align_y(Alignment::Center)
            .width(Length::Fill),
    )
    .on_press(Msg::DragWindow)
    .on_double_click(Msg::ToggleMaximize);

    let winbtn = |label: &'static str, msg: Msg, danger: bool| -> Element<'static, Msg> {
        button(container(text(label).size(11).color(pal.sub)).align_x(Alignment::Center).align_y(Alignment::Center))
            .on_press(msg)
            .width(Length::Fixed(46.0))
            .height(Length::Fixed(32.0))
            .padding(0)
            .style(move |_t, status| {
                // 悬停：普通按钮浅提亮 / 关闭按钮红底白字；按下：底色再压一档
                let hovered = matches!(status, button::Status::Hovered);
                let pressed = matches!(status, button::Status::Pressed);
                let bg = if pressed {
                    Some((if danger { mix(pal.danger, pal.panel, 0.22) } else { mix(pal.panel_hi, pal.bg, 0.35) }).into())
                } else if hovered {
                    Some((if danger { pal.danger } else { mix(pal.panel_hi, pal.text, 0.07) }).into())
                } else {
                    None
                };
                button::Style {
                    background: bg,
                    text_color: if danger && (hovered || pressed) {
                        Color::WHITE
                    } else if hovered || pressed {
                        pal.text
                    } else {
                        pal.sub
                    },
                    border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 9.0.into() },
                    ..Default::default()
                }
            })
            .into()
    };

    let bar = row![
        drag,
        winbtn("−", Msg::Minimize, false),
        winbtn("□", Msg::ToggleMaximize, false),
        winbtn("✕", Msg::Close, true),
    ]
    .align_y(Alignment::Center)
    .spacing(2)
    .padding([0, 10])
    .width(Length::Fill)
    .height(Length::Fixed(44.0));

    let line = container(Space::new().width(Length::Fill).height(Length::Fill)).height(Length::Fixed(1.0)).style(move |_| {
        container::Style { background: Some(mix(pal.border, pal.text, 0.22).into()), ..Default::default() }
    });

    column![
        container(bar)
            .width(Length::Fill)
            .style(move |_| container::Style { background: Some(pal.bg_grad()), ..Default::default() }),
        line,
    ]
    .width(Length::Fill)
    .into()
}

/// 侧边栏导航行按钮的水平内边距：收起 0 → 展开 12（随展开进度连续变化）
fn item_pad(s: f32) -> iced::Padding {
    let h = 12.0 * s;
    iced::Padding { top: 9.0, right: h, bottom: 9.0, left: h }
}

/// 侧边栏行内容（收起 ⇄ 展开连续过渡）：
/// - 图标前导偏移 19px（收起态在按钮内容区居中）→ 0（展开态左对齐），无跳变
/// - 文字放在「裁剪 + 固定宽度」容器里随宽度揭示，并以透明度淡入 + 轻微右移滑入，
///   既不会在收起态外溢到内容区，也不存在突然弹出
fn item_content<'a>(
    icon: Element<'a, Msg>,
    label: &'a str,
    fg: Color,
    font: iced::Font,
    s: f32,
    label_w: f32,
    trailing: Option<Element<'a, Msg>>,
) -> Element<'a, Msg> {
    let off = 19.0 * (1.0 - s);
    let gap_w = 12.0 * s;
    // 文字淡入略滞后于宽度揭示，避免在极窄区域里先糊成一团
    let a = ((s - 0.12) / 0.68).clamp(0.0, 1.0);
    let slide = 7.0 * (1.0 - a);
    let label_el: Element<'a, Msg> = container(
        text(label)
            .size(13)
            .color(with_a(fg, a))
            .wrapping(iced::widget::text::Wrapping::None)
            .font(font),
    )
    .padding(iced::Padding { top: 0.0, right: 0.0, bottom: 0.0, left: slide })
    .width(Length::Fixed(label_w.max(0.0)))
    .clip(true)
    .into();
    let mut r = row![
        Space::new().width(Length::Fixed(off)),
        icon,
        Space::new().width(Length::Fixed(gap_w)),
        label_el,
    ]
    .align_y(Alignment::Center)
    .width(Length::Fill);
    if let Some(t) = trailing {
        r = r.push(Space::new().width(Length::Fill)).push(t);
    }
    r.into()
}

fn nav_item<'a>(pal: Pal, p: Page, active: bool, s: f32, dark: bool) -> Element<'a, Msg> {
    let fg = if active { pal.text } else { pal.sub };
    let icon = icons::icon(p.num() as usize - 1, dark, active, 19.0);
    let font = fnt(if active { iced::font::Weight::Semibold } else { iced::font::Weight::Normal });
    let content = item_content(icon, p.title(), fg, font, s, NAV_LABEL_W * s, None);

    let btn = button(content)
        .on_press(Msg::Select(p))
        .padding(item_pad(s))
        .width(Length::Fill)
        .style(move |_t, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let (bg, border) = if active {
                (
                    lin(mix(pal.sidebar, pal.accent, 0.055), mix(pal.sidebar, pal.accent, 0.025)),
                    mix(pal.border, pal.accent, 0.28),
                )
            } else if hovered {
                (lin(mix(pal.sidebar, pal.text, 0.055), mix(pal.sidebar, pal.text, 0.025)), Color::TRANSPARENT)
            } else {
                (Background::Color(Color::TRANSPARENT), Color::TRANSPARENT)
            };
            button::Style {
                background: Some(bg),
                text_color: fg,
                border: Border { color: border, width: if active { 1.0 } else { 0.0 }, radius: 11.0.into() },
                ..Default::default()
            }
        });

    let bar: Element<'a, Msg> = if active {
        container(Space::new().width(Length::Fixed(3.0)).height(Length::Fixed(18.0)))
            .style(move |_| container::Style {
                background: Some(lin(pal.accent2, pal.accent)),
                border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 2.0.into() },
                shadow: Shadow {
                    color: mix(Color::TRANSPARENT, pal.accent, 0.55),
                    offset: Vector::new(0.0, 0.0),
                    blur_radius: 8.0,
                },
                ..Default::default()
            })
            .into()
    } else {
        Space::new().width(Length::Fixed(3.0)).into()
    };

    row![bar, btn]
        .align_y(Alignment::Center)
        .spacing(2.0)
        .width(Length::Fill)
        .into()
}

/// 分组标签（收起 ⇄ 展开连续过渡）：
/// - 收起态是细分隔线（高 13）；展开态是文字标签（8 + 13 + 2 = 23）
/// - 过渡中高度 13→23 连续变化（后续导航项随之上/下平滑移动），文字淡入、分隔线淡出
fn group_label<'a>(pal: Pal, label: &'a str, s: f32) -> Element<'a, Msg> {
    if s <= 0.0005 {
        // 精确保持原收起态布局
        let line = container(Space::new().width(Length::Fill).height(Length::Fill)).height(Length::Fixed(1.0)).style(move |_| {
            container::Style { background: Some(mix(pal.border, pal.text, 0.22).into()), ..Default::default() }
        });
        return container(line).padding([6, 14]).into();
    }
    if s >= 0.9995 {
        // 精确保持原展开态布局
        return container(text(label).size(10).color(pal.dim).font(fnt(iced::font::Weight::Semibold)))
            .padding(iced::Padding { top: 8.0, right: 0.0, bottom: 2.0, left: 12.0 })
            .into();
    }
    let h = lerp(13.0, 23.0, s);
    let a_label = ((s - 0.15) / 0.70).clamp(0.0, 1.0);
    let a_line = (1.0 - s * 1.6).clamp(0.0, 1.0);
    let line_layer: Element<'a, Msg> = container(
        container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fixed(1.0))
            .style(move |_| container::Style {
                background: Some(with_a(mix(pal.border, pal.text, 0.22), a_line).into()),
                ..Default::default()
            }),
    )
    .padding(iced::Padding { top: 6.0, right: 14.0, bottom: 0.0, left: 14.0 })
    .width(Length::Fill)
    .height(Length::Fixed(h))
    .into();
    let label_layer: Element<'a, Msg> = container(
        text(label)
            .size(10)
            .color(with_a(pal.dim, a_label))
            .wrapping(iced::widget::text::Wrapping::None)
            .font(fnt(iced::font::Weight::Semibold)),
    )
    .padding(iced::Padding { top: 8.0 * s, right: 0.0, bottom: 0.0, left: 12.0 })
    .width(Length::Fill)
    .height(Length::Fixed(h))
    .into();
    container(stack(vec![line_layer, label_layer]))
        .width(Length::Fill)
        .height(Length::Fixed(h))
        .into()
}

/// 折叠箭头（canvas 自绘双折线，随展开进度 0→180° 平滑旋转：» ⇄ «，中途不换字形）
struct ChevronProg {
    angle: f32,
    color: Color,
}

impl canvas::Program<Msg> for ChevronProg {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let cx = bounds.width / 2.0;
        let cy = bounds.height / 2.0;
        let (sin, cos) = self.angle.sin_cos();
        let rot = |x: f32, y: f32| -> Point {
            Point::new(cx + x * cos - y * sin, cy + x * sin + y * cos)
        };
        let stroke = Stroke::default()
            .with_color(self.color)
            .with_width(1.8)
            .with_line_cap(LineCap::Round)
            .with_line_join(LineJoin::Round);
        // 双折线：angle=0 指向左（«），angle=π 指向右（»）
        for ox in [-2.3_f32, 2.3_f32] {
            let apex = rot(ox - 2.4, 0.0);
            let top = rot(ox + 2.4, -4.7);
            let bottom = rot(ox + 2.4, 4.7);
            let path = Path::new(|p| {
                p.move_to(top);
                p.line_to(apex);
                p.line_to(bottom);
            });
            frame.stroke(&path, stroke);
        }
        vec![frame.into_geometry()]
    }
}

fn sidebar<'a>(app: &'a App, pal: Pal) -> Element<'a, Msg> {
    // 展开进度：0=收起，1=展开（AnimTick 指数缓出推进，端点精确落在 0/1）
    let s = app.sidebar_t.clamp(0.0, 1.0);
    let dark = app.dark;
    let width = lerp(SIDE_COLLAPSED_W, SIDE_EXPANDED_W, s);
    let mut col = column![].spacing(3);

    let mut group = "";
    for p in Page::ALL {
        if p == Page::Settings || app.hidden_nav.contains(&p.num()) {
            continue;
        }
        let g = if p.num() <= 2 {
            "监控"
        } else if p == Page::General {
            "系统"
        } else {
            "硬件与调校"
        };
        if g != group {
            group = g;
            col = col.push(group_label(pal, g, s));
        }
        col = col.push(nav_item(pal, p, app.page == p, s, dark));
    }

    let s_active = app.page == Page::Settings;
    let s_icon = icons::icon(Page::Settings.num() as usize - 1, dark, s_active, 19.0);
    let s_font = fnt(if s_active { iced::font::Weight::Semibold } else { iced::font::Weight::Normal });
    let s_content: Element<'a, Msg> = if s <= 0.0005 {
        // 精确保持原收起态布局
        container(s_icon).width(Length::Fill).center_x(Length::Fill).into()
    } else if s >= 0.9995 {
        // 精确保持原展开态布局
        row![
            s_icon,
            hgap(12.0),
            text("系统设置")
                .size(13)
                .color(if s_active { pal.text } else { pal.sub })
                .font(s_font),
            Space::new().width(Length::Fill),
            text("›").size(15).color(if s_active { pal.accent } else { pal.dim }),
        ]
        .align_y(Alignment::Center)
        .into()
    } else {
        // 过渡态：与导航项同构（图标滑动 + 文字裁剪揭示 + 尾部箭头淡入）
        let arrow_a = ((s - 0.35) / 0.55).clamp(0.0, 1.0);
        let arrow: Element<'a, Msg> = container(
            text("›")
                .size(15)
                .color(with_a(if s_active { pal.accent } else { pal.dim }, arrow_a))
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .padding(iced::Padding { top: 0.0, right: 0.0, bottom: 2.0, left: 2.0 * (1.0 - arrow_a) })
        .width(Length::Fixed(9.0 * s))
        .clip(true)
        .into();
        item_content(
            s_icon,
            "系统设置",
            if s_active { pal.text } else { pal.sub },
            s_font,
            s,
            139.0 * s,
            Some(arrow),
        )
    };
    let settings_btn = button(s_content)
        .on_press(Msg::Select(Page::Settings))
        .padding(item_pad(s))
        .width(Length::Fill)
        .style(move |_t, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let (bg, border) = if s_active {
                (
                    lin(mix(pal.sidebar, pal.accent, 0.055), mix(pal.sidebar, pal.accent, 0.025)),
                    mix(pal.border, pal.accent, 0.28),
                )
            } else if hovered {
                (lin(mix(pal.sidebar, pal.text, 0.055), mix(pal.sidebar, pal.text, 0.025)), pal.border)
            } else {
                (lin(mix(pal.panel, pal.text, 0.02), mix(pal.sidebar, pal.text, 0.02)), pal.border)
            };
            button::Style {
                background: Some(bg),
                text_color: if s_active { pal.text } else { pal.sub },
                border: Border { color: border, width: 1.0, radius: 11.0.into() },
                ..Default::default()
            }
        });

    // 折叠按钮：箭头改 canvas 自绘双折线并按展开进度旋转 180°（收起 » / 展开 «），中途不换字形
    let chevron = canvas::Canvas::new(ChevronProg {
        angle: std::f32::consts::PI * (1.0 - s),
        color: pal.sub,
    })
    .width(Length::Fixed(18.0))
    .height(Length::Fixed(17.0));
    let collapse_btn = button(
        container(chevron)
            .width(Length::Fill)
            .center_x(Length::Fill),
    )
    .on_press(Msg::CollapseSidebar)
    .padding(iced::Padding { top: 7.0, right: 10.0 * s, bottom: 7.0, left: 10.0 * s })
    .width(Length::Fill)
    .style(move |_t, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(if hovered { mix(pal.sidebar, pal.text, 0.06).into() } else { Color::TRANSPARENT.into() }),
            text_color: if hovered { pal.text } else { pal.sub },
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 9.0.into() },
            ..Default::default()
        }
    });

    let divider = container(Space::new().width(Length::Fill)).height(Length::Fixed(1.0)).style(move |_| {
        container::Style { background: Some(mix(pal.border, pal.text, 0.22).into()), ..Default::default() }
    });

    // 侧边栏内边距随展开进度连续过渡：8→10（外层）/ 8→12（底部区）
    let outer_h = lerp(8.0, 10.0, s);
    let bottom_h = lerp(8.0, 12.0, s);
    let inner = column![
        container(col)
            .padding(iced::Padding { top: 10.0, right: outer_h, bottom: 10.0, left: outer_h })
            .width(Length::Fill),
        Space::new().height(Length::Fill),
        container(divider).padding([6, 12]),
        container(column![settings_btn, gap(2.0), collapse_btn].spacing(2))
            .padding(iced::Padding { top: 0.0, right: bottom_h, bottom: 0.0, left: bottom_h }),
        gap(12.0),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    container(inner)
        .width(Length::Fixed(width))
        .height(Length::Fill)
        .style(move |_| container::Style { background: Some(pal.sidebar_grad()), ..Default::default() })
        .into()
}

fn toast_overlay<'a>(pal: Pal, msg: &'a str, is_err: bool, t_in: f32, t_out: f32) -> Element<'a, Msg> {
    // 入场：从上方 18px 处滑入 + 淡入；退场：再上移 10px + 淡出（由 AnimTick 推进，播完才移除）
    let intro = ease_out_cubic(t_in);
    let outro = ease_out_cubic(t_out);
    let k = intro * (1.0 - outro);
    let offset = 18.0 * (1.0 - intro) + 10.0 * outro;
    let color = if is_err { pal.danger } else { pal.ok };
    // 左侧语义色竖条（替代原圆点）：带同色微辉光，随整体淡入/淡出同步
    let bar = container(Space::new().width(Length::Fixed(3.5)).height(Length::Fixed(16.0))).style(move |_| {
        container::Style {
            background: Some(with_a(color, k).into()),
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 2.0.into() },
            shadow: Shadow {
                color: with_a(mix(Color::TRANSPARENT, color, 0.55), k),
                offset: Vector::new(0.0, 0.0),
                blur_radius: 6.0,
            },
            ..Default::default()
        }
    });
    let base_shadow = pal.card_shadow();
    let card = container(
        row![
            bar,
            hgap(12.0),
            text(msg).size(12).color(with_a(pal.text, k)).font(fnt(iced::font::Weight::Medium))
        ]
        .align_y(Alignment::Center),
    )
    .padding([12, 20])
    .style(move |_| container::Style {
        background: Some(lin(with_a(pal.panel_hi, k), with_a(pal.panel, k))),
        border: Border { color: with_a(mix(pal.border, color, 0.58), k), width: 1.0, radius: 999.0.into() },
        // 在卡片阴影基础上略加深/加扩散，让浮层从内容区里“托”起来
        shadow: Shadow {
            color: with_a(base_shadow.color, (k * 1.15).min(1.0)),
            offset: Vector::new(0.0, base_shadow.offset.y + 2.0),
            blur_radius: base_shadow.blur_radius + 8.0,
        },
        ..Default::default()
    });
    container(card)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Alignment::End)
        .align_x(Alignment::Center)
        .padding(iced::Padding { top: 0.0, right: 0.0, bottom: 30.0 + offset, left: 0.0 })
        .into()
}

/// 弹窗标题下的细分隔线：强调色混合，从左到右渐隐（随弹窗整体淡入）
fn modal_divider<'a>(pal: Pal) -> Element<'a, Msg> {
    container(Space::new().width(Length::Fill).height(Length::Fixed(1.0)))
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(lin_h(mix(pal.border, pal.accent, 0.32), with_a(pal.border, 0.0)).into()),
            ..Default::default()
        })
        .into()
}

fn modal_overlay<'a>(app: &'a App, pal: Pal) -> Element<'a, Msg> {
    // 入场：遮罩淡入 + 卡片整体淡入并从下方 10px 处轻微上滑（关闭立即消失，不再播退场）
    let e = ease_out_cubic(app.modal_t);
    let dark = pal.dark;
    let pal0 = pal;
    let pal = pal.with_alpha(e);
    // 外阴影混入少量强调色：深色主题呈现为克制的 accent 微光，浅色主题保持中性柔和投影
    let shadow_tone = if dark {
        mix(Color::from_rgb8(0x02, 0x03, 0x08), pal0.accent, 0.28)
    } else {
        mix(Color::from_rgb8(0x0f, 0x17, 0x2a), pal0.accent, 0.10)
    };
    let body: Element<'a, Msg> = match app.modal.as_ref() {
        Some(Modal::Text(p)) => {
            let (title, hint) = match p {
                TextPurpose::CpuNew => ("新建 CPU 配置", "将复制当前选中档位的参数作为起点（最多 20 个字符）"),
                TextPurpose::CpuRename(_) => ("重命名 CPU 配置", "输入新的配置名称（最多 20 个字符）"),
                TextPurpose::FcNew => ("新建风扇方案", "新方案使用默认 CPU/GPU 曲线（最多 20 个字符）"),
                TextPurpose::FcRename(_) => ("重命名风扇方案", "输入新的方案名称（最多 20 个字符）"),
                TextPurpose::SceneNew => ("新增场景", "输入场景名称（最多 20 个字符）"),
                TextPurpose::SceneRename(_) => ("重命名场景", "输入新的场景名称（最多 20 个字符）"),
            };
            column![
                text(title).size(17).color(pal.text).font(fnt(iced::font::Weight::Semibold)),
                modal_divider(pal),
                text(hint).size(11).color(pal.dim).line_height(1.5),
                gap(6.0),
                input(pal, "名称", &app.input, Msg::Input),
                gap(8.0),
                row![
                    Space::new().width(Length::Fill),
                    btn_kind(pal, "取消", Msg::ModalClose, BtnKind::Ghost, false),
                    hgap(10.0),
                    btn_kind(pal, "确定", Msg::ModalConfirm, BtnKind::Accent, true),
                ],
            ]
            .spacing(10)
            .into()
        }
        Some(Modal::Confirm(k)) => {
            let (title, body_txt) = match k {
                ConfirmKind::RestoreBackup => {
                    let name = app
                        .backups
                        .first()
                        .and_then(|b| b.get("Name"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    (
                        "恢复最近备份",
                        format!("将覆盖当前设置与自适应学习数据，恢复为备份「{name}」。此操作不可撤销。"),
                    )
                }
                ConfirmKind::ClearAlertHistory => {
                    ("清空温度预警历史", "将清除已保存的温度预警历史记录文件（temp-alert-history.json），无法恢复。".to_string())
                }
                ConfirmKind::ResetAdaptive => {
                    ("重置自适应学习", "将清除已学习到的风扇曲线修正量，恢复为原始曲线。".to_string())
                }
                ConfirmKind::Uninstall => {
                    (
                        "卸载 JiaoLong Control",
                        "将启动卸载程序并退出本软件，移除程序文件、驱动服务与快捷方式；安装目录下的 config 配置与自适应学习数据会保留。"
                            .to_string(),
                    )
                }
            };
            column![
                text(title).size(17).color(pal.text).font(fnt(iced::font::Weight::Semibold)),
                modal_divider(pal),
                text(body_txt).size(12).color(pal.sub).line_height(1.55),
                gap(12.0),
                row![
                    Space::new().width(Length::Fill),
                    btn_kind(pal, "取消", Msg::ModalClose, BtnKind::Ghost, false),
                    hgap(10.0),
                    btn_kind(pal, "确定", Msg::ModalConfirm, BtnKind::Danger, false),
                ],
            ]
            .spacing(10)
            .into()
        }
        None => column![].into(),
    };

    let card = container(body)
        .padding([28, 30])
        .width(Length::Fixed(456.0))
        .style(move |_| container::Style {
            // 背景顶部微混强调色 + 强调色描边：给弹窗边缘一层克制的 accent 微光
            background: Some(lin(mix(pal.panel_hi, pal.accent, 0.05), pal.panel)),
            border: Border { color: mix(pal.border, pal.accent, 0.50), width: 1.0, radius: 18.0.into() },
            shadow: Shadow {
                color: with_a(shadow_tone, (if dark { 0.62 } else { 0.26 }) * e),
                offset: Vector::new(0.0, 12.0),
                blur_radius: 42.0,
            },
            ..Default::default()
        });

    opaque(
        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(iced::Padding { top: (1.0 - e) * 20.0, right: 0.0, bottom: 0.0, left: 0.0 })
            .style(move |_| container::Style {
                background: Some(
                    Color::from_rgba8(3, 6, 14, (if dark { 0.66 } else { 0.32 }) * e).into(),
                ),
                ..Default::default()
            }),
    )
    .into()
}
