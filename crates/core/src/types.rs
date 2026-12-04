//! Locked domain types shared across the Vellum daemon, Tauri UI, and IPC.

use serde::{Deserialize, Serialize};

/// Active media/playback metadata source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackSource {
    #[default]
    Gsmtc,
    SpotifyPkce,
}

/// Active overlay rendering backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderMode {
    #[default]
    Compositor,
    DllHook,
}

/// Visual layout mode for the lyric overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutMode {
    #[default]
    FrostedMeshCard,
    BorderlessHud,
}

impl LayoutMode {
    /// Converts the layout mode to its `u8` representation for shared-memory IPC.
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::FrostedMeshCard => 0,
            Self::BorderlessHud => 1,
        }
    }

    /// Converts a shared-memory `u8` discriminant back to [`LayoutMode`].
    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::BorderlessHud,
            _ => Self::FrostedMeshCard,
        }
    }
}

/// Connection/health state of the active playback source.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SourceStatus {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    RateLimited { retry_after_secs: u64 },
    Error { message: String },
}

/// User-actionable attention reason surfaced by the daemon to the UI/tray.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum AttentionReason {
    SpotifyAuthRequired,
    SpotifyTokenExpired,
    LyricsNotFound,
    HookInjectionFailed { process_name: String, message: String },
    GameAllowlistPrompt { pid: u32, process_name: String },
}

/// Normalized track metadata from GSMTC or Spotify PKCE.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackMetadata {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: u64,
    pub track_id: Option<String>,
    pub artwork_url: Option<String>,
}

/// Per-word timing inside a synced lyric line.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordTiming {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub byte_start: u16,
    pub byte_len: u16,
}

/// A single lyric line with optional romanization and word-level timings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub text: String,
    pub romanized: Option<String>,
    pub words: Vec<WordTiming>,
}

/// Complete lyric payload for a track.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsPayload {
    pub track_key: String,
    pub synced: bool,
    pub provider: String,
    pub lines: Vec<LyricLine>,
}

/// Five RGBA color stops (`[r, g, b, a]` in `0.0..=1.0`) extracted from album art.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaletteColors {
    pub stops: [[f32; 4]; 5],
}

impl Default for PaletteColors {
    fn default() -> Self {
        Self {
            stops: [
                [0.12, 0.14, 0.22, 0.92],
                [0.24, 0.18, 0.36, 0.92],
                [0.95, 0.95, 0.98, 1.0],
                [0.72, 0.76, 0.88, 0.85],
                [0.45, 0.78, 0.98, 1.0],
            ],
        }
    }
}

/// Live snapshot of daemon state broadcast to the Tauri UI over the control pipe.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OverlaySnapshot {
    pub playing: bool,
    pub paused_by_user: bool,
    pub overlay_visible: bool,
    pub unlocked: bool,
    pub position_ms: u64,
    pub lyric_offset_ms: i64,
    pub overall_opacity: f32,
    pub source: PlaybackSource,
    pub source_status: SourceStatus,
    pub render_mode: RenderMode,
    pub layout_mode: LayoutMode,
    pub track: Option<TrackMetadata>,
    pub palette: PaletteColors,
    pub prev_line: Option<String>,
    pub active_line: Option<String>,
    pub romanized_line: Option<String>,
    pub next_line_1: Option<String>,
    pub next_line_2: Option<String>,
    pub interlude_active: bool,
    pub interlude_progress: f32,
    pub attention: Option<AttentionReason>,
}
