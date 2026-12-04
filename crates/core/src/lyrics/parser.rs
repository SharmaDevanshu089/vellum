//! Multi-format lyric parser following Vellum's priority chain:
//! 1. LRCLIB `hasWordSync` / `lyricsfile` YAML (`lines[].words`)
//! 2. Enhanced LRC (`<mm:ss.xx>`) & Standard LRC (`[mm:ss.xx]` / `[mm:ss.x]`)
//! 3. `plainLyrics` & `instrumental: true`

use serde::Deserialize;

use crate::types::{LyricLine, LyricsPayload, WordTiming};

use super::word_timing::generate_word_timings;

/// Raw LRCLIB response fields consumed by [`parse_lrclib_payload`].
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawLrclibTrack {
    #[serde(default)]
    pub instrumental: bool,
    #[serde(default)]
    pub has_word_sync: bool,
    pub lyricsfile: Option<String>,
    pub synced_lyrics: Option<String>,
    pub plain_lyrics: Option<String>,
}

#[derive(Deserialize)]
struct YamlLyricsFile {
    #[serde(default)]
    lines: Vec<YamlLine>,
}

#[derive(Deserialize)]
struct YamlLine {
    #[serde(alias = "startMs", alias = "start")]
    start_ms: Option<u64>,
    #[serde(alias = "endMs", alias = "end")]
    end_ms: Option<u64>,
    #[serde(default)]
    text: String,
    #[serde(default)]
    words: Vec<YamlWord>,
}

#[derive(Deserialize)]
struct YamlWord {
    #[serde(alias = "startMs", alias = "start")]
    start_ms: u64,
    #[serde(alias = "endMs", alias = "end")]
    end_ms: u64,
    text: String,
}

/// Parses an LRCLIB payload into [`LyricsPayload`] using the priority chain:
/// `lyricsfile` YAML -> `syncedLyrics` (Enhanced/Standard LRC) -> `plainLyrics` / `instrumental`.
pub fn parse_lrclib_payload(track_key: &str, raw: &RawLrclibTrack) -> Option<LyricsPayload> {
    if raw.instrumental {
        return Some(LyricsPayload {
            track_key: track_key.to_string(),
            synced: true,
            provider: "lrclib:instrumental".to_string(),
            lines: Vec::new(),
        });
    }

    if let Some(yaml) = raw.lyricsfile.as_deref().filter(|s| !s.trim().is_empty()) {
        if let Some(lines) = parse_lyricsfile_yaml(yaml) {
            return Some(LyricsPayload {
                track_key: track_key.to_string(),
                synced: true,
                provider: if raw.has_word_sync {
                    "lrclib:word-yaml".to_string()
                } else {
                    "lrclib:yaml".to_string()
                },
                lines,
            });
        }
    }

    if let Some(lrc) = raw.synced_lyrics.as_deref().filter(|s| !s.trim().is_empty()) {
        let lines = parse_lrc(lrc);
        if !lines.is_empty() {
            return Some(LyricsPayload {
                track_key: track_key.to_string(),
                synced: true,
                provider: "lrclib:lrc".to_string(),
                lines,
            });
        }
    }

    if let Some(plain) = raw.plain_lyrics.as_deref().filter(|s| !s.trim().is_empty()) {
        let lines = plain
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| LyricLine {
                start_ms: 0,
                end_ms: None,
                text: l.to_string(),
                romanized: None,
                words: Vec::new(),
            })
            .collect::<Vec<_>>();
        if !lines.is_empty() {
            return Some(LyricsPayload {
                track_key: track_key.to_string(),
                synced: false,
                provider: "lrclib:plain".to_string(),
                lines,
            });
        }
    }

    None
}

/// Parses LRCLIB `lyricsfile` YAML (`lines[].words`).
pub fn parse_lyricsfile_yaml(yaml: &str) -> Option<Vec<LyricLine>> {
    let parsed: YamlLyricsFile = serde_yaml::from_str(yaml).ok()?;
    let mut lines = Vec::new();

    for yl in parsed.lines {
        let mut full_text = yl.text.trim().to_string();
        if full_text.is_empty() && !yl.words.is_empty() {
            full_text = yl
                .words
                .iter()
                .map(|w| w.text.trim())
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
        }

        let start_ms = yl
            .start_ms
            .or_else(|| yl.words.first().map(|w| w.start_ms))
            .unwrap_or(0);
        let end_ms = yl.end_ms.or_else(|| yl.words.last().map(|w| w.end_ms));

        let mut words = Vec::with_capacity(yl.words.len());
        let mut search_from = 0usize;
        for yw in yl.words {
            let wt = yw.text.trim();
            if wt.is_empty() {
                continue;
            }
            let (byte_start, byte_len) = if let Some(rel) = full_text[search_from..].find(wt) {
                let abs = search_from + rel;
                search_from = abs + wt.len();
                (abs as u16, wt.len() as u16)
            } else {
                (0, 0)
            };
            words.push(WordTiming {
                start_ms: yw.start_ms,
                end_ms: yw.end_ms.max(yw.start_ms),
                text: wt.to_string(),
                byte_start,
                byte_len,
            });
        }

        if full_text.is_empty() && words.is_empty() {
            continue;
        }

        lines.push(LyricLine {
            start_ms,
            end_ms,
            text: full_text,
            romanized: None,
            words,
        });
    }

    if lines.is_empty() {
        None
    } else {
        lines.sort_by_key(|l| l.start_ms);
        fill_missing_line_ends_and_words(&mut lines);
        Some(lines)
    }
}

/// Parses Enhanced LRC (`<mm:ss.xx>`) and Standard LRC (`[mm:ss.xx]`, `[mm:ss.xxx]`,
/// `[mm:ss.x]`, or `[mm:ss]`).
pub fn parse_lrc(lrc: &str) -> Vec<LyricLine> {
    let mut lines: Vec<LyricLine> = Vec::new();

    for raw_line in lrc.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let (timestamps, rest) = extract_leading_timestamps(trimmed);
        if timestamps.is_empty() {
            // Metadata tag like [ar:...], [ti:...], [offset:...] — skip.
            continue;
        }

        for start_ms in timestamps {
            let (plain_text, inline_words) = parse_enhanced_words(rest, start_ms);
            if plain_text.is_empty() && inline_words.is_empty() {
                continue;
            }
            lines.push(LyricLine {
                start_ms,
                end_ms: None,
                text: plain_text,
                romanized: None,
                words: inline_words,
            });
        }
    }

    lines.sort_by_key(|l| l.start_ms);
    fill_missing_line_ends_and_words(&mut lines);
    lines
}

fn fill_missing_line_ends_and_words(lines: &mut [LyricLine]) {
    for i in 0..lines.len() {
        if lines[i].end_ms.is_none() {
            let next_start = lines.get(i + 1).map(|n| n.start_ms);
            if let Some(ns) = next_start {
                if ns > lines[i].start_ms {
                    lines[i].end_ms = Some(ns);
                }
            }
        }
        if lines[i].words.is_empty() && !lines[i].text.is_empty() {
            lines[i].words =
                generate_word_timings(&lines[i].text, lines[i].start_ms, lines[i].end_ms);
        }
    }
}

fn extract_leading_timestamps(mut s: &str) -> (Vec<u64>, &str) {
    let mut out = Vec::new();
    while s.starts_with('[') {
        let Some(close) = s.find(']') else {
            break;
        };
        let inner = &s[1..close];
        if let Some(ms) = parse_timestamp_inner(inner) {
            out.push(ms);
            s = s[close + 1..].trim_start();
        } else {
            break;
        }
    }
    (out, s.trim())
}

fn parse_enhanced_words(rest: &str, line_start_ms: u64) -> (String, Vec<WordTiming>) {
    if !rest.contains('<') {
        return (rest.to_string(), Vec::new());
    }

    let mut plain = String::new();
    let mut raw_tokens: Vec<(u64, String)> = Vec::new();
    let mut cursor = rest;
    let mut current_ts = line_start_ms;

    while let Some(open) = cursor.find('<') {
        let before = cursor[..open].trim();
        if !before.is_empty() {
            raw_tokens.push((current_ts, before.to_string()));
        }
        let after_open = &cursor[open + 1..];
        if let Some(close) = after_open.find('>') {
            let tag = &after_open[..close];
            if let Some(ts) = parse_timestamp_inner(tag) {
                current_ts = ts;
                cursor = &after_open[close + 1..];
                continue;
            }
        }
        // Not a valid `<mm:ss.xx>` timestamp tag; keep literal '<'.
        raw_tokens.push((current_ts, "<".to_string()));
        cursor = after_open;
    }

    let tail = cursor.trim();
    if !tail.is_empty() {
        raw_tokens.push((current_ts, tail.to_string()));
    }

    if raw_tokens.is_empty() {
        return (rest.to_string(), Vec::new());
    }

    let mut words = Vec::with_capacity(raw_tokens.len());
    for (idx, (start_ms, word)) in raw_tokens.iter().enumerate() {
        if !plain.is_empty() {
            plain.push(' ');
        }
        let byte_start = plain.len() as u16;
        plain.push_str(word);
        let byte_len = word.len() as u16;
        let end_ms = raw_tokens
            .get(idx + 1)
            .map(|(next_ts, _)| (*next_ts).max(*start_ms + 60))
            .unwrap_or(start_ms + 320);

        words.push(WordTiming {
            start_ms: *start_ms,
            end_ms,
            text: word.clone(),
            byte_start,
            byte_len,
        });
    }

    (plain, words)
}

/// Parses `mm:ss.xx`, `mm:ss.xxx`, `mm:ss.x` (1-digit centiseconds -> `* 100`),
/// or `mm:ss` into milliseconds.
pub(crate) fn parse_timestamp_inner(inner: &str) -> Option<u64> {
    let (mins_str, sec_part) = inner.trim().split_once(':')?;
    let mins: u64 = mins_str.trim().parse().ok()?;

    let (secs_str, frac_ms) = if let Some((s, f)) = sec_part.split_once('.') {
        let f_trim = f.trim();
        let ms = match f_trim.len() {
            1 => f_trim.parse::<u64>().ok()? * 100,
            2 => f_trim.parse::<u64>().ok()? * 10,
            3 => f_trim.parse::<u64>().ok()?,
            _ if f_trim.len() > 3 => f_trim[..3].parse::<u64>().ok()?,
            _ => return None,
        };
        (s, ms)
    } else {
        (sec_part, 0)
    };

    let secs: u64 = secs_str.trim().parse().ok()?;
    Some(mins * 60_000 + secs * 1_000 + frac_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_lrc_with_one_and_two_digit_centiseconds() {
        let lrc = "[ar:Artist]\n[00:12.5]First line\n[00:15.25]Second line\n[01:02.005]Third line";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].start_ms, 12_500);
        assert_eq!(lines[0].end_ms, Some(15_250));
        assert_eq!(lines[1].start_ms, 15_250);
        assert_eq!(lines[2].start_ms, 62_005);
        assert!(!lines[0].words.is_empty());
    }

    #[test]
    fn parses_enhanced_lrc_inline_word_timestamps() {
        let lrc = "[00:10.00]<00:10.00>Hello <00:10.45>world <00:11.00>again";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Hello world again");
        assert_eq!(lines[0].words.len(), 3);
        assert_eq!(lines[0].words[0].start_ms, 10_000);
        assert_eq!(lines[0].words[1].start_ms, 10_450);
        assert_eq!(lines[0].words[2].start_ms, 11_000);
    }

    #[test]
    fn prioritizes_yaml_word_sync_and_handles_instrumental() {
        let yaml = r#"
lines:
  - startMs: 1000
    endMs: 2500
    text: "Shine bright"
    words:
      - startMs: 1000
        endMs: 1600
        text: "Shine"
      - startMs: 1650
        endMs: 2500
        text: "bright"
"#;
        let raw = RawLrclibTrack {
            instrumental: false,
            has_word_sync: true,
            lyricsfile: Some(yaml.to_string()),
            synced_lyrics: Some("[00:01.00]Fallback".to_string()),
            plain_lyrics: Some("Plain".to_string()),
        };
        let payload = parse_lrclib_payload("k", &raw).unwrap();
        assert_eq!(payload.provider, "lrclib:word-yaml");
        assert_eq!(payload.lines[0].words.len(), 2);
        assert_eq!(payload.lines[0].words[1].start_ms, 1650);

        let inst = RawLrclibTrack {
            instrumental: true,
            ..Default::default()
        };
        let inst_payload = parse_lrclib_payload("k2", &inst).unwrap();
        assert_eq!(inst_payload.provider, "lrclib:instrumental");
        assert!(inst_payload.lines.is_empty());
    }
}
