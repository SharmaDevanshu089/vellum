//! Lyrics retrieval, multi-format parsing, word-sweep timing generation, and
//! SQLite caching.

pub mod cache;
pub mod lrclib;
pub mod netease;
pub mod parser;
pub mod spotify_lyrics;
pub mod word_timing;

use crate::types::{LyricsPayload, TrackMetadata};

use self::cache::{CachedLyrics, LyricsCache};
use self::lrclib::{LrclibClient, LrclibFetchResult};
use self::netease::NeteaseClient;
use self::spotify_lyrics::SpotifyLyricsClient;

/// Builds a stable normalized cache key for a track.
pub fn track_key(track: &TrackMetadata) -> String {
    format!(
        "{}|{}|{}",
        track.artist.trim().to_ascii_lowercase(),
        track.title.trim().to_ascii_lowercase(),
        track.duration_ms / 1_000
    )
}

/// Looks up lyrics in `cache` first, querying `client` on a miss and persisting
/// positive or definitive-negative results (never caching transient HTTP errors).
pub async fn fetch_or_load_lyrics(
    cache: &LyricsCache,
    client: &LrclibClient,
    track: &TrackMetadata,
) -> LrclibFetchResult {
    let key = track_key(track);
    if let Ok(cached) = cache.get_lyrics(&key) {
        match cached {
            CachedLyrics::Hit(payload) => return LrclibFetchResult::Found(payload),
            CachedLyrics::NegativeHit => return LrclibFetchResult::NotFound,
            CachedLyrics::Miss => {}
        }
    }

    let fetched = client.fetch_lyrics(&key, track).await;
    match &fetched {
        LrclibFetchResult::Found(payload) => {
            let _ = cache.put_lyrics(&key, payload);
        }
        LrclibFetchResult::NotFound => {
            let _ = cache.put_negative_hit(&key);
        }
        LrclibFetchResult::TransientError(_) => {
            // Never cache transient HTTP/network failures.
        }
    }
    fetched
}

/// Multi-provider lyric fetcher:
/// 1. Opt-in Spotify `color-lyrics` (when `sp_dc` + `track_id` are present)
/// 2. LRCLIB (YAML word-sync -> Enhanced/Standard LRC)
/// 3. NetEase YRC word-sync upgrade when LRCLIB lacks word-level timestamps
pub async fn fetch_lyrics_with_providers(
    lrclib: &LrclibClient,
    netease: &NeteaseClient,
    spotify_lyrics: &SpotifyLyricsClient,
    track: &TrackMetadata,
    enable_word_sync_providers: bool,
) -> LrclibFetchResult {
    let key = track_key(track);

    if let (Some(tid), Some(sp_dc)) = (track.track_id.as_deref(), spotify_lyrics::load_sp_dc()) {
        if let Some(payload) = spotify_lyrics.fetch_color_lyrics(&key, tid, &sp_dc).await {
            return LrclibFetchResult::Found(payload);
        }
    }

    let lrclib_res = lrclib.fetch_lyrics(&key, track).await;
    if !enable_word_sync_providers {
        return lrclib_res;
    }

    let needs_word_upgrade = match &lrclib_res {
        LrclibFetchResult::Found(p) => !p.lines.iter().any(|l| !l.words.is_empty()),
        LrclibFetchResult::NotFound => true,
        LrclibFetchResult::TransientError(_) => false,
    };

    if needs_word_upgrade {
        if let Some(yrc_payload) = netease.fetch_word_synced(&key, track).await {
            return LrclibFetchResult::Found(yrc_payload);
        }
    }

    lrclib_res
}

/// Finds the active lyric line index for `position_ms` (already adjusted by
/// `offset_ms`) in a synced [`LyricsPayload`].
pub fn active_line_index(payload: &LyricsPayload, adjusted_pos_ms: u64) -> Option<usize> {
    if !payload.synced || payload.lines.is_empty() {
        return None;
    }
    let idx = payload
        .lines
        .partition_point(|line| line.start_ms <= adjusted_pos_ms);
    if idx == 0 {
        None
    } else {
        Some(idx - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::LyricLine;

    #[test]
    fn active_line_index_tracks_position() {
        let payload = LyricsPayload {
            track_key: "k".to_string(),
            synced: true,
            provider: "lrclib:lrc".to_string(),
            lines: vec![
                LyricLine {
                    start_ms: 5_000,
                    ..Default::default()
                },
                LyricLine {
                    start_ms: 10_000,
                    ..Default::default()
                },
            ],
        };
        assert_eq!(active_line_index(&payload, 4_999), None);
        assert_eq!(active_line_index(&payload, 5_000), Some(0));
        assert_eq!(active_line_index(&payload, 9_999), Some(0));
        assert_eq!(active_line_index(&payload, 10_000), Some(1));
    }
}
