//! Core Vellum engine: playback tracking (GSMTC + Spotify PKCE), lyrics
//! fetching/parsing/caching, album-art palette extraction, multi-script
//! romanization, persistent settings, and Named Pipe control IPC.

pub mod control_ipc;
pub mod logging;
pub mod lyrics;
pub mod palette;
pub mod playback;
pub mod romanize;
pub mod settings;
pub mod types;
