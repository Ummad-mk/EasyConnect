//! EasySystem theme tokens & backdrop preferences ported from EasyShell's
//! `crates/easydock/src/theme.rs` and `settings.rs` (MIT-licensed, Ummad-mk/EasyShell).
//! Kept completely standalone so EasyConnect never depends on EasyShell at runtime.

use serde::{Deserialize, Serialize};

/// RGBA color token (0xRRGGBB + alpha 0.0..=1.0).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Color {
    pub rgb: u32,
    pub alpha: f32,
}

impl Color {
    pub const fn solid(rgb: u32) -> Self {
        Self { rgb, alpha: 1.0 }
    }

    pub const fn rgba(rgb: u32, alpha: f32) -> Self {
        Self { rgb, alpha }
    }

    pub fn css_rgba(&self) -> String {
        let r = (self.rgb >> 16) & 0xff;
        let g = (self.rgb >> 8) & 0xff;
        let b = self.rgb & 0xff;
        format!("rgba({r}, {g}, {b}, {:.3})", self.alpha.clamp(0.0, 1.0))
    }
}

/// Theme presets matching EasyShell's `ThemePref`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
    Black,
    Translucent,
    Acrylic,
    Emperor,
    EmperorDark,
}

impl ThemePref {
    pub const ALL: &'static [ThemePref] = &[
        ThemePref::System,
        ThemePref::Light,
        ThemePref::Dark,
        ThemePref::Black,
        ThemePref::Translucent,
        ThemePref::Acrylic,
        ThemePref::Emperor,
        ThemePref::EmperorDark,
    ];
}

/// Window backdrop material matching EasyShell's `BackdropPref` / `WidgetThemeStyle`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropPref {
    #[default]
    Mica,
    MicaAlt,
    Acrylic,
    Glass,
    LiquidGlass,
    Solid,
}

/// Resolved palette matching EasyShell's `Palette` surface roles.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Palette {
    pub dark: bool,
    pub liquid: bool,
    pub window_bg: Color,
    pub titlebar_bg: Color,
    pub sidebar_bg: Color,
    pub content_bg: Color,
    pub card_bg: Color,
    pub bar_bg: Color,
    pub tile_bg: Color,
    pub tile_hover: Color,
    pub border: Color,
    pub divider: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_tertiary: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub hover: Color,
    pub pressed: Color,
    pub selection: Color,
    pub selection_border: Color,
    pub danger: Color,
}

impl Palette {
    pub fn resolve(pref: ThemePref, system_dark: bool, opacity: f32) -> Self {
        match pref {
            ThemePref::System => {
                if system_dark {
                    Self::dark()
                } else {
                    Self::light()
                }
            }
            ThemePref::Light => Self::light(),
            ThemePref::Dark => Self::dark(),
            ThemePref::Black => Self::black(),
            ThemePref::Translucent => Self::translucent(system_dark, opacity),
            ThemePref::Acrylic => Self::acrylic(system_dark, opacity),
            ThemePref::Emperor => Self::emperor(),
            ThemePref::EmperorDark => Self::emperor_dark(),
        }
    }

    pub fn light() -> Self {
        let accent = 0x005FB8;
        Self {
            dark: false,
            liquid: false,
            window_bg: Color::rgba(0xF3F3F3, 0.30),
            titlebar_bg: Color::rgba(0xEBEBEB, 0.0),
            sidebar_bg: Color::rgba(0xFFFFFF, 0.0),
            content_bg: Color::rgba(0xFFFFFF, 0.50),
            card_bg: Color::solid(0xF9F9F9),
            bar_bg: Color::rgba(0xF9F9F9, 0.0),
            tile_bg: Color::rgba(0xFFFFFF, 0.70),
            tile_hover: Color::rgba(0xF9F9F9, 0.50),
            border: Color::rgba(0x000000, 0.07),
            divider: Color::rgba(0x000000, 0.07),
            text: Color::rgba(0x000000, 0.90),
            text_secondary: Color::rgba(0x000000, 0.62),
            text_tertiary: Color::rgba(0x000000, 0.45),
            accent: Color::solid(accent),
            accent_text: Color::solid(0xFFFFFF),
            hover: Color::rgba(0x000000, 0.04),
            pressed: Color::rgba(0x000000, 0.07),
            selection: Color::rgba(0x000000, 0.06),
            selection_border: Color::rgba(accent, 0.55),
            danger: Color::solid(0xC42B1C),
        }
    }

    pub fn dark() -> Self {
        let accent = 0x60CDFF;
        Self {
            dark: true,
            liquid: false,
            window_bg: Color::rgba(0x202020, 0.40),
            titlebar_bg: Color::rgba(0x1C1C1C, 0.0),
            sidebar_bg: Color::rgba(0x000000, 0.0),
            content_bg: Color::rgba(0x141414, 0.45),
            card_bg: Color::solid(0x2C2C2C),
            bar_bg: Color::rgba(0x2C2C2C, 0.0),
            tile_bg: Color::rgba(0xFFFFFF, 0.0512),
            tile_hover: Color::rgba(0xFFFFFF, 0.0837),
            border: Color::rgba(0xFFFFFF, 0.08),
            divider: Color::rgba(0xFFFFFF, 0.07),
            text: Color::rgba(0xFFFFFF, 0.94),
            text_secondary: Color::rgba(0xFFFFFF, 0.70),
            text_tertiary: Color::rgba(0xFFFFFF, 0.46),
            accent: Color::solid(accent),
            accent_text: Color::rgba(0x000000, 0.90),
            hover: Color::rgba(0xFFFFFF, 0.06),
            pressed: Color::rgba(0xFFFFFF, 0.10),
            selection: Color::rgba(0xFFFFFF, 0.085),
            selection_border: Color::rgba(accent, 0.55),
            danger: Color::solid(0xFF99A4),
        }
    }

    pub fn black() -> Self {
        Self {
            window_bg: Color::solid(0x000000),
            titlebar_bg: Color::rgba(0x000000, 0.0),
            sidebar_bg: Color::rgba(0x000000, 0.0),
            content_bg: Color::solid(0x000000),
            card_bg: Color::solid(0x0A0A0A),
            bar_bg: Color::rgba(0x000000, 0.0),
            tile_bg: Color::rgba(0xFFFFFF, 0.04),
            tile_hover: Color::rgba(0xFFFFFF, 0.08),
            border: Color::rgba(0xFFFFFF, 0.14),
            divider: Color::rgba(0xFFFFFF, 0.12),
            text: Color::solid(0xFFFFFF),
            text_secondary: Color::rgba(0xFFFFFF, 0.72),
            text_tertiary: Color::rgba(0xFFFFFF, 0.50),
            hover: Color::rgba(0xFFFFFF, 0.08),
            pressed: Color::rgba(0xFFFFFF, 0.12),
            selection: Color::rgba(0xFFFFFF, 0.11),
            ..Self::dark()
        }
    }

    pub fn translucent(dark: bool, opacity: f32) -> Self {
        let base = if dark { Self::dark() } else { Self::light() };
        let alpha = opacity.clamp(0.15, 0.85);
        let card_alpha = (alpha + 0.30).clamp(0.48, 0.88);
        let bar_alpha = (alpha + 0.14).clamp(0.30, 0.82);
        if dark {
            Self {
                liquid: true,
                window_bg: Color::rgba(0x16181D, alpha),
                titlebar_bg: Color::rgba(0x16181D, 0.0),
                sidebar_bg: Color::rgba(0x16181D, (alpha * 0.65).clamp(0.10, 0.55)),
                content_bg: Color::rgba(0x121418, alpha),
                card_bg: Color::rgba(0x1E2026, card_alpha),
                bar_bg: Color::rgba(0x1C1E24, bar_alpha),
                tile_bg: Color::rgba(0xFFFFFF, 0.08),
                tile_hover: Color::rgba(0xFFFFFF, 0.14),
                border: Color::rgba(0xFFFFFF, 0.18),
                divider: Color::rgba(0xFFFFFF, 0.12),
                ..base
            }
        } else {
            Self {
                liquid: true,
                window_bg: Color::rgba(0xF4F6FA, alpha),
                titlebar_bg: Color::rgba(0xF4F6FA, 0.0),
                sidebar_bg: Color::rgba(0xF4F6FA, (alpha * 0.65).clamp(0.10, 0.55)),
                content_bg: Color::rgba(0xFFFFFF, alpha),
                card_bg: Color::rgba(0xFFFFFF, card_alpha),
                bar_bg: Color::rgba(0xF6F8FB, bar_alpha),
                tile_bg: Color::rgba(0xFFFFFF, 0.45),
                tile_hover: Color::rgba(0xFFFFFF, 0.65),
                border: Color::rgba(0x000000, 0.14),
                divider: Color::rgba(0x000000, 0.10),
                ..base
            }
        }
    }

    pub fn acrylic(dark: bool, opacity: f32) -> Self {
        let base = Self::translucent(dark, (opacity + 0.08).clamp(0.20, 0.85));
        let alpha = (opacity + 0.06).clamp(0.20, 0.85);
        if dark {
            Self {
                window_bg: Color::rgba(0x1C1F26, alpha),
                card_bg: Color::rgba(0x23262F, (alpha + 0.30).clamp(0.55, 0.90)),
                bar_bg: Color::rgba(0x1E2129, (alpha + 0.16).clamp(0.35, 0.84)),
                border: Color::rgba(0xFFFFFF, 0.22),
                divider: Color::rgba(0xFFFFFF, 0.14),
                ..base
            }
        } else {
            Self {
                window_bg: Color::rgba(0xF6F8FC, alpha),
                card_bg: Color::rgba(0xFFFFFF, (alpha + 0.32).clamp(0.58, 0.92)),
                bar_bg: Color::rgba(0xF8FAFE, (alpha + 0.18).clamp(0.38, 0.86)),
                border: Color::rgba(0x000000, 0.16),
                divider: Color::rgba(0x000000, 0.11),
                ..base
            }
        }
    }

    pub fn emperor() -> Self {
        Self {
            dark: false,
            liquid: false,
            window_bg: Color::solid(0xFFFFFF),
            titlebar_bg: Color::solid(0xFFFFFF),
            sidebar_bg: Color::solid(0xFFFFFF),
            content_bg: Color::solid(0xFFFFFF),
            card_bg: Color::solid(0xFFFFFF),
            bar_bg: Color::solid(0xFFFFFF),
            tile_bg: Color::solid(0xFFFFFF),
            tile_hover: Color::solid(0xFFFDF5),
            border: Color::solid(0xD4AF37),
            divider: Color::solid(0xD4AF37),
            text: Color::solid(0x1A1A1A),
            text_secondary: Color::solid(0x5C5035),
            text_tertiary: Color::solid(0x8C7B53),
            accent: Color::solid(0xC59B27),
            accent_text: Color::solid(0xFFFFFF),
            hover: Color::rgba(0xD4AF37, 0.11),
            pressed: Color::rgba(0xD4AF37, 0.20),
            selection: Color::rgba(0xD4AF37, 0.15),
            selection_border: Color::solid(0xD4AF37),
            danger: Color::solid(0xC42B1C),
        }
    }

    pub fn emperor_dark() -> Self {
        Self {
            dark: true,
            liquid: false,
            window_bg: Color::solid(0x09090B),
            titlebar_bg: Color::solid(0x09090B),
            sidebar_bg: Color::solid(0x09090B),
            content_bg: Color::solid(0x09090B),
            card_bg: Color::solid(0x111114),
            bar_bg: Color::solid(0x09090B),
            tile_bg: Color::solid(0x111114),
            tile_hover: Color::solid(0x1A1812),
            border: Color::solid(0xD4AF37),
            divider: Color::solid(0xD4AF37),
            text: Color::solid(0xFFFFFF),
            text_secondary: Color::solid(0xD4C59A),
            text_tertiary: Color::solid(0x9E8E63),
            accent: Color::solid(0xD4AF37),
            accent_text: Color::solid(0x09090B),
            hover: Color::rgba(0xD4AF37, 0.14),
            pressed: Color::rgba(0xD4AF37, 0.24),
            selection: Color::rgba(0xD4AF37, 0.20),
            selection_border: Color::solid(0xD4AF37),
            danger: Color::solid(0xE84B3C),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_easyshell_presets_resolve_and_clamp_opacity() {
        for &pref in ThemePref::ALL {
            let p_light = Palette::resolve(pref, false, 0.0);
            let p_dark = Palette::resolve(pref, true, 5.0);
            assert!((0.0..=1.0).contains(&p_light.window_bg.alpha));
            assert!((0.0..=1.0).contains(&p_dark.window_bg.alpha));
        }
        assert!(Palette::translucent(true, 0.38).liquid);
        assert_eq!(Palette::emperor().border.rgb, 0xD4AF37);
        assert_eq!(Palette::emperor_dark().window_bg.rgb, 0x09090B);
    }
}
