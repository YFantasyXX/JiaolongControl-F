//! UI 动画时钟与缓动：所有动画由 `Msg::AnimTick`（仅在 `App::animating()` 为真时订阅 16ms）
//! 按真实帧间隔推进，到达目标即精确吸附并停止订阅，空闲时零唤醒。

/// 侧边栏展开/收起：指数缓出（ease-out expo）时间常数（秒）。
/// 约 240ms 走完 99% 行程，剩余 ≤0.4%（约 0.6px）时吸附到目标，整体约 270ms 收尾。
pub const SIDEBAR_TAU_SECS: f32 = 0.050;
/// 侧边栏吸附阈值（占 78↔236 全程的比例）：到达即精确落位，保证 16ms 订阅能停止
pub const SIDEBAR_SNAP: f32 = 0.004;

/// 页面切换：淡入 + 上移 12px 的时长（秒）
pub const PAGE_SECS: f32 = 0.22;
/// 弹窗入场：遮罩淡入 + 卡片上滑的时长（秒）
pub const MODAL_SECS: f32 = 0.16;
/// Toast 入场（上滑 + 淡入）与退场（上移 + 淡出）时长（秒）
pub const TOAST_IN_SECS: f32 = 0.18;
pub const TOAST_OUT_SECS: f32 = 0.16;

#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 缓出三次：起步快、收尾平稳（用于淡入、上滑入场）
#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// 缓入三次：起步轻、收尾快（用于淡出离场）
#[inline]
pub fn ease_in_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t
}
