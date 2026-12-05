//! Opt-in Spotify `color-lyrics` provider using a user-supplied `sp_dc` cookie
//! stored in Windows Credential Manager.

use std::time::Duration;

use reqwest::Client;
use serde::Deserialize;

use crate::types::{LyricLine, LyricsPayload};

const KEYRING_SERVICE: &str = "vellum";
const KEYRING_SP_DC_USER: &str = "spotify_sp_dc";

pub fn save_sp_dc(cookie: &str) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_SP_DC_USER)
        .map_err(|e| format!("keyring init error: {e}"))?;
    entry
        .set_password(cookie.trim())
        .map_err(|e| format!("keyring save error: {e}"))
}

pub fn load_sp_dc() -> Option<String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_SP_DC_USER).ok()?;
    entry
        .get_password()
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn clear_sp_dc() {
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_SP_DC_USER) {
        let _ = entry.delete_credential();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WebAccessTokenResponse {
    access_token: Option<String>,
}

#[derive(Deserialize)]
struct ColorLyricsResponse {
    lyrics: Option<ColorLyricsBody>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ColorLyricsBody {
    #[serde(default)]
    sync_type: String,
    #[serde(default)]
    lines: Vec<ColorLyricLine>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ColorLyricLine {
    #[serde(default)]
    start_time_ms: String,
    #[serde(default)]
    words: String,
}

#[derive(Clone)]
pub struct SpotifyLyricsClient {
    http: Client,
}

impl Default for SpotifyLyricsClient {
    fn default() -> Self {
        Self::new()
    }
}

impl SpotifyLyricsClient {
    pub fn new() -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(6))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
            .build()
            .unwrap_or_else(|_| Client::new());
        Self { http }
    }

    pub async fn fetch_color_lyrics(
        &self,
        track_key: &str,
        track_id: &str,
        sp_dc: &str,
    ) -> Option<LyricsPayload> {
        let token_resp: WebAccessTokenResponse = self
            .http
            .get("https://open.spotify.com/get_access_token?reason=transport&productType=web_player")
            .header("Cookie", format!("sp_dc={sp_dc}"))
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;

        let token = token_resp.access_token?;
        let url = format!(
            "https://spclient.wg.spotify.com/color-lyrics/v2/track/{track_id}?format=json&market=from_token"
        );
        let raw_json = self
            .http
            .get(&url)
            .bearer_auth(&token)
            .header("app-platform", "WebPlayer")
            .send()
            .await
            .ok()?
            .text()
            .await
            .ok()?;

        parse_color_lyrics_json(track_key, &raw_json)
    }
}

pub fn parse_color_lyrics_json(track_key: &str, raw_json: &str) -> Option<LyricsPayload> {
    let resp: ColorLyricsResponse = serde_json::from_str(raw_json).ok()?;
    let body = resp.lyrics?;
    let synced = body.sync_type != "UNSYNCED";
    let mut lines = Vec::new();

    for (idx, line) in body.lines.iter().enumerate() {
        let text = line.words.trim().to_string();
        if text.is_empty() {
            continue;
        }
        let start_ms = line.start_time_ms.trim().parse::<u64>().unwrap_or(0);
        let end_ms = body
            .lines
            .get(idx + 1)
            .and_then(|next| next.start_time_ms.trim().parse::<u64>().ok());
        lines.push(LyricLine {
            start_ms,
            end_ms,
            text,
            romanized: None,
            words: Vec::new(),
        });
    }

    if lines.is_empty() {
        None
    } else {
        Some(LyricsPayload {
            track_key: track_key.to_string(),
            synced,
            provider: "spotify:color-lyrics".to_string(),
            lines,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_color_lyrics_line_json() {
        let json = r#"{
            "lyrics": {
                "syncType": "LINE_SYNCED",
                "lines": [
                    {"startTimeMs": "4200", "words": "First line"},
                    {"startTimeMs": "8500", "words": "Second line"}
                ]
            }
        }"#;
        let payload = parse_color_lyrics_json("k", json).expect("should parse");
        assert!(payload.synced);
        assert_eq!(payload.provider, "spotify:color-lyrics");
        assert_eq!(payload.lines.len(), 2);
        assert_eq!(payload.lines[0].start_ms, 4_200);
        assert_eq!(payload.lines[0].end_ms, Some(8_500));
    }
}
