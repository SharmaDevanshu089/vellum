//! LRCLIB HTTP client with title normalization and duration-matched search fallback.

use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde::Deserialize;

use crate::types::{LyricsPayload, TrackMetadata};

use super::parser::{parse_lrclib_payload, RawLrclibTrack};

const LRCLIB_BASE_URL: &str = "https://lrclib.net";

/// Canonical `User-Agent` header required by LRCLIB.
pub fn user_agent() -> String {
    format!(
        "Vellum/{} (https://github.com/SharmaDevanshu089/vellum)",
        env!("CARGO_PKG_VERSION")
    )
}

/// Outcome of an LRCLIB lookup, distinguishing definitive misses from transient
/// network/HTTP failures (which must never be negative-cached).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LrclibFetchResult {
    Found(LyricsPayload),
    NotFound,
    TransientError(String),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrclibResponse {
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    has_word_sync: bool,
    lyricsfile: Option<String>,
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
}

impl LrclibResponse {
    fn into_raw(self) -> RawLrclibTrack {
        RawLrclibTrack {
            instrumental: self.instrumental,
            has_word_sync: self.has_word_sync,
            lyricsfile: self.lyricsfile,
            synced_lyrics: self.synced_lyrics,
            plain_lyrics: self.plain_lyrics,
        }
    }
}

/// Async LRCLIB API client.
#[derive(Clone)]
pub struct LrclibClient {
    http: Client,
    base_url: String,
}

impl Default for LrclibClient {
    fn default() -> Self {
        Self::new()
    }
}

impl LrclibClient {
    /// Creates a new LRCLIB client targeting `https://lrclib.net`.
    pub fn new() -> Self {
        Self::with_base_url(LRCLIB_BASE_URL)
    }

    /// Creates a client targeting a custom base URL (useful for mock server tests).
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        let http = Client::builder()
            .user_agent(user_agent())
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
        }
    }

    /// Fetches lyrics for `track` via `GET /api/get`, falling back to
    /// `GET /api/search` with normalized title (`(Remastered)`, `feat.`, `[Live]`
    /// stripped) and closest-duration matching.
    pub async fn fetch_lyrics(&self, track_key: &str, track: &TrackMetadata) -> LrclibFetchResult {
        match self.fetch_exact(track_key, track).await {
            LrclibFetchResult::Found(payload) => return LrclibFetchResult::Found(payload),
            LrclibFetchResult::TransientError(err) => {
                return LrclibFetchResult::TransientError(err);
            }
            LrclibFetchResult::NotFound => {}
        }

        let clean_title = normalize_title(&track.title);
        let clean_artist = normalize_artist(&track.artist);
        self.search_closest(track_key, &clean_title, &clean_artist, track.duration_ms)
            .await
    }

    async fn fetch_exact(&self, track_key: &str, track: &TrackMetadata) -> LrclibFetchResult {
        let url = format!("{}/api/get", self.base_url);
        let mut req = self.http.get(&url).query(&[
            ("track_name", track.title.as_str()),
            ("artist_name", track.artist.as_str()),
        ]);
        if let Some(ref album) = track.album {
            if !album.trim().is_empty() {
                req = req.query(&[("album_name", album.as_str())]);
            }
        }
        let duration_secs = (track.duration_ms / 1_000).to_string();
        if track.duration_ms > 0 {
            req = req.query(&[("duration", duration_secs.as_str())]);
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => return LrclibFetchResult::TransientError(e.to_string()),
        };

        match resp.status() {
            StatusCode::OK => match resp.json::<LrclibResponse>().await {
                Ok(body) => match parse_lrclib_payload(track_key, &body.into_raw()) {
                    Some(payload) => LrclibFetchResult::Found(payload),
                    None => LrclibFetchResult::NotFound,
                },
                Err(e) => LrclibFetchResult::TransientError(format!("invalid LRCLIB JSON: {e}")),
            },
            StatusCode::NOT_FOUND => LrclibFetchResult::NotFound,
            s if s.is_server_error() || s == StatusCode::TOO_MANY_REQUESTS => {
                LrclibFetchResult::TransientError(format!("LRCLIB HTTP {}", s.as_u16()))
            }
            other => LrclibFetchResult::TransientError(format!("LRCLIB HTTP {}", other.as_u16())),
        }
    }

    async fn search_closest(
        &self,
        track_key: &str,
        clean_title: &str,
        clean_artist: &str,
        target_duration_ms: u64,
    ) -> LrclibFetchResult {
        let url = format!("{}/api/search", self.base_url);
        let resp = match self
            .http
            .get(&url)
            .query(&[("track_name", clean_title), ("artist_name", clean_artist)])
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => return LrclibFetchResult::TransientError(e.to_string()),
        };

        match resp.status() {
            StatusCode::OK => match resp.json::<Vec<LrclibResponse>>().await {
                Ok(candidates) => select_best_candidate(track_key, candidates, target_duration_ms),
                Err(e) => LrclibFetchResult::TransientError(format!("invalid search JSON: {e}")),
            },
            StatusCode::NOT_FOUND => LrclibFetchResult::NotFound,
            other => LrclibFetchResult::TransientError(format!("LRCLIB search HTTP {}", other.as_u16())),
        }
    }
}

fn select_best_candidate(
    track_key: &str,
    candidates: Vec<LrclibResponse>,
    target_duration_ms: u64,
) -> LrclibFetchResult {
    let target_secs = target_duration_ms as f64 / 1_000.0;
    let mut parsed: Vec<(f64, bool, LyricsPayload)> = Vec::new();

    for cand in candidates {
        let dur_diff = match cand.duration {
            Some(d) if target_duration_ms > 0 => (d - target_secs).abs(),
            _ => 0.0,
        };
        if let Some(payload) = parse_lrclib_payload(track_key, &cand.into_raw()) {
            let is_synced = payload.synced;
            parsed.push((dur_diff, is_synced, payload));
        }
    }

    parsed.sort_by(|a, b| {
        // Prefer synced lyrics when duration difference is within 4s; otherwise closest duration.
        let close_a = a.0 <= 4.0;
        let close_b = b.0 <= 4.0;
        match (close_a, close_b) {
            (true, true) => b.1.cmp(&a.1).then_with(|| a.0.total_cmp(&b.0)),
            _ => a.0.total_cmp(&b.0).then_with(|| b.1.cmp(&a.1)),
        }
    });

    match parsed.into_iter().next() {
        Some((_, _, payload)) => LrclibFetchResult::Found(payload),
        None => LrclibFetchResult::NotFound,
    }
}

/// Strips noisy release suffixes such as `(Remastered)`, `(Remastered 2011)`,
/// `[Live]`, `(feat. ...)`, and `- Remastered` from track titles for fallback search.
pub fn normalize_title(title: &str) -> String {
    let mut s = strip_bracketed_tags(title, '(', ')');
    s = strip_bracketed_tags(&s, '[', ']');

    // Strip trailing `feat. ...` / `ft. ...` or `- Remastered...`
    for marker in [" feat.", " ft.", " featuring ", " - remaster", " - live"] {
        let lower = s.to_ascii_lowercase();
        if let Some(idx) = lower.find(marker) {
            s.truncate(idx);
        }
    }

    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Keeps the primary artist before `feat.`, `ft.`, or `,` for broader search.
pub fn normalize_artist(artist: &str) -> String {
    let mut s = artist.to_string();
    for marker in [" feat.", " ft.", ","] {
        let lower = s.to_ascii_lowercase();
        if let Some(idx) = lower.find(marker) {
            s.truncate(idx);
        }
    }
    s.trim().to_string()
}

fn strip_bracketed_tags(input: &str, open: char, close: char) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(start) = rest.find(open) {
        out.push_str(&rest[..start]);
        let after = &rest[start + open.len_utf8()..];
        if let Some(end) = after.find(close) {
            let inside = after[..end].to_ascii_lowercase();
            let is_noise = [
                "remaster",
                "live",
                "feat.",
                "ft.",
                "featuring",
                "deluxe",
                "mono",
                "stereo",
                "version",
                "edit",
                "mix",
            ]
            .iter()
            .any(|kw| inside.contains(kw));
            if !is_noise {
                out.push(open);
                out.push_str(&after[..end]);
                out.push(close);
            }
            rest = &after[end + close.len_utf8()..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agent_matches_vellum_format() {
        let ua = user_agent();
        assert!(ua.starts_with("Vellum/"));
        assert!(ua.contains("https://github.com/SharmaDevanshu089/vellum"));
    }

    #[test]
    fn normalizes_remastered_live_and_feat_titles() {
        assert_eq!(
            normalize_title("Bohemian Rhapsody (Remastered 2011)"),
            "Bohemian Rhapsody"
        );
        assert_eq!(
            normalize_title("Hotel California [Live] (feat. Don Felder)"),
            "Hotel California"
        );
        assert_eq!(
            normalize_title("Starboy feat. Daft Punk"),
            "Starboy"
        );
        assert_eq!(normalize_artist("Daft Punk, Pharrell Williams"), "Daft Punk");
    }

    #[test]
    fn selects_closest_duration_synced_candidate() {
        let c1 = LrclibResponse {
            duration: Some(240.0),
            instrumental: false,
            has_word_sync: false,
            lyricsfile: None,
            synced_lyrics: Some("[00:05.00]Wrong length".to_string()),
            plain_lyrics: None,
        };
        let c2 = LrclibResponse {
            duration: Some(181.0),
            instrumental: false,
            has_word_sync: false,
            lyricsfile: None,
            synced_lyrics: Some("[00:05.00]Right length".to_string()),
            plain_lyrics: None,
        };
        let res = select_best_candidate("k", vec![c1, c2], 180_000);
        match res {
            LrclibFetchResult::Found(p) => assert_eq!(p.lines[0].text, "Right length"),
            other => panic!("unexpected result: {other:?}"),
        }
    }
}
