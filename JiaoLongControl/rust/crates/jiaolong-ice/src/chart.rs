//! 近实时曲线与坐标轴：iced canvas 自绘。每帧拷贝一小段 f32（≤120 点）换取零生命周期摩擦。

use std::cell::Cell;

use iced::alignment::Vertical as VAlign;
use iced::widget::canvas;
use iced::widget::canvas::{Geometry, LineDash, LineJoin, Path, Program, Stroke, Style, Text};
use iced::widget::text::Alignment as TextAlign;
use iced::{Color, Length, Point, Rectangle, Renderer, Size, Theme, mouse};

/// 几何缓存：仅当数据/配色变化时重算路径，滚动时直接复用
pub struct ChartState {
    cache: canvas::Cache,
    hash: Cell<u64>,
}

impl Default for ChartState {
    fn default() -> Self {
        Self { cache: canvas::Cache::new(), hash: Cell::new(0) }
    }
}

fn fbits(f: f32) -> u64 {
    f.to_bits() as u64
}

fn fnv(mut h: u64, v: u64) -> u64 {
    for b in v.to_le_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn hash_str(mut h: u64, s: &str) -> u64 {
    for b in s.as_bytes() {
        h = fnv(h, *b as u64);
    }
    h
}

fn hash_color(mut h: u64, c: Color) -> u64 {
    h = fnv(h, fbits(c.r));
    h = fnv(h, fbits(c.g));
    h = fnv(h, fbits(c.b));
    fnv(h, fbits(c.a))
}

fn unit_sep(u: &str) -> &'static str {
    match u.chars().next() {
        Some(c) if c.is_ascii_alphanumeric() => " ",
        _ => "",
    }
}

fn fmt_tick(v: f32, span: f32) -> String {
    let a = v.abs();
    if span >= 20.0 || a >= 100.0 {
        format!("{v:.0}")
    } else if span >= 2.0 || a >= 5.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

pub struct Sparkline {
    data: Vec<f32>,
    min: f32,
    max: f32,
    color: Color,
    fill: Color,
    grid: Color,
    axes: bool,
    unit: &'static str,
    label_color: Color,
    x_start: String,
    x_end: String,
}

impl Sparkline {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        data: impl IntoIterator<Item = f32>,
        min: f32,
        max: f32,
        color: Color,
        fill: Color,
        grid: Color,
    ) -> Self {
        Self {
            data: data.into_iter().collect(),
            min,
            max,
            color,
            fill,
            grid,
            axes: false,
            unit: "",
            label_color: Color::from_rgb8(0x80, 0x88, 0x99),
            x_start: "-120s".into(),
            x_end: "现在".into(),
        }
    }

    /// 打开坐标轴：左侧显示 3 个数值刻度 + 单位，底部显示起止时间。
    pub fn axes(mut self, unit: &'static str, label_color: Color) -> Self {
        self.axes = true;
        self.unit = unit;
        self.label_color = label_color;
        self
    }

    pub fn x_labels(mut self, start: impl Into<String>, end: impl Into<String>) -> Self {
        self.x_start = start.into();
        self.x_end = end.into();
        self
    }
}

impl<Message> Program<Message> for Sparkline {
    type State = ChartState;

    fn draw(
        &self,
        state: &ChartState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut hh = 0xcbf29ce484222325u64;
        for &v in &self.data {
            hh = fnv(hh, fbits(v));
        }
        hh = fnv(hh, fbits(self.min));
        hh = fnv(hh, fbits(self.max));
        hh = hash_color(hh, self.color);
        hh = hash_color(hh, self.fill);
        hh = hash_color(hh, self.grid);
        hh = fnv(hh, u64::from(self.axes));
        hh = hash_str(hh, self.unit);
        hh = hash_str(hh, &self.x_start);
        hh = hash_str(hh, &self.x_end);
        hh = hash_color(hh, self.label_color);

        if state.hash.get() != hh {
            state.cache.clear();
            state.hash.set(hh);
        }
        let geom = state.cache.draw(renderer, bounds.size(), |frame| {
            let w = bounds.width;
            let h = bounds.height;
            let (lx, rx, ty, by) = if self.axes { (48.0_f32, 6.0_f32, 7.0_f32, 15.0_f32) } else { (0.0, 0.0, 2.0, 2.0) };
            let pw = (w - lx - rx).max(8.0);
            let ph = (h - ty - by).max(8.0);
            let lo = self.min;
            let hi = if self.max > lo + 1e-3 { self.max } else { lo + 1.0 };
            let span = hi - lo;
            let ys = |v: f32| -> f32 { ty + (h - ty - by) * (1.0 - ((v - lo) / span).clamp(0.0, 1.0)) };

            if self.axes {
                // 水平网格 + 刻度标签（顶 / 中 / 底）
                let grid = self.grid;
                for i in 0..=4 {
                    let y = ty + ph * i as f32 / 4.0;
                    frame.fill_rectangle(Point::new(lx, y - 0.5), Size::new(pw, 1.0), grid);
                }
                frame.fill_rectangle(Point::new(lx - 0.5, ty), Size::new(1.0, ph), grid);
                for i in [0, 2, 4] {
                    let y = ty + ph * i as f32 / 4.0;
                    let val = hi - span * i as f32 / 4.0;
                    let txt = format!("{}{}{}", fmt_tick(val, span), unit_sep(self.unit), self.unit);
                    frame.fill_text(Text {
                        content: txt,
                        position: Point::new(lx - 6.0, y),
                        color: self.label_color,
                        size: 9.5.into(),
                        align_x: TextAlign::Right,
                        align_y: VAlign::Center,
                        ..Default::default()
                    });
                }
                // x 轴起止标签
                frame.fill_text(Text {
                    content: self.x_start.clone(),
                    position: Point::new(lx, ty + ph + 8.5),
                    color: self.label_color,
                    size: 9.5.into(),
                    align_x: TextAlign::Left,
                    align_y: VAlign::Center,
                    ..Default::default()
                });
                frame.fill_text(Text {
                    content: self.x_end.clone(),
                    position: Point::new(lx + pw, ty + ph + 8.5),
                    color: self.label_color,
                    size: 9.5.into(),
                    align_x: TextAlign::Right,
                    align_y: VAlign::Center,
                    ..Default::default()
                });
            } else {
                for i in 1..4 {
                    let y = h * i as f32 / 4.0;
                    frame.fill_rectangle(Point::new(0.0, y), Size::new(w, 1.0), self.grid);
                }
            }

            if self.data.len() >= 2 {
                let n = self.data.len();
                let xs = |i: usize| -> f32 { lx + i as f32 * (pw / (n - 1) as f32) };

                let line = Path::new(|b| {
                    b.move_to(Point::new(xs(0), ys(self.data[0])));
                    for i in 1..n {
                        b.line_to(Point::new(xs(i), ys(self.data[i])));
                    }
                });
                let base_y = ty + ph;
                let area = Path::new(|b| {
                    b.move_to(Point::new(xs(0), base_y));
                    b.line_to(Point::new(xs(0), ys(self.data[0])));
                    for i in 1..n {
                        b.line_to(Point::new(xs(i), ys(self.data[i])));
                    }
                    b.line_to(Point::new(xs(n - 1), base_y));
                    b.close();
                });
                frame.fill(&area, self.fill);
                frame.stroke(
                    &line,
                    Stroke::default()
                        .with_color(self.color)
                        .with_width(1.8)
                        .with_line_join(LineJoin::Round),
                );
                let last = Point::new(xs(n - 1), ys(self.data[n - 1]));
                frame.fill(&Path::circle(last, 4.8), self.color.scale_alpha(0.22));
                frame.fill(&Path::circle(last, 2.6), self.color);
            }
        });
        vec![geom]
    }
}

pub fn curve<Message: 'static>(
    program: Sparkline,
    height: f32,
) -> iced::Element<'static, Message> {
    canvas::Canvas::new(program).width(Length::Fill).height(Length::Fixed(height)).into()
}

/// 通用 XY 折线/面积图（充电功率曲线、遥测、电池历史等）。
pub struct XYChart {
    pub pts: Vec<(f32, f32)>,
    pub x_min: f32,
    pub x_max: f32,
    pub y_min: f32,
    pub y_max: f32,
    pub color: Color,
    pub fill: Color,
    pub grid: Color,
    pub markers: bool,
    pub zero_line: bool,
    /// 坐标轴与刻度标签
    pub axes: bool,
    pub x_unit: &'static str,
    pub y_unit: &'static str,
    pub label_color: Color,
    /// x 轴标签按「距现在的时间」显示（用于充电功率曲线等时间窗口）
    pub x_seconds_ago: bool,
    /// 叠加曲线
    pub overlay: Vec<(f32, f32)>,
    pub overlay_color: Color,
    /// 纵向高亮区间
    pub band: Option<(f32, f32)>,
    pub band_color: Color,
    pub vline: Option<f32>,
    pub vline_color: Color,
}

impl XYChart {
    pub fn new(
        pts: Vec<(f32, f32)>,
        x_min: f32,
        x_max: f32,
        y_min: f32,
        y_max: f32,
        color: Color,
        fill: Color,
        grid: Color,
    ) -> Self {
        Self {
            pts,
            x_min,
            x_max,
            y_min,
            y_max,
            color,
            fill,
            grid,
            markers: false,
            zero_line: false,
            axes: false,
            x_unit: "",
            y_unit: "",
            label_color: Color::from_rgb8(0x80, 0x88, 0x99),
            x_seconds_ago: false,
            overlay: Vec::new(),
            overlay_color: color,
            band: None,
            band_color: Color::TRANSPARENT,
            vline: None,
            vline_color: Color::from_rgb8(0xE1, 0x1D, 0x48),
        }
    }

    pub fn with_axes(mut self, x_unit: &'static str, y_unit: &'static str, label_color: Color) -> Self {
        self.axes = true;
        self.x_unit = x_unit;
        self.y_unit = y_unit;
        self.label_color = label_color;
        self
    }

    pub fn seconds_ago(mut self) -> Self {
        self.x_seconds_ago = true;
        self
    }
}

impl<Message> Program<Message> for XYChart {
    type State = ChartState;

    fn draw(
        &self,
        state: &ChartState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut hh = 0xcbf29ce484222325u64;
        for &(x, y) in &self.pts {
            hh = fnv(hh, fbits(x));
            hh = fnv(hh, fbits(y));
        }
        for v in [self.x_min, self.x_max, self.y_min, self.y_max] {
            hh = fnv(hh, fbits(v));
        }
        hh = hash_color(hh, self.color);
        hh = hash_color(hh, self.fill);
        hh = hash_color(hh, self.grid);
        hh = fnv(hh, u64::from(self.markers));
        hh = fnv(hh, u64::from(self.zero_line));
        hh = fnv(hh, u64::from(self.axes));
        hh = fnv(hh, u64::from(self.x_seconds_ago));
        hh = hash_str(hh, self.x_unit);
        hh = hash_str(hh, self.y_unit);
        hh = hash_color(hh, self.label_color);
        for &(x, y) in &self.overlay {
            hh = fnv(hh, fbits(x));
            hh = fnv(hh, fbits(y));
        }
        hh = hash_color(hh, self.overlay_color);
        hh = hash_color(hh, self.band_color);
        hh = hash_color(hh, self.vline_color);
        if let Some((a, b)) = self.band {
            hh = fnv(hh, fbits(a));
            hh = fnv(hh, fbits(b));
        }
        if let Some(v) = self.vline {
            hh = fnv(hh, fbits(v));
        }
        if state.hash.get() != hh {
            state.cache.clear();
            state.hash.set(hh);
        }
        let geom = state.cache.draw(renderer, bounds.size(), |frame| {
        let w = bounds.width;
        let h = bounds.height;
        let (lx, rx, ty, by) = if self.axes {
            (46.0_f32, 12.0_f32, 14.0_f32, 20.0_f32)
        } else {
            (8.0_f32, 8.0_f32, 8.0_f32, 8.0_f32)
        };
        let pw = (w - lx - rx).max(8.0);
        let ph = (h - ty - by).max(8.0);
        let xr = (self.x_max - self.x_min).max(1e-3);
        let yr = (self.y_max - self.y_min).max(1e-3);
        let xmap = |x: f32| lx + ((x - self.x_min) / xr).clamp(0.0, 1.0) * pw;
        let ymap = |y: f32| ty + ((self.y_max - y) / yr).clamp(0.0, 1.0) * ph;

        if self.axes {
            // 网格 + 刻度
            for i in 0..=4 {
                let y = ty + ph * i as f32 / 4.0;
                frame.fill_rectangle(Point::new(lx, y - 0.5), Size::new(pw, 1.0), self.grid);
                let val = self.y_max - yr * i as f32 / 4.0;
                let txt = format!("{}{}{}", fmt_tick(val, yr), unit_sep(self.y_unit), self.y_unit);
                frame.fill_text(Text {
                    content: txt,
                    position: Point::new(lx - 6.0, y),
                    color: self.label_color,
                    size: 9.5.into(),
                    align_x: TextAlign::Right,
                    align_y: VAlign::Center,
                    ..Default::default()
                });
            }
            for i in 0..=4 {
                let x = lx + pw * i as f32 / 4.0;
                frame.fill_rectangle(Point::new(x - 0.5, ty), Size::new(1.0, ph), self.grid);
                let val = self.x_min + xr * i as f32 / 4.0;
                let txt = if self.x_seconds_ago {
                    let remain = self.x_max - val;
                    if remain <= 0.5 {
                        "现在".to_string()
                    } else {
                        let secs = remain.round() as i32;
                        format!("-{}:{:02}", secs / 60, secs % 60)
                    }
                } else {
                    fmt_tick(val, xr)
                };
                frame.fill_text(Text {
                    content: txt,
                    position: Point::new(x, ty + ph + 9.0),
                    color: self.label_color,
                    size: 9.5.into(),
                    align_x: TextAlign::Center,
                    align_y: VAlign::Center,
                    ..Default::default()
                });
            }
            frame.fill_rectangle(Point::new(lx - 0.5, ty), Size::new(1.0, ph), self.grid);
            frame.fill_rectangle(Point::new(lx, ty + ph - 0.5), Size::new(pw, 1.0), self.grid);
            if !self.y_unit.is_empty() {
                frame.fill_text(Text {
                    content: self.y_unit.to_string(),
                    position: Point::new(lx, 1.0),
                    color: self.label_color,
                    size: 9.5.into(),
                    align_x: TextAlign::Left,
                    align_y: VAlign::Top,
                    ..Default::default()
                });
            }
            if !self.x_unit.is_empty() {
                frame.fill_text(Text {
                    content: self.x_unit.to_string(),
                    position: Point::new(lx + pw, 1.0),
                    color: self.label_color,
                    size: 9.5.into(),
                    align_x: TextAlign::Right,
                    align_y: VAlign::Top,
                    ..Default::default()
                });
            }
        } else {
            for i in 1..4 {
                let y = ty + ph * i as f32 / 4.0;
                frame.fill_rectangle(Point::new(lx, y), Size::new(pw, 1.0), self.grid);
            }
        }

        if self.zero_line && self.y_min < 0.0 && self.y_max > 0.0 {
            let zy = ymap(0.0);
            frame.fill_rectangle(Point::new(lx, zy - 0.5), Size::new(pw, 1.0), self.label_color.scale_alpha(0.5));
        }
        // 目标温度带
        if let Some((a, b)) = self.band {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            let x1 = xmap(lo);
            let x2 = xmap(hi);
            if x2 > x1 {
                frame.fill_rectangle(Point::new(x1, ty), Size::new(x2 - x1, ph), self.band_color);
                let edge = Stroke { style: Style::Solid(self.band_color.scale_alpha(1.6)), width: 1.0, ..Default::default() };
                frame.stroke(&Path::line(Point::new(x1, ty), Point::new(x1, ty + ph)), edge);
                frame.stroke(&Path::line(Point::new(x2, ty), Point::new(x2, ty + ph)), edge);
            }
        }
        // 当前温度竖线
        if let Some(v) = self.vline {
            if v >= self.x_min && v <= self.x_max {
                let x = xmap(v);
                let st = Stroke { style: Style::Solid(self.vline_color.scale_alpha(0.75)), width: 1.5, ..Default::default() };
                frame.stroke(&Path::line(Point::new(x, ty), Point::new(x, ty + ph)), st);
                frame.fill_rectangle(Point::new(x - 4.0, ty - 3.0), Size::new(8.0, 3.0), self.vline_color);
            }
        }
        if self.pts.len() >= 2 {
            let line = Path::new(|b| {
                let (x0, y0) = self.pts[0];
                b.move_to(Point::new(xmap(x0), ymap(y0)));
                for &(x, y) in &self.pts[1..] {
                    b.line_to(Point::new(xmap(x), ymap(y)));
                }
            });
            let base_y = if self.zero_line && self.y_min < 0.0 && self.y_max > 0.0 {
                ymap(0.0)
            } else {
                ty + ph
            };
            let area = Path::new(|b| {
                let (x0, y0) = self.pts[0];
                b.move_to(Point::new(xmap(x0), base_y));
                b.line_to(Point::new(xmap(x0), ymap(y0)));
                for &(x, y) in &self.pts[1..] {
                    b.line_to(Point::new(xmap(x), ymap(y)));
                }
                if let Some(&(xl, _)) = self.pts.last() {
                    b.line_to(Point::new(xmap(xl), base_y));
                }
                b.close();
            });
            frame.fill(&area, self.fill);
            frame.stroke(
                &line,
                Stroke::default().with_color(self.color).with_width(2.0).with_line_join(LineJoin::Round),
            );
            if self.markers {
                for &(x, y) in &self.pts {
                    let p = Point::new(xmap(x), ymap(y));
                    frame.fill(&Path::circle(p, 5.0), self.color.scale_alpha(0.20));
                    frame.fill(&Path::circle(p, 3.0), self.color);
                    frame.fill(&Path::circle(p, 1.2), Color::WHITE);
                }
            }
        }
        // 叠加曲线（虚线）
        if self.overlay.len() >= 2 {
            let line = Path::new(|b| {
                let (x0, y0) = self.overlay[0];
                b.move_to(Point::new(xmap(x0), ymap(y0)));
                for &(x, y) in &self.overlay[1..] {
                    b.line_to(Point::new(xmap(x), ymap(y)));
                }
            });
            let dash = Stroke {
                style: Style::Solid(self.overlay_color),
                width: 2.2,
                line_join: LineJoin::Round,
                line_dash: LineDash { segments: &[7.0, 4.0], offset: 0 },
                ..Default::default()
            };
            frame.stroke(&line, dash);
        }
        });
        vec![geom]
    }
}

pub fn xy<Message: 'static>(c: XYChart, height: f32) -> iced::Element<'static, Message> {
    canvas::Canvas::new(c).width(Length::Fill).height(Length::Fixed(height)).into()
}

// ─────────────────────────────────────────── 实时运行趋势（多序列：温度 / 风扇转速 / 功耗）

use crate::app::Msg;
use iced::widget::canvas::{Action as CanvasAction, Event as CanvasEvent};

pub struct TrendSeries {
    pub color: Color,
    /// 0=温度(左轴 30~90°C) 1=转速(右轴 0~rpm_max) 2=功耗(按自身量程映射到右轴高度)
    pub axis: u8,
    /// 整条环形缓冲（与 App 共享同一份 Arc，视图层只 clone Arc，不复制数据）
    pub data: std::sync::Arc<Vec<f32>>,
}

pub struct TrendChart {
    pub series: Vec<TrendSeries>,
    /// 窗口左端在 data 中的起始下标：实际绘制 `data[start..]`（最多 window_points 个点）
    pub start: usize,
    pub window_points: usize,
    pub hover: Option<usize>,
    pub grid: Color,
    pub guide: Color,
    pub rpm_max: f32,
}

pub struct TrendState {
    /// 静态层缓存：网格 + 曲线；哈希不含 hover，鼠标移动不会清空/重描曲线
    cache: canvas::Cache,
    hash: std::cell::Cell<u64>,
    /// 悬停层缓存：竖线 + 各序列落点；只在 hover / 静态数据 / 画布尺寸变化时重绘
    hover_cache: canvas::Cache,
    hover_hash: std::cell::Cell<u64>,
    last_hover: std::cell::Cell<Option<Option<usize>>>,
}

impl Default for TrendState {
    fn default() -> Self {
        Self {
            cache: canvas::Cache::new(),
            hash: std::cell::Cell::new(0),
            hover_cache: canvas::Cache::new(),
            hover_hash: std::cell::Cell::new(0),
            last_hover: std::cell::Cell::new(None),
        }
    }
}

const TR_PAD: f32 = 8.0;

impl TrendChart {
    fn n(&self) -> usize {
        self.series.first().map(|s| s.data.len().saturating_sub(self.start)).unwrap_or(0)
    }
    /// 某条序列在当前时间窗内的切片（零拷贝）
    fn window<'a>(&self, s: &'a TrendSeries) -> &'a [f32] {
        s.data.get(self.start..).unwrap_or(&[])
    }
    /// 功耗序列的统一量程上限（所有序列共用，只在重绘时计算一次）
    fn pwr_max(&self) -> f32 {
        let mut pwr_max = 40.0_f32;
        for s in &self.series {
            if s.axis == 2 {
                let peak = self.window(s).iter().copied().filter(|v| v.is_finite()).fold(0.0_f32, f32::max);
                let m = (peak * 1.15 / 10.0).ceil() * 10.0;
                if m > pwr_max {
                    pwr_max = m;
                }
            }
        }
        pwr_max
    }
    fn slot_to_x(&self, slot: f32, w: f32) -> f32 {
        let plot_w = (w - TR_PAD * 2.0).max(1.0);
        TR_PAD + (slot / (self.window_points.max(2) - 1) as f32) * plot_w
    }
    fn x_to_index(&self, x: f32, w: f32) -> Option<usize> {
        let n = self.n();
        if n == 0 {
            return None;
        }
        let plot_w = (w - TR_PAD * 2.0).max(1.0);
        let frac = ((x - TR_PAD) / plot_w).clamp(0.0, 1.0);
        let slot = (frac * (self.window_points.max(2) - 1) as f32).round() as i32;
        let offset = self.window_points.max(n) as i32 - n as i32;
        let idx = (slot - offset.max(0)).clamp(0, n as i32 - 1);
        Some(idx as usize)
    }
}

impl Program<Msg> for TrendChart {
    type State = TrendState;

    fn update(
        &self,
        state: &mut TrendState,
        event: &CanvasEvent,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<CanvasAction<Msg>> {
        let CanvasEvent::Mouse(mev) = event else { return None };
        let new = match mev {
            mouse::Event::CursorMoved { .. } => match cursor.position_in(bounds) {
                Some(p) => self.x_to_index(p.x, bounds.width),
                None => None,
            },
            mouse::Event::CursorLeft => None,
            _ => return None,
        };
        let prev = state.last_hover.get();
        if prev != Some(new) {
            state.last_hover.set(Some(new));
            return Some(CanvasAction::publish(Msg::TrendHover(new)));
        }
        None
    }

    fn draw(
        &self,
        state: &TrendState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        // 静态层哈希：序列数据 / 窗口参数 / 网格配色，不含 hover
        // → 鼠标每动一次只重绘悬停层，不再清空缓存重描 6 条曲线
        let mut hh = 0xcbf29ce484222325u64;
        for s in &self.series {
            hh = hash_color(hh, s.color);
            hh = fnv(hh, s.axis as u64);
            // 序列是只追加（环形裁剪）的共享缓冲：用指针身份 + 长度 + 首尾值即可唯一
            // 判定本轮数据是否变化，避免每帧把 6×1800 个 f32 逐位哈希。
            hh = fnv(hh, s.data.as_ptr() as usize as u64);
            hh = fnv(hh, s.data.len() as u64);
            let sl = self.window(s);
            if let (Some(&first), Some(&last)) = (sl.first(), sl.last()) {
                hh = fnv(hh, fbits(first));
                hh = fnv(hh, fbits(last));
            }
        }
        hh = fnv(hh, self.start as u64);
        hh = fnv(hh, fbits(self.window_points as f32));
        hh = fnv(hh, fbits(self.rpm_max));
        hh = hash_color(hh, self.grid);
        if state.hash.get() != hh {
            state.cache.clear();
            state.hash.set(hh);
        }
        let w = bounds.width;
        let h = bounds.height;
        let pwr_max = self.pwr_max();
        let geom = state.cache.draw(renderer, bounds.size(), |frame| {
            let top = 6.0_f32;
            let bot = h - 6.0;
            let plot_h = (bot - top).max(1.0);
            let y_temp = |v: f32| -> f32 {
                let t = ((v - 30.0) / 60.0).clamp(0.0, 1.0);
                bot - t * plot_h
            };
            let y_rpm = |v: f32| -> f32 {
                let t = (v / self.rpm_max.max(1.0)).clamp(0.0, 1.0);
                bot - t * plot_h
            };
            // 水平网格（5 条：温度 30/45/60/75/90）
            for i in 0..=4 {
                let y = top + plot_h * i as f32 / 4.0;
                frame.fill_rectangle(Point::new(0.0, y), Size::new(w, 1.0), self.grid);
            }
            // 竖向网格：每 1/4 窗口
            for i in 0..=4 {
                let x = self.slot_to_x((self.window_points.max(2) - 1) as f32 * i as f32 / 4.0, w);
                frame.fill_rectangle(Point::new(x, top), Size::new(1.0, plot_h), self.grid);
            }
            let n = self.n();
            if n >= 2 {
                let offset = self.window_points.max(n) - n;
                for s in &self.series {
                    let sl = self.window(s);
                    if sl.len() < 2 {
                        continue;
                    }
                    let path = Path::new(|b| {
                        for (i, &v) in sl.iter().enumerate() {
                            let x = self.slot_to_x((offset + i) as f32, w);
                            let y = match s.axis {
                                0 => y_temp(v),
                                1 => y_rpm(v),
                                _ => bot - ((v / pwr_max).clamp(0.0, 1.0)) * plot_h,
                            };
                            if i == 0 {
                                b.move_to(Point::new(x, y));
                            } else {
                                b.line_to(Point::new(x, y));
                            }
                        }
                    });
                    frame.stroke(
                        &path,
                        Stroke::default().with_color(s.color).with_width(1.6).with_line_join(LineJoin::Round),
                    );
                }
            }
        });

        // 悬停层：独立缓存与独立 Geometry 层，叠在静态层之上；
        // hover 变化只清空这一层，静态曲线几何保持复用。
        let mut hy = hh;
        hy = fnv(hy, self.hover.map(|v| v as u64 + 1).unwrap_or(0));
        hy = hash_color(hy, self.guide);
        hy = fnv(hy, fbits(bounds.width));
        hy = fnv(hy, fbits(bounds.height));
        if state.hover_hash.get() != hy {
            state.hover_cache.clear();
            state.hover_hash.set(hy);
        }
        let hover_geom = state.hover_cache.draw(renderer, bounds.size(), |frame| {
            let (Some(hi), true) = (self.hover, self.n() >= 1) else {
                return;
            };
            let n = self.n();
            if hi >= n {
                return;
            }
            let top = 6.0_f32;
            let bot = h - 6.0;
            let plot_h = (bot - top).max(1.0);
            let offset = self.window_points.max(n) - n;
            let x = self.slot_to_x((offset + hi) as f32, w);
            frame.fill_rectangle(Point::new(x, top), Size::new(1.0, plot_h), self.guide);
            for s in &self.series {
                let sl = self.window(s);
                if hi >= sl.len() {
                    continue;
                }
                let v = sl[hi];
                let y = match s.axis {
                    0 => bot - ((v - 30.0) / 60.0).clamp(0.0, 1.0) * plot_h,
                    1 => bot - (v / self.rpm_max.max(1.0)).clamp(0.0, 1.0) * plot_h,
                    _ => bot - ((v / pwr_max).clamp(0.0, 1.0)) * plot_h,
                };
                frame.fill(&Path::circle(Point::new(x, y), 5.5), s.color.scale_alpha(0.25));
                frame.fill(&Path::circle(Point::new(x, y), 3.2), s.color);
                frame.fill(&Path::circle(Point::new(x, y), 1.3), Color::WHITE);
            }
        });
        vec![geom, hover_geom]
    }
}

pub fn trend(c: TrendChart, height: f32) -> iced::Element<'static, Msg> {
    canvas::Canvas::new(c).width(Length::Fill).height(Length::Fixed(height)).into()
}
