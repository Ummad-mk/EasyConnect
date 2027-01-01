//! Standalone EasySystem theme tokens, backdrop contracts, and optional read-only
//! EasySpace (`%APPDATA%\rustyfiles\settings.toml`) reader.
//!
//! Ported from EasyShell's `crates/easydock/src/theme.rs` and `settings.rs`
//! (MIT-licensed, Ummad-mk/EasyShell). EasyConnect stays 100% usable without EasySpace.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const THEME_CONTRACT_VERSION: u32 = 1;

/// Original EasyConnect brand palette inspired by `assests/easyconnect.png` (teal/aqua, no orange).
pub const BRAND_OCEAN: u32 = 0x0D1B22;
pub const BRAND_GLASS_TEAL: u32 = 0x15343C;
pub const BRAND_TEAL: u32 = 0x008F95;
pub const BRAND_AQUA: u32 = 0x64E2CF;
pub const BRAND_SILVER: u32 = 0xE6F0F2;

/// Glass rendering mode requested by the user (Q07).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlassMode {
    Standard,
    #[default]
    Frosted,
    Liquid,
    Adaptive,
}

impl GlassMode {
    pub const ALL: &'static [GlassMode] = &[
        GlassMode::Standard,
        GlassMode::Frosted,
        GlassMode::Liquid,
        GlassMode::Adaptive,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            GlassMode::Standard => "Standard",
            GlassMode::Frosted => "Frosted Glass",
            GlassMode::Liquid => "Liquid Glass",
            GlassMode::Adaptive => "Adaptive Glass",
        }
    }
}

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

    pub const fn opaque(self) -> Self {
        Self {
            rgb: self.rgb,
            alpha: 1.0,
        }
    }

    pub fn css_rgba(&self) -> String {
        let r = (self.rgb >> 16) & 0xff;
        let g = (self.rgb >> 8) & 0xff;
        let b = self.rgb & 0xff;
        format!("rgba({r}, {g}, {b}, {:.3})", self.alpha.clamp(0.0, 1.0))
    }

    /// Relative luminance per WCAG 2.1 (ignoring alpha).
    pub fn relative_luminance(self) -> f32 {
        fn chan(c: u32) -> f32 {
            let s = c as f32 / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        let r = (self.rgb >> 16) & 0xff;
        let g = (self.rgb >> 8) & 0xff;
        let b = self.rgb & 0xff;
        0.2126 * chan(r) + 0.7152 * chan(g) + 0.0722 * chan(b)
    }

    /// WCAG contrast ratio between two opaque colors (1.0..=21.0).
    pub fn contrast_ratio(self, other: Color) -> f32 {
        let (l1, l2) = (self.relative_luminance(), other.relative_luminance());
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }
}

/// All 8 registered theme presets matching EasySpace (`EasyShell/crates/easydock/src/settings.rs`).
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
    /// Accepts both `"emperor_dark"` (`code()`) and `"emperordark"` (`EasyShell` serde `lowercase`).
    #[serde(alias = "emperordark")]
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

    pub const fn label(self) -> &'static str {
        match self {
            ThemePref::System => "System",
            ThemePref::Light => "Light",
            ThemePref::Dark => "Dark",
            ThemePref::Black => "OLED Black",
            ThemePref::Translucent => "Translucent",
            ThemePref::Acrylic => "Acrylic",
            ThemePref::Emperor => "Emperor",
            ThemePref::EmperorDark => "Emperor Dark",
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            ThemePref::System => "system",
            ThemePref::Light => "light",
            ThemePref::Dark => "dark",
            ThemePref::Black => "black",
            ThemePref::Translucent => "translucent",
            ThemePref::Acrylic => "acrylic",
            ThemePref::Emperor => "emperor",
            ThemePref::EmperorDark => "emperor_dark",
        }
    }

    pub fn from_easyspace_code(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            "black" => Some(Self::Black),
            "translucent" => Some(Self::Translucent),
            "acrylic" => Some(Self::Acrylic),
            "emperor" => Some(Self::Emperor),
            "emperor_dark" | "emperordark" => Some(Self::EmperorDark),
            _ => None,
        }
    }
}

/// All 6 window backdrop materials matching EasySpace (`BackdropPref` + `LiquidGlass`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropPref {
    #[default]
    Mica,
    #[serde(alias = "micaalt")]
    MicaAlt,
    Acrylic,
    Glass,
    #[serde(alias = "liquidglass")]
    LiquidGlass,
    Solid,
}

impl BackdropPref {
    pub const ALL: &'static [BackdropPref] = &[
        BackdropPref::Mica,
        BackdropPref::MicaAlt,
        BackdropPref::Acrylic,
        BackdropPref::Glass,
        BackdropPref::LiquidGlass,
        BackdropPref::Solid,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            BackdropPref::Mica => "Mica",
            BackdropPref::MicaAlt => "Mica Alt",
            BackdropPref::Acrylic => "Acrylic",
            BackdropPref::Glass => "Glass",
            BackdropPref::LiquidGlass => "Liquid Glass",
            BackdropPref::Solid => "Solid",
        }
    }

    pub fn from_easyspace_code(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mica" => Some(Self::Mica),
            "mica_alt" | "micaalt" => Some(Self::MicaAlt),
            "acrylic" => Some(Self::Acrylic),
            "glass" => Some(Self::Glass),
            "liquid_glass" | "liquidglass" => Some(Self::LiquidGlass),
            "solid" => Some(Self::Solid),
            _ => None,
        }
    }
}

/// UI spacing density preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    Compact,
    #[default]
    Regular,
}

/// Versioned appearance contract independent of EasySpace process lifetime.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThemeContract {
    pub version: u32,
    pub follow_easyspace: bool,
    pub pref: ThemePref,
    pub backdrop: BackdropPref,
    #[serde(default)]
    pub glass_mode: GlassMode,
    pub opacity: f32,
    #[serde(default = "default_blur")]
    pub blur_strength: f32,
    #[serde(default = "default_reflection")]
    pub reflection_strength: f32,
    pub accent_override: Option<u32>,
    pub reduced_motion: bool,
    pub reduced_transparency: bool,
    pub high_contrast: bool,
    pub density: Density,
    pub corner_radius: f32,
}

fn default_blur() -> f32 {
    0.70
}

fn default_reflection() -> f32 {
    0.35
}

impl Default for ThemeContract {
    fn default() -> Self {
        Self {
            version: THEME_CONTRACT_VERSION,
            // Default to EasyConnect's own clean frosted glass (teal/aqua brand accent, no orange).
            follow_easyspace: false,
            pref: ThemePref::Dark,
            backdrop: BackdropPref::Glass,
            glass_mode: GlassMode::Frosted,
            opacity: 0.54,
            blur_strength: default_blur(),
            reflection_strength: default_reflection(),
            accent_override: Some(BRAND_TEAL),
            reduced_motion: false,
            reduced_transparency: false,
            high_contrast: false,
            density: Density::Regular,
            corner_radius: 14.0,
        }
    }
}

impl ThemeContract {
    /// Resolve this contract into a concrete [`Palette`], honoring high-contrast,
    /// reduced-transparency, opaque backdrop, glass mode, and accent overrides.
    pub fn resolve(&self, system_dark: bool, system_accent: Option<u32>) -> Palette {
        let mut p = Palette::resolve(self.pref, system_dark, self.opacity);
        // Single-layer frosted glass over DWM blur (never double-stack opaque backgrounds).
        if p.dark && !matches!(self.pref, ThemePref::Black | ThemePref::EmperorDark) {
            let alpha = self.opacity.clamp(0.28, 0.92);
            match self.glass_mode {
                GlassMode::Standard => {}
                GlassMode::Frosted => {
                    p.window_bg = Color::rgba(0x0E1418, alpha);
                    p.titlebar_bg = Color::rgba(0x000000, 0.0);
                    p.sidebar_bg = Color::rgba(0x000000, 0.14);
                    p.content_bg = Color::rgba(0x000000, 0.0);
                    p.card_bg = Color::rgba(0xFFFFFF, 0.055);
                    p.tile_bg = Color::rgba(0xFFFFFF, 0.045);
                    p.tile_hover = Color::rgba(0xFFFFFF, 0.09);
                    p.border = Color::rgba(0xFFFFFF, 0.11);
                    p.divider = Color::rgba(0xFFFFFF, 0.08);
                    p.text = Color::solid(0xF0F4F5);
                    p.text_secondary = Color::rgba(0xE6F0F2, 0.70);
                    p.text_tertiary = Color::rgba(0xE6F0F2, 0.48);
                    p.hover = Color::rgba(0xFFFFFF, 0.07);
                    p.selection = Color::rgba(BRAND_TEAL, 0.24);
                    p.selection_border = Color::rgba(BRAND_AQUA, 0.50);
                }
                GlassMode::Liquid => {
                    p.liquid = true;
                    p.window_bg = Color::rgba(0x0E1418, (alpha - 0.12).clamp(0.24, 0.72));
                    p.titlebar_bg = Color::rgba(0x000000, 0.0);
                    p.sidebar_bg = Color::rgba(0x000000, 0.10);
                    p.content_bg = Color::rgba(0x000000, 0.0);
                    p.card_bg = Color::rgba(0xFFFFFF, 0.05);
                    p.tile_bg = Color::rgba(0xFFFFFF, 0.04);
                    p.tile_hover = Color::rgba(0xFFFFFF, 0.10);
                    p.border = Color::rgba(0xFFFFFF, 0.16);
                    p.divider = Color::rgba(0xFFFFFF, 0.10);
                    p.text = Color::solid(0xF2F7F8);
                    p.text_secondary = Color::rgba(0xE6F0F2, 0.74);
                    p.text_tertiary = Color::rgba(0xE6F0F2, 0.52);
                    p.hover = Color::rgba(0xFFFFFF, 0.09);
                    p.selection = Color::rgba(BRAND_TEAL, 0.28);
                    p.selection_border = Color::rgba(BRAND_AQUA, 0.65);
                }
                GlassMode::Adaptive => {
                    p.window_bg = Color::rgba(0x11181C, (alpha + 0.06).clamp(0.40, 0.88));
                    p.titlebar_bg = Color::rgba(0x000000, 0.0);
                    p.sidebar_bg = Color::rgba(0x000000, 0.16);
                    p.content_bg = Color::rgba(0x000000, 0.0);
                    p.card_bg = Color::rgba(0xFFFFFF, 0.065);
                    p.tile_bg = Color::rgba(0xFFFFFF, 0.05);
                    p.tile_hover = Color::rgba(0xFFFFFF, 0.10);
                    p.border = Color::rgba(0xFFFFFF, 0.12);
                    p.divider = Color::rgba(0xFFFFFF, 0.09);
                    p.text = Color::solid(0xF0F4F5);
                    p.text_secondary = Color::rgba(0xE6F0F2, 0.72);
                    p.text_tertiary = Color::rgba(0xE6F0F2, 0.50);
                    p.hover = Color::rgba(0xFFFFFF, 0.075);
                    p.selection = Color::rgba(BRAND_TEAL, 0.26);
                    p.selection_border = Color::rgba(BRAND_AQUA, 0.55);
                }
            }
        }
        if let Some(accent) = self.accent_override.or(system_accent)
            && !matches!(self.pref, ThemePref::Emperor | ThemePref::EmperorDark)
        {
            p.accent = Color::solid(accent);
            p.selection_border = Color::rgba(accent, 0.65);
            p.focus_ring = Color::solid(accent);
            p.accent_text = if p.accent.relative_luminance() > 0.45 {
                Color::solid(0x091318)
            } else {
                Color::solid(0xFFFFFF)
            };
        }
        if self.reduced_transparency || self.backdrop == BackdropPref::Solid {
            p = p.opaque_fallback();
        }
        if self.high_contrast {
            p = p.high_contrast_variant();
        }
        p
    }
}

/// Optional read-only subset parsed from EasySpace's `%APPDATA%\rustyfiles\settings.toml`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EasySpaceAppearance {
    pub theme: Option<ThemePref>,
    pub backdrop: Option<BackdropPref>,
    pub opacity: Option<f32>,
    pub accent_rgb: Option<u32>,
}

/// Locate EasySpace's `settings.toml` if present; never creates or modifies it.
pub fn easyspace_settings_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    if let Ok(appdata) = std::env::var("APPDATA") {
        let p = PathBuf::from(appdata).join("rustyfiles").join("settings.toml");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Parse an EasySpace `settings.toml` string leniently (never fails on unknown keys).
pub fn parse_easyspace_toml(raw: &str) -> EasySpaceAppearance {
    let Ok(val) = toml::from_str::<toml::Value>(raw) else {
        return EasySpaceAppearance::default();
    };
    let theme = val
        .get("theme")
        .and_then(|v| v.as_str())
        .and_then(ThemePref::from_easyspace_code);
    let backdrop = val
        .get("backdrop")
        .and_then(|v| v.as_str())
        .and_then(BackdropPref::from_easyspace_code);
    let opacity = val
        .get("glass_opacity")
        .or_else(|| val.get("opacity"))
        .and_then(|v| v.as_float())
        .map(|f| (f as f32).clamp(0.15, 1.0));
    let accent_rgb = val
        .get("accent")
        .or_else(|| val.get("accent_color"))
        .and_then(|v| v.as_str())
        .and_then(parse_hex_rgb);
    EasySpaceAppearance {
        theme,
        backdrop,
        opacity,
        accent_rgb,
    }
}

fn parse_hex_rgb(s: &str) -> Option<u32> {
    let h = s.trim().trim_start_matches('#');
    if h.len() == 6 {
        u32::from_str_radix(h, 16).ok()
    } else {
        None
    }
}

/// Read EasySpace appearance once (zero polling, returns `None` when EasySpace is absent).
pub fn read_easyspace_appearance() -> Option<EasySpaceAppearance> {
    let path = easyspace_settings_path()?;
    let raw = std::fs::read_to_string(path).ok()?;
    Some(parse_easyspace_toml(&raw))
}

/// Resolved palette matching EasySpace's `Palette` surface roles plus semantic UX tokens.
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
    pub disabled: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub focus_ring: Color,
    pub hover: Color,
    pub pressed: Color,
    pub selection: Color,
    pub selection_border: Color,
    pub success: Color,
    pub warning: Color,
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

    /// Return a solid opaque equivalent for reduced-transparency / Solid backdrop fallback.
    pub fn opaque_fallback(self) -> Self {
        let base_bg = if self.dark { 0x1E1E1E } else { 0xF3F3F3 };
        let card = if self.dark { 0x2A2A2A } else { 0xFFFFFF };
        Self {
            liquid: false,
            window_bg: if self.window_bg.alpha < 0.99 {
                Color::solid(base_bg)
            } else {
                self.window_bg
            },
            titlebar_bg: Color::solid(base_bg),
            sidebar_bg: Color::solid(if self.dark { 0x181818 } else { 0xECECEC }),
            content_bg: Color::solid(if self.dark { 0x202020 } else { 0xFAFAFA }),
            card_bg: if self.card_bg.alpha < 0.99 {
                Color::solid(card)
            } else {
                self.card_bg
            },
            bar_bg: Color::solid(card),
            ..self
        }
    }

    /// High-contrast variant prioritizing crisp borders and >= 7:1 text contrast.
    pub fn high_contrast_variant(self) -> Self {
        if self.dark {
            Self {
                liquid: false,
                window_bg: Color::solid(0x000000),
                titlebar_bg: Color::solid(0x000000),
                sidebar_bg: Color::solid(0x000000),
                content_bg: Color::solid(0x000000),
                card_bg: Color::solid(0x000000),
                bar_bg: Color::solid(0x000000),
                border: Color::solid(0xFFFFFF),
                divider: Color::solid(0xFFFFFF),
                text: Color::solid(0xFFFFFF),
                text_secondary: Color::solid(0xFFFFFF),
                text_tertiary: Color::solid(0xE0E0E0),
                accent: Color::solid(0x1AEBFF),
                accent_text: Color::solid(0x000000),
                focus_ring: Color::solid(0xFFFF00),
                selection_border: Color::solid(0xFFFF00),
                ..self
            }
        } else {
            Self {
                liquid: false,
                window_bg: Color::solid(0xFFFFFF),
                titlebar_bg: Color::solid(0xFFFFFF),
                sidebar_bg: Color::solid(0xFFFFFF),
                content_bg: Color::solid(0xFFFFFF),
                card_bg: Color::solid(0xFFFFFF),
                bar_bg: Color::solid(0xFFFFFF),
                border: Color::solid(0x000000),
                divider: Color::solid(0x000000),
                text: Color::solid(0x000000),
                text_secondary: Color::solid(0x000000),
                text_tertiary: Color::solid(0x262626),
                accent: Color::solid(0x003D99),
                accent_text: Color::solid(0xFFFFFF),
                focus_ring: Color::solid(0x000000),
                selection_border: Color::solid(0x000000),
                ..self
            }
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
            text_tertiary: Color::rgba(0x000000, 0.48),
            disabled: Color::rgba(0x000000, 0.36),
            accent: Color::solid(accent),
            accent_text: Color::solid(0xFFFFFF),
            focus_ring: Color::solid(accent),
            hover: Color::rgba(0x000000, 0.04),
            pressed: Color::rgba(0x000000, 0.07),
            selection: Color::rgba(0x000000, 0.06),
            selection_border: Color::rgba(accent, 0.55),
            success: Color::solid(0x0F7B0F),
            warning: Color::solid(0x9D5D00),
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
            text_secondary: Color::rgba(0xFFFFFF, 0.72),
            text_tertiary: Color::rgba(0xFFFFFF, 0.50),
            disabled: Color::rgba(0xFFFFFF, 0.36),
            accent: Color::solid(accent),
            accent_text: Color::rgba(0x000000, 0.90),
            focus_ring: Color::solid(accent),
            hover: Color::rgba(0xFFFFFF, 0.06),
            pressed: Color::rgba(0xFFFFFF, 0.10),
            selection: Color::rgba(0xFFFFFF, 0.085),
            selection_border: Color::rgba(accent, 0.55),
            success: Color::solid(0x6CCB5F),
            warning: Color::solid(0xFCE100),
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
            text_tertiary: Color::rgba(0xFFFFFF, 0.52),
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
            disabled: Color::rgba(0x1A1A1A, 0.38),
            accent: Color::solid(0xC59B27),
            accent_text: Color::solid(0xFFFFFF),
            focus_ring: Color::solid(0x9E7B13),
            hover: Color::rgba(0xD4AF37, 0.11),
            pressed: Color::rgba(0xD4AF37, 0.20),
            selection: Color::rgba(0xD4AF37, 0.15),
            selection_border: Color::solid(0xD4AF37),
            success: Color::solid(0x0F7B0F),
            warning: Color::solid(0x8A5200),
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
            disabled: Color::rgba(0xFFFFFF, 0.36),
            accent: Color::solid(0xD4AF37),
            accent_text: Color::solid(0x09090B),
            focus_ring: Color::solid(0xF0CE65),
            hover: Color::rgba(0xD4AF37, 0.14),
            pressed: Color::rgba(0xD4AF37, 0.24),
            selection: Color::rgba(0xD4AF37, 0.20),
            selection_border: Color::solid(0xD4AF37),
            success: Color::solid(0x6CCB5F),
            warning: Color::solid(0xFCE100),
            danger: Color::solid(0xE84B3C),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_eight_themes_and_six_backdrops_resolve() {
        assert_eq!(ThemePref::ALL.len(), 8);
        assert_eq!(BackdropPref::ALL.len(), 6);
        for &pref in ThemePref::ALL {
            for &backdrop in BackdropPref::ALL {
                let contract = ThemeContract {
                    pref,
                    backdrop,
                    ..ThemeContract::default()
                };
                let p_light = contract.resolve(false, None);
                let p_dark = contract.resolve(true, Some(0x3B82F6));
                assert!((0.0..=1.0).contains(&p_light.window_bg.alpha));
                assert!((0.0..=1.0).contains(&p_dark.window_bg.alpha));
                if backdrop == BackdropPref::Solid {
                    assert_eq!(p_light.window_bg.alpha, 1.0);
                    assert_eq!(p_dark.card_bg.alpha, 1.0);
                }
            }
        }
    }

    #[test]
    fn easyspace_emperordark_alias_and_toml_parse() {
        let parsed = parse_easyspace_toml(
            r##"
theme = "emperordark"
backdrop = "acrylic"
glass_opacity = 0.65
accent = "#3B82F6"
unknown_future_key = true
"##,
        );
        assert_eq!(parsed.theme, Some(ThemePref::EmperorDark));
        assert_eq!(parsed.backdrop, Some(BackdropPref::Acrylic));
        assert_eq!(parsed.opacity, Some(0.65));
        assert_eq!(parsed.accent_rgb, Some(0x3B82F6));
    }

    #[test]
    fn high_contrast_meets_wcag_aa_and_aaa() {
        for &dark in &[false, true] {
            let hc = ThemeContract {
                high_contrast: true,
                ..ThemeContract::default()
            }
            .resolve(dark, None);
            assert!(hc.text.contrast_ratio(hc.window_bg) >= 7.0);
            assert!(hc.accent_text.contrast_ratio(hc.accent) >= 4.5);
        }
    }
}
