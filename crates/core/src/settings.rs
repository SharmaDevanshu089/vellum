//! Persistent user configuration stored at `%LOCALAPPDATA%\Vellum\settings.json`.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::types::{LayoutMode, PlaybackSource, RenderMode};

/// Relative overlay placement and size on a specific monitor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MonitorBounds {
    pub monitor_id: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Default for MonitorBounds {
    fn default() -> Self {
        Self {
            monitor_id: "primary".to_string(),
            x: 80,
            y: 80,
            width: 520,
            height: 220,
        }
    }
}

/// Global hotkey bindings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyConfig {
    pub toggle_visibility: String,
    pub toggle_unlock: String,
    pub offset_earlier: String,
    pub offset_later: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            toggle_visibility: "Ctrl+Shift+L".to_string(),
            toggle_unlock: "Ctrl+Shift+U".to_string(),
            offset_earlier: "Ctrl+Shift+Left".to_string(),
            offset_later: "Ctrl+Shift+Right".to_string(),
        }
    }
}

/// Process allowlist entry for automatic or prompted DX11/DX12 DLL hook injection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowlistEntry {
    pub process_name: String,
    pub auto_inject: bool,
    pub notes: Option<String>,
}

/// Root persistent settings for Vellum.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VellumSettings {
    pub onboarding_complete: bool,
    pub playback_source: PlaybackSource,
    pub render_mode: RenderMode,
    pub layout_mode: LayoutMode,
    pub overall_opacity: f32,
    pub lyric_offset_ms: i64,
    pub enable_romanization: bool,
    pub enable_word_karaoke: bool,
    pub enable_word_scale: bool,
    pub word_scale_factor: f32,
    pub enable_word_borders: bool,
    pub enable_card_border: bool,
    pub enable_adaptive_colors: bool,
    pub shadow_intensity: f32,
    pub enable_line_animations: bool,
    pub enable_depth_blur: bool,
    pub enable_auto_fade: bool,
    pub invert_backdrop: bool,
    pub enable_word_sync_providers: bool,
    pub show_interlude_dots: bool,
    pub spotify_client_id: Option<String>,
    pub hotkeys: HotkeyConfig,
    pub monitor_bounds: HashMap<String, MonitorBounds>,
    pub allowlist: Vec<AllowlistEntry>,
    pub auto_inject_focused_game: bool,
}

impl Default for VellumSettings {
    fn default() -> Self {
        Self {
            onboarding_complete: false,
            playback_source: PlaybackSource::Gsmtc,
            render_mode: RenderMode::Compositor,
            layout_mode: LayoutMode::FrostedMeshCard,
            overall_opacity: 0.92,
            lyric_offset_ms: 0,
            enable_romanization: true,
            enable_word_karaoke: true,
            enable_word_scale: true,
            word_scale_factor: 1.25,
            enable_word_borders: true,
            enable_card_border: true,
            enable_adaptive_colors: false,
            shadow_intensity: 0.25,
            enable_line_animations: true,
            enable_depth_blur: true,
            enable_auto_fade: true,
            invert_backdrop: false,
            enable_word_sync_providers: true,
            show_interlude_dots: true,
            spotify_client_id: None,
            hotkeys: HotkeyConfig::default(),
            monitor_bounds: HashMap::new(),
            allowlist: Vec::new(),
            auto_inject_focused_game: false,
        }
    }
}

/// Errors returned while loading or saving [`VellumSettings`].
#[derive(Debug)]
pub enum SettingsError {
    MissingLocalAppData,
    Io(io::Error),
    Json(serde_json::Error),
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingLocalAppData => {
                write!(f, "LOCALAPPDATA environment variable is not set")
            }
            Self::Io(e) => write!(f, "settings I/O error: {e}"),
            Self::Json(e) => write!(f, "settings JSON error: {e}"),
        }
    }
}

impl std::error::Error for SettingsError {}

impl From<io::Error> for SettingsError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<serde_json::Error> for SettingsError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

impl VellumSettings {
    /// Returns the canonical settings file path: `%LOCALAPPDATA%\Vellum\settings.json`.
    pub fn default_path() -> Result<PathBuf, SettingsError> {
        let base = std::env::var_os("LOCALAPPDATA").ok_or(SettingsError::MissingLocalAppData)?;
        Ok(PathBuf::from(base).join("Vellum").join("settings.json"))
    }

    /// Loads settings from `%LOCALAPPDATA%\Vellum\settings.json`, returning
    /// [`VellumSettings::default`] if the file does not exist yet.
    pub fn load_default() -> Result<Self, SettingsError> {
        let path = Self::default_path()?;
        Self::load_from_path(&path)
    }

    /// Saves settings to `%LOCALAPPDATA%\Vellum\settings.json`.
    pub fn save_default(&self) -> Result<(), SettingsError> {
        let path = Self::default_path()?;
        self.save_to_path(&path)
    }

    /// Loads settings from `path`, returning defaults if `path` does not exist.
    pub fn load_from_path(path: &Path) -> Result<Self, SettingsError> {
        match fs::read_to_string(path) {
            Ok(raw) => Ok(serde_json::from_str(&raw)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(SettingsError::Io(e)),
        }
    }

    /// Atomically writes settings to `path`, creating parent directories as needed.
    pub fn save_to_path(&self, path: &Path) -> Result<(), SettingsError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, json)?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_and_missing_file_default() {
        let temp_dir = std::env::temp_dir().join(format!(
            "vellum_settings_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = temp_dir.join("Vellum").join("settings.json");

        let loaded_missing = VellumSettings::load_from_path(&path).expect("missing file -> default");
        assert_eq!(loaded_missing, VellumSettings::default());

        let mut custom = VellumSettings {
            onboarding_complete: true,
            playback_source: PlaybackSource::SpotifyPkce,
            lyric_offset_ms: -250,
            ..Default::default()
        };
        custom.allowlist.push(AllowlistEntry {
            process_name: "eldenring.exe".to_string(),
            auto_inject: true,
            notes: None,
        });
        custom.monitor_bounds.insert(
            "DISPLAY1".to_string(),
            MonitorBounds {
                monitor_id: "DISPLAY1".to_string(),
                x: 120,
                y: 240,
                width: 600,
                height: 260,
            },
        );

        custom.save_to_path(&path).expect("save settings");
        let reloaded = VellumSettings::load_from_path(&path).expect("reload settings");
        assert_eq!(reloaded, custom);

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
