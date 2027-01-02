//! Apple-design critically damped motion primitives for EasyConnect Desktop.
//!
//! Principles (WWDC *Designing Fluid Interfaces*):
//! - Critically damped curves (`ease_out_quint`, no gratuitous overshoot) for sheets, tabs, banners, and cards.
//! - Instant pointer-down response via [`PRESS_OPACITY`] and [`PRESS_CARD_OPACITY`].
//! - Strict reduced-motion compliance: every helper checks `enabled` (`self.motion`) first.

use std::time::Duration;

use gpui_kit::*;

/// Critically damped settle duration for window entry and banners.
pub const PANEL_MS: u64 = 220;
/// Snappy duration for tab switches and content transitions.
pub const TAB_MS: u64 = 195;
/// Subtle duration for status notes and inline feedback.
pub const TOAST_MS: u64 = 175;
/// Smooth interpolation duration for progress bars.
pub const PROGRESS_MS: u64 = 180;

/// Instant pointer-down opacity for pill buttons and nav items.
pub const PRESS_OPACITY: f32 = 0.74;
/// Slightly firmer pointer-down opacity for cards and tiles.
pub const PRESS_CARD_OPACITY: f32 = 0.82;

/// Critically damped vertical rise + fade entrance for banners, cards, and toasts.
pub fn enter_rise(
    el: impl IntoElement + 'static,
    key: impl Into<ElementId>,
    enabled: bool,
    rise_px: f32,
    duration_ms: u64,
) -> AnyElement {
    if !enabled {
        return el.into_any_element();
    }
    div()
        .w_full()
        .child(el)
        .with_animation(
            key,
            Animation::new(Duration::from_millis(duration_ms)).with_easing(ease_out_quint()),
            move |d, t| {
                d.relative()
                    .top(px((1.0 - t) * rise_px))
                    .opacity(0.25 + 0.75 * t)
            },
        )
        .into_any_element()
}

/// Critically damped horizontal slide + fade for tab transitions.
pub fn enter_slide_flex(
    el: impl IntoElement + 'static,
    key: impl Into<ElementId>,
    enabled: bool,
    direction: f32,
) -> AnyElement {
    if !enabled || direction == 0.0 {
        return div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .child(el)
            .into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .w_full()
        .child(el)
        .with_animation(
            key,
            Animation::new(Duration::from_millis(TAB_MS)).with_easing(ease_out_quint()),
            move |d, t| {
                let rem = 1.0 - t;
                d.relative()
                    .left(px(direction * 18.0 * rem))
                    .opacity(0.35 + 0.65 * t)
            },
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn apple_hig_timing_tiers_are_ordered() {
        assert!(TOAST_MS <= TAB_MS && TAB_MS <= PANEL_MS);
        assert!(PRESS_CARD_OPACITY > PRESS_OPACITY);
    }
}
