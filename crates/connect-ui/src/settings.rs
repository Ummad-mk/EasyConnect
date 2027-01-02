//! Persistent versioned UI settings (`%LOCALAPPDATA%\EasyConnect\ui-settings.json`).
//! Strictly 2 themes (`Light` and `Dark`) matching the approved mobile & desktop design.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const UI_SETTINGS_VERSION: u32 = 2;

/// Exact 2-theme selector matching both desktop and Android apps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppTheme {
    Light,
    #[default]
    Dark,
}

impl AppTheme {
    pub const ALL: &'static [AppTheme] = &[AppTheme::Light, AppTheme::Dark];

    pub const fn label(self) -> &'static str {
        match self {
            AppTheme::Light => "Light",
            AppTheme::Dark => "Dark",
        }
    }
}

/// Q01: First-run startup preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupMode {
    #[default]
    OpenWithApp,
    ManualOnly,
    StartWithWindows,
}

impl StartupMode {
    pub const ALL: &'static [StartupMode] = &[
        StartupMode::OpenWithApp,
        StartupMode::ManualOnly,
        StartupMode::StartWithWindows,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            StartupMode::OpenWithApp => "Start when I open EasyConnect",
            StartupMode::ManualOnly => "Manual only",
            StartupMode::StartWithWindows => "Start with Windows (tray)",
        }
    }
}

/// Q20: Selectable performance profile (High Performance is the default for new installs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerformanceProfile {
    #[default]
    HighPerformance,
    Balanced,
    Eco,
    Adaptive,
}

impl PerformanceProfile {
    pub const ALL: &'static [PerformanceProfile] = &[
        PerformanceProfile::HighPerformance,
        PerformanceProfile::Balanced,
        PerformanceProfile::Eco,
        PerformanceProfile::Adaptive,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            PerformanceProfile::HighPerformance => "High Performance",
            PerformanceProfile::Balanced => "Balanced",
            PerformanceProfile::Eco => "Eco",
            PerformanceProfile::Adaptive => "Adaptive",
        }
    }
}

/// Q15: Four device visibility modes (Paired only by default).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisibilityMode {
    #[default]
    PairedOnly,
    Everyone,
    Everyone10Min,
    Hidden,
}

impl VisibilityMode {
    pub const ALL: &'static [VisibilityMode] = &[
        VisibilityMode::PairedOnly,
        VisibilityMode::Everyone,
        VisibilityMode::Everyone10Min,
        VisibilityMode::Hidden,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            VisibilityMode::PairedOnly => "Paired only",
            VisibilityMode::Everyone => "Everyone",
            VisibilityMode::Everyone10Min => "10 minutes",
            VisibilityMode::Hidden => "Hidden",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UiSettings {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub app_theme: AppTheme,
    #[serde(default = "default_opacity")]
    pub opacity: u8,
    #[serde(default = "default_highlight")]
    pub highlight: u8,
    #[serde(default)]
    pub frosted: bool,
    #[serde(default)]
    pub startup_mode: StartupMode,
    #[serde(default)]
    pub performance_profile: PerformanceProfile,
    #[serde(default)]
    pub visibility_mode: VisibilityMode,
    #[serde(default = "default_receive_dir")]
    pub receive_dir: String,
    #[serde(default = "default_true")]
    pub completion_sound: bool,
    #[serde(default)]
    pub favorite_peers: Vec<String>,
}

fn default_opacity() -> u8 {
    88
}
fn default_highlight() -> u8 {
    64
}

fn default_version() -> u32 {
    UI_SETTINGS_VERSION
}

fn default_true() -> bool {
    true
}

pub fn default_state_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("EasyConnect");
    }
    PathBuf::from(".easyconnect")
}

fn default_receive_dir() -> String {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
        .unwrap_or_else(|| default_state_dir().join("Received"))
        .to_string_lossy()
        .into_owned()
}

pub fn settings_path() -> PathBuf {
    default_state_dir().join("ui-settings.json")
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            version: UI_SETTINGS_VERSION,
            app_theme: AppTheme::Dark,
            opacity: default_opacity(),
            highlight: default_highlight(),
            frosted: false,
            startup_mode: StartupMode::default(),
            performance_profile: PerformanceProfile::HighPerformance,
            visibility_mode: VisibilityMode::default(),
            receive_dir: default_receive_dir(),
            completion_sound: true,
            favorite_peers: Vec::new(),
        }
    }
}

impl UiSettings {
    pub fn load() -> Self {
        let path = settings_path();
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let mut settings: Self = serde_json::from_str(&raw).unwrap_or_default();
        if PathBuf::from(&settings.receive_dir) == default_state_dir().join("Received")
            || settings.receive_dir.is_empty()
        {
            settings.receive_dir = default_receive_dir();
        }
        settings
    }

    pub fn save(&self) -> Result<(), String> {
        let path = settings_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        Ok(())
    }
}
