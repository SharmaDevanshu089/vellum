//! Weighted character-duration sweep generator for line-synced LRC lyrics.

use crate::types::WordTiming;

/// Minimum per-character duration in milliseconds.
pub const MIN_MS_PER_CHAR: u64 = 60;

/// Maximum per-character duration in milliseconds.
pub const MAX_MS_PER_CHAR: u64 = 420;

/// Default fallback line duration when no next line or track end is known.
const DEFAULT_LINE_DURATION_MS: u64 = 3_500;

/// Generates word-level timings for a single lyric line by distributing the
/// line's available duration across words weighted by character count, bounded
/// to `60..=420 ms/char`.
pub fn generate_word_timings(
    text: &str,
    line_start_ms: u64,
    line_end_ms: Option<u64>,
) -> Vec<WordTiming> {
    let words = split_words_with_byte_spans(text);
    if words.is_empty() {
        return Vec::new();
    }

    let weights: Vec<u64> = words
        .iter()
        .map(|(w, _, _)| char_weight(w).max(1))
        .collect();
    let total_chars: u64 = weights.iter().sum::<u64>().max(1);

    let raw_duration = line_end_ms
        .and_then(|end| end.checked_sub(line_start_ms))
        .filter(|&d| d > 0)
        .unwrap_or(DEFAULT_LINE_DURATION_MS);

    let min_total = total_chars.saturating_mul(MIN_MS_PER_CHAR);
    let max_total = total_chars.saturating_mul(MAX_MS_PER_CHAR);
    let bounded_total = raw_duration.clamp(min_total, max_total);

    let mut result = Vec::with_capacity(words.len());
    let mut cursor_ms = line_start_ms;
    let mut acc_weight = 0u64;

    for (idx, (word_text, byte_start, byte_len)) in words.into_iter().enumerate() {
        let w = weights[idx];
        acc_weight += w;
        let next_ms = if idx + 1 == weights.len() {
            line_start_ms + bounded_total
        } else {
            line_start_ms + (bounded_total * acc_weight) / total_chars
        };
        let end_ms = next_ms.max(cursor_ms + MIN_MS_PER_CHAR);

        result.push(WordTiming {
            start_ms: cursor_ms,
            end_ms,
            text: word_text,
            byte_start,
            byte_len,
        });
        cursor_ms = end_ms;
    }

    result
}

fn char_weight(word: &str) -> u64 {
    word.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| {
            // Punctuation takes slightly less vocal time than syllables/characters.
            if c.is_ascii_punctuation() {
                1
            } else {
                2
            }
        })
        .sum::<u64>()
        .div_ceil(2)
}

fn split_words_with_byte_spans(text: &str) -> Vec<(String, u16, u16)> {
    let mut spans = Vec::new();
    let mut word_start: Option<usize> = None;

    for (idx, ch) in text.char_indices() {
        if ch.is_whitespace() {
            if let Some(start) = word_start.take() {
                push_span(text, start, idx, &mut spans);
            }
        } else if word_start.is_none() {
            word_start = Some(idx);
        }
    }

    if let Some(start) = word_start {
        push_span(text, start, text.len(), &mut spans);
    }

    spans
}

fn push_span(text: &str, start: usize, end: usize, out: &mut Vec<(String, u16, u16)>) {
    if let (Ok(b_start), Ok(b_len)) = (u16::try_from(start), u16::try_from(end - start)) {
        out.push((text[start..end].to_string(), b_start, b_len));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_monotonic_word_timings_with_valid_byte_spans() {
        let line = "Hello world tonight";
        let words = generate_word_timings(line, 10_000, Some(13_000));
        assert_eq!(words.len(), 3);

        for w in &words {
            let s = w.byte_start as usize;
            let e = s + w.byte_len as usize;
            assert_eq!(&line[s..e], w.text);
            assert!(w.end_ms > w.start_ms);
        }

        assert_eq!(words[0].start_ms, 10_000);
        assert!(words[1].start_ms >= words[0].end_ms);
        assert!(words[2].start_ms >= words[1].end_ms);
    }

    #[test]
    fn clamps_per_char_duration_between_60_and_420_ms() {
        // Very short line duration (10ms) for 10 chars -> clamped up to >= 60ms/char = 600ms.
        let fast = generate_word_timings("abcdefghij", 1_000, Some(1_010));
        assert_eq!(fast.len(), 1);
        assert_eq!(fast[0].end_ms - fast[0].start_ms, 600);

        // Very long line duration (30s) for 4 chars -> clamped down to <= 420ms/char = 1680ms.
        let slow = generate_word_timings("yeah", 1_000, Some(31_000));
        assert_eq!(slow.len(), 1);
        assert_eq!(slow[0].end_ms - slow[0].start_ms, 1_680);
    }
}
