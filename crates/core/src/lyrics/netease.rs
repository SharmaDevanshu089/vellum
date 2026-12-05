//! NetEase Cloud Music public YRC word-synced lyric provider.
//!
//! Used as an optional word-sync upgrade when LRCLIB only returns line-level
//! timestamps, eliminating linear character-width word prediction.

use std::time::Duration;

use reqwest::Client;
use serde::Deserialize;

use crate::types::{LyricLine, LyricsPayload, TrackMetadata, WordTiming};

use super::lrclib::normalize_title;

#[derive(Deserialize)]
struct SearchResponse {
    result: Option<SearchResult>,
}

#[derive(Deserialize)]
struct SearchResult {
    #[serde(default)]
    songs: Vec<SearchSong>,
}

#[derive(Deserialize)]
struct SearchSong {
    id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    duration: u64,
    #[serde(default)]
    artists: Vec<SearchArtist>,
}

#[derive(Deserialize)]
struct SearchArtist {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct LyricResponse {
    yrc: Option<YrcBlock>,
}

#[derive(Deserialize)]
struct YrcBlock {
    lyric: Option<String>,
}

#[derive(Clone)]
pub struct NeteaseClient {
    http: Client,
}

impl Default for NeteaseClient {
    fn default() -> Self {
        Self::new()
    }
}

impl NeteaseClient {
    pub fn new() -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(5))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
            .build()
            .unwrap_or_else(|_| Client::new());
        Self { http }
    }

    /// Searches NetEase for a matching track and returns word-synced YRC lyrics
    /// if available.
    pub async fn fetch_word_synced(
        &self,
        track_key: &str,
        track: &TrackMetadata,
    ) -> Option<LyricsPayload> {
        let norm_title = normalize_title(&track.title);
        let query = format!("{} {}", track.artist.trim(), norm_title);
        let url = format!(
            "https://music.163.com/api/search/get/web?s={}&type=1&limit=5",
            url::form_urlencoded::byte_serialize(query.as_bytes()).collect::<String>()
        );
        let resp: SearchResponse = self
            .http
            .get(&url)
            .header("Referer", "https://music.163.com/")
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;

        let songs = resp.result?.songs;
        let best = pick_best_song(&songs, track, &norm_title)?;

        let lyric_url = format!(
            "https://music.163.com/api/song/lyric?id={}&yv=1&tv=-1",
            best.id
        );
        let lresp: LyricResponse = self
            .http
            .get(&lyric_url)
            .header("Referer", "https://music.163.com/")
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;

        let yrc = lresp.yrc.and_then(|b| b.lyric)?;
        let lines = parse_yrc(&yrc);
        if lines.iter().any(|l| !l.words.is_empty()) {
            Some(LyricsPayload {
                track_key: track_key.to_string(),
                synced: true,
                provider: "netease:yrc".to_string(),
                lines,
            })
        } else {
            None
        }
    }
}

fn pick_best_song<'a>(
    songs: &'a [SearchSong],
    track: &TrackMetadata,
    norm_title: &str,
) -> Option<&'a SearchSong> {
    let target_artist = track.artist.trim().to_ascii_lowercase();
    let target_title = norm_title.trim().to_ascii_lowercase();
    let mut best: Option<(&SearchSong, i64)> = None;

    for song in songs {
        let dur_diff = if track.duration_ms > 0 && song.duration > 0 {
            (song.duration as i64 - track.duration_ms as i64).abs()
        } else {
            0
        };
        if track.duration_ms > 0 && dur_diff > 6_000 {
            continue;
        }
        let s_title = normalize_title(&song.name).to_ascii_lowercase();
        let title_bonus = if s_title == target_title { 0 } else { 2_000 };
        let artist_match = song
            .artists
            .iter()
            .any(|a| a.name.to_ascii_lowercase().contains(&target_artist));
        let artist_bonus = if artist_match { 0 } else { 3_000 };
        let score = dur_diff + title_bonus + artist_bonus;
        if best.is_none_or(|(_, b)| score < b) {
            best = Some((song, score));
        }
    }
    best.map(|(s, _)| s)
}

/// Parses NetEase YRC lines of the form `[lineStartMs,lineDurMs](wordStartMs,wordDurMs,0)word...`
/// into [`LyricLine`] entries with exact per-word timings and UTF-8 byte spans.
pub fn parse_yrc(yrc: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for raw_line in yrc.lines() {
        let trimmed = raw_line.trim();
        if !trimmed.starts_with('[') {
            continue;
        }
        let Some(close_bracket) = trimmed.find(']') else {
            continue;
        };
        let header = &trimmed[1..close_bracket];
        let mut hparts = header.split(',');
        let Ok(line_start) = hparts.next().unwrap_or("").trim().parse::<u64>() else {
            continue;
        };
        let line_dur = hparts
            .next()
            .unwrap_or("")
            .trim()
            .parse::<u64>()
            .ok();
        let line_end = line_dur.map(|d| line_start.saturating_add(d));

        let body = &trimmed[close_bracket + 1..];
        let mut text = String::new();
        let mut words = Vec::new();
        let mut rest = body;

        while let Some(open_paren) = rest.find('(') {
            let prefix = &rest[..open_paren];
            if !prefix.is_empty() {
                text.push_str(prefix);
            }
            let after_open = &rest[open_paren + 1..];
            let Some(close_paren) = after_open.find(')') else {
                break;
            };
            let meta = &after_open[..close_paren];
            let after_paren = &after_open[close_paren + 1..];
            let next_open = after_paren.find('(').unwrap_or(after_paren.len());
            let word_slice = &after_paren[..next_open];
            rest = &after_paren[next_open..];

            let mut mparts = meta.split(',');
            let w_start = mparts
                .next()
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(line_start);
            let w_dur = mparts
                .next()
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(120);
            let w_end = w_start.saturating_add(w_dur.max(20));

            let byte_start = text.len();
            text.push_str(word_slice);
            let byte_len = word_slice.len();
            if !word_slice.trim().is_empty() {
                if let (Ok(bs), Ok(bl)) = (u16::try_from(byte_start), u16::try_from(byte_len)) {
                    words.push(WordTiming {
                        start_ms: w_start,
                        end_ms: w_end,
                        text: word_slice.to_string(),
                        byte_start: bs,
                        byte_len: bl,
                    });
                }
            }
        }
        if !rest.is_empty() {
            text.push_str(rest);
        }

        let final_text = text.trim().to_string();
        if final_text.is_empty() {
            continue;
        }
        out.push(LyricLine {
            start_ms: line_start,
            end_ms: line_end,
            text: final_text,
            romanized: None,
            words,
        });
    }
    out.sort_by_key(|l| l.start_ms);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_yrc_word_level_timestamps() {
        let sample = r#"{"t":0,"c":[{"tx":"作曲"}]}"#;
        let yrc = format!(
            "{sample}\n[12000,3200](12000,500,0)Hello (12500,700,0)world (13200,900,0)today\n[15500,2000](15500,800,0)Next (16300,1200,0)line"
        );
        let lines = parse_yrc(&yrc);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].start_ms, 12_000);
        assert_eq!(lines[0].end_ms, Some(15_200));
        assert_eq!(lines[0].text, "Hello world today");
        assert_eq!(lines[0].words.len(), 3);
        assert_eq!(lines[0].words[1].start_ms, 12_500);
        assert_eq!(lines[0].words[1].end_ms, 13_200);
        assert_eq!(
            &lines[0].text[lines[0].words[1].byte_start as usize
                ..(lines[0].words[1].byte_start + lines[0].words[1].byte_len) as usize],
            "world "
        );
    }
}
