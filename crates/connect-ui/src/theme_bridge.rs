//! Exact 2-theme palette matching the approved EasyConnect Light & Dark designs.
//! Light matches the airy ice-aqua desktop & mobile mockups; Dark matches the deep ocean mobile mockup.

use connect_theme::{Color, Palette};
use gpui_kit::{Hsla, rgb};

use crate::settings::AppTheme;

pub fn to_hsla(c: Color) -> Hsla {
    let mut h: Hsla = rgb(c.rgb).into();
    h.a = c.alpha.clamp(0.0, 1.0);
    h
}

pub fn resolve_palette(theme: AppTheme) -> Palette {
    match theme {
        AppTheme::Light => Palette {
            dark: false,
            liquid: false,
            window_bg: Color::rgba(0xEAF4FA, 0.92),
            titlebar_bg: Color::solid(0xEEF5FB),
            sidebar_bg: Color::solid(0xF2F7FC),
            content_bg: Color::rgba(0xEAF4FA, 0.92),
            card_bg: Color::solid(0xFFFFFF),
            bar_bg: Color::solid(0xF2F7FC),
            tile_bg: Color::solid(0xF2F8F8),
            tile_hover: Color::solid(0xE6F2F2),
            border: Color::rgba(0xFFFFFF, 0.98),
            divider: Color::rgba(0x004B50, 0.09),
            text: Color::solid(0x363F4C),
            text_secondary: Color::solid(0x536078),
            text_tertiary: Color::solid(0x889DA2),
            disabled: Color::rgba(0x363F4C, 0.32),
            accent: Color::solid(0x008B8D),
            accent_text: Color::solid(0xFFFFFF),
            focus_ring: Color::solid(0x008B8D),
            hover: Color::rgba(0x008B8D, 0.07),
            pressed: Color::rgba(0x008B8D, 0.12),
            selection: Color::solid(0xE2F4F2),
            selection_border: Color::rgba(0x1DCBC8, 0.65),
            success: Color::solid(0x009B8A),
            warning: Color::solid(0xA66B00),
            danger: Color::solid(0xC42B1C),
        },
        // Deep ocean teal dark mode matching the approved Desktop Dark & Mobile Dark mockups.
        AppTheme::Dark => Palette {
            dark: true,
            liquid: true,
            window_bg: Color::rgba(0x0B141D, 0.88),
            titlebar_bg: Color::solid(0x0C151E),
            sidebar_bg: Color::solid(0x101B27),
            content_bg: Color::rgba(0x101C29, 0.82),
            card_bg: Color::solid(0x0F2127),
            bar_bg: Color::solid(0x0C1C22),
            tile_bg: Color::solid(0x243441),
            tile_hover: Color::solid(0x1B3840),
            border: Color::rgba(0xBDC9D3, 0.54),
            divider: Color::rgba(0xE6F0F2, 0.08),
            text: Color::solid(0xEDF5F6),
            text_secondary: Color::solid(0xE2E9EF),
            text_tertiary: Color::solid(0x6C8990),
            disabled: Color::rgba(0xEDF5F6, 0.30),
            accent: Color::solid(0x008F95),
            accent_text: Color::solid(0xFFFFFF),
            focus_ring: Color::solid(0x5AE0CD),
            hover: Color::rgba(0x5AE0CD, 0.09),
            pressed: Color::rgba(0x5AE0CD, 0.15),
            selection: Color::solid(0x103C41),
            selection_border: Color::rgba(0x70F4EB, 0.95),
            success: Color::solid(0x1ED0BD),
            warning: Color::solid(0xF2C94C),
            danger: Color::solid(0xFF7B89),
        },
    }
}
