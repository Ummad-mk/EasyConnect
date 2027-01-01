//! Converts `connect-theme` tokens into GPUI colors & window backdrop materials.

use connect_theme::{BackdropPref, Color, Palette};
use gpui_kit::{Hsla, WindowBackgroundAppearance, rgb};

pub fn to_hsla(c: Color) -> Hsla {
    let mut h: Hsla = rgb(c.rgb).into();
    h.a = c.alpha.clamp(0.0, 1.0);
    h
}

/// Map all 6 `BackdropPref` variants onto GPUI's native Windows backdrop materials.
pub fn window_background(backdrop: BackdropPref, reduced_transparency: bool, p: Palette) -> WindowBackgroundAppearance {
    if reduced_transparency || backdrop == BackdropPref::Solid {
        return WindowBackgroundAppearance::Opaque;
    }
    match backdrop {
        BackdropPref::Mica => WindowBackgroundAppearance::MicaBackdrop,
        BackdropPref::MicaAlt => WindowBackgroundAppearance::MicaAltBackdrop,
        BackdropPref::Acrylic | BackdropPref::Glass | BackdropPref::LiquidGlass => {
            if p.window_bg.alpha >= 0.99 {
                WindowBackgroundAppearance::Opaque
            } else {
                WindowBackgroundAppearance::Blurred
            }
        }
        BackdropPref::Solid => WindowBackgroundAppearance::Opaque,
    }
}
