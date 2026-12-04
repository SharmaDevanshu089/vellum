//! Multi-script romanization (`unicode-script` detection, lazy `lindera` +
//! `wana_kana` for Japanese, `pinyin` for Chinese Hanzi, pure-Rust Hangul Revised
//! Romanization & Devanagari transliteration, `any_ascii` for Cyrillic/Arabic/Greek)
//! and non-blocking async [`Translator`] trait.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use any_ascii::any_ascii;
use lindera::dictionary::load_dictionary;
use lindera::mode::Mode;
use lindera::segmenter::Segmenter;
use lindera::analysis::tokenizer::Tokenizer;
use pinyin::ToPinyin;
use unicode_script::{Script, UnicodeScript};
use wana_kana::ConvertJapanese;

static JP_TOKENIZER: OnceLock<Option<Tokenizer>> = OnceLock::new();

fn japanese_tokenizer() -> Option<&'static Tokenizer> {
    JP_TOKENIZER
        .get_or_init(|| {
            let dictionary = load_dictionary("embedded://ipadic").ok()?;
            let segmenter = Segmenter::new(Mode::Normal, dictionary, None);
            Some(Tokenizer::new(segmenter))
        })
        .as_ref()
}

/// Detected primary non-Latin script of a lyric line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetectedScript {
    Latin,
    Japanese,
    Chinese,
    Korean,
    Devanagari,
    Cyrillic,
    Arabic,
    Greek,
    Other,
}

/// Detects the dominant script of `text` using `unicode-script`.
pub fn detect_script(text: &str) -> DetectedScript {
    let mut has_kana = false;
    let mut has_han = false;
    let mut has_hangul = false;
    let mut has_devanagari = false;
    let mut has_cyrillic = false;
    let mut has_arabic = false;
    let mut has_greek = false;
    let mut has_other_non_latin = false;

    for ch in text.chars() {
        match ch.script() {
            Script::Hiragana | Script::Katakana => has_kana = true,
            Script::Han => has_han = true,
            Script::Hangul => has_hangul = true,
            Script::Devanagari => has_devanagari = true,
            Script::Cyrillic => has_cyrillic = true,
            Script::Arabic => has_arabic = true,
            Script::Greek => has_greek = true,
            Script::Latin | Script::Common | Script::Inherited => {}
            _ => has_other_non_latin = true,
        }
    }

    if has_kana {
        DetectedScript::Japanese
    } else if has_hangul {
        DetectedScript::Korean
    } else if has_han {
        DetectedScript::Chinese
    } else if has_devanagari {
        DetectedScript::Devanagari
    } else if has_cyrillic {
        DetectedScript::Cyrillic
    } else if has_arabic {
        DetectedScript::Arabic
    } else if has_greek {
        DetectedScript::Greek
    } else if has_other_non_latin {
        DetectedScript::Other
    } else {
        DetectedScript::Latin
    }
}

/// Romanizes `text` if it contains non-Latin script, returning `None` for
/// pure-Latin / ASCII lines.
pub fn romanize_line(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    let out = match detect_script(trimmed) {
        DetectedScript::Latin => return None,
        DetectedScript::Japanese => romanize_japanese(trimmed),
        DetectedScript::Chinese => romanize_chinese(trimmed),
        DetectedScript::Korean => romanize_korean(trimmed),
        DetectedScript::Devanagari => romanize_devanagari(trimmed),
        DetectedScript::Cyrillic
        | DetectedScript::Arabic
        | DetectedScript::Greek
        | DetectedScript::Other => any_ascii(trimmed),
    };

    let normalized = collapse_spaces(&out);
    if normalized.is_empty() || normalized == trimmed {
        None
    } else {
        Some(normalized)
    }
}

fn romanize_japanese(text: &str) -> String {
    let Some(tokenizer) = japanese_tokenizer() else {
        return text.to_romaji();
    };
    let Ok(mut tokens) = tokenizer.tokenize(text) else {
        return text.to_romaji();
    };

    let mut parts = Vec::with_capacity(tokens.len());
    for token in &mut tokens {
        // IPADIC reading field is at index 7 (katakana).
        let reading = token.get_detail(7).unwrap_or("").to_string();
        let surface = token.surface.as_ref();
        let romaji = if !reading.is_empty() && reading != "*" {
            reading.to_romaji()
        } else if surface.chars().any(|c| {
            matches!(c.script(), Script::Hiragana | Script::Katakana)
        }) {
            surface.to_romaji()
        } else {
            any_ascii(surface)
        };
        if !romaji.trim().is_empty() {
            parts.push(romaji);
        }
    }

    parts.join(" ")
}

fn romanize_chinese(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        if let Some(py) = ch.to_pinyin() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            out.push_str(py.with_tone());
        } else if ch.is_whitespace() {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push_str(&any_ascii(&ch.to_string()));
        }
    }
    out
}

/// Pure-Rust Revised Romanization of Korean for Hangul syllables (`U+AC00..=U+D7A3`).
pub fn romanize_korean(text: &str) -> String {
    const INITIALS: [&str; 19] = [
        "g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t",
        "p", "h",
    ];
    const MEDIALS: [&str; 21] = [
        "a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo",
        "we", "wi", "yu", "eu", "ui", "i",
    ];
    const FINALS: [&str; 28] = [
        "", "k", "k", "k", "n", "n", "n", "t", "l", "k", "m", "p", "l", "l", "p", "l", "m", "p",
        "p", "t", "t", "ng", "t", "t", "k", "t", "p", "t",
    ];

    let mut out = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        let code = ch as u32;
        if (0xAC00..=0xD7A3).contains(&code) {
            let s_index = (code - 0xAC00) as usize;
            let l = s_index / (21 * 28);
            let v = (s_index % (21 * 28)) / 28;
            let t = s_index % 28;
            out.push_str(INITIALS[l]);
            out.push_str(MEDIALS[v]);
            out.push_str(FINALS[t]);
        } else {
            out.push(ch);
        }
    }
    out
}

/// Pure-Rust Devanagari transliterator (ISO-15919 / readable IAST-inspired ASCII).
pub fn romanize_devanagari(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(chars.len() * 2);
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if let Some(cons) = devanagari_consonant(ch) {
            // Handle optional nukta (U+093C).
            let mut next_idx = i + 1;
            let mut base = cons;
            if chars.get(next_idx) == Some(&'\u{093C}') {
                base = apply_nukta(ch).unwrap_or(cons);
                next_idx += 1;
            }
            out.push_str(base);

            match chars.get(next_idx).copied() {
                Some('\u{094D}') => {
                    // Virama (halant): suppress inherent 'a'.
                    i = next_idx + 1;
                }
                Some(next) if devanagari_matra(next).is_some() => {
                    out.push_str(devanagari_matra(next).unwrap());
                    i = next_idx + 1;
                }
                _ => {
                    out.push('a');
                    i = next_idx;
                }
            }
            continue;
        }

        if let Some(indep) = devanagari_independent_vowel_or_sign(ch) {
            out.push_str(indep);
        } else {
            out.push(ch);
        }
        i += 1;
    }

    out
}

fn apply_nukta(ch: char) -> Option<&'static str> {
    match ch {
        'क' => Some("q"),
        'ख' => Some("kh"),
        'ग' => Some("gh"),
        'ज' => Some("z"),
        'ड' => Some("r"),
        'ढ' => Some("rh"),
        'फ' => Some("f"),
        'य' => Some("y"),
        _ => None,
    }
}

fn devanagari_consonant(ch: char) -> Option<&'static str> {
    Some(match ch {
        'क' => "k",
        'ख' => "kh",
        'ग' => "g",
        'घ' => "gh",
        'ङ' => "ng",
        'च' => "ch",
        'छ' => "chh",
        'ज' => "j",
        'झ' => "jh",
        'ञ' => "ny",
        'ट' => "t",
        'ठ' => "th",
        'ड' => "d",
        'ढ' => "dh",
        'ण' => "n",
        'त' => "t",
        'थ' => "th",
        'द' => "d",
        'ध' => "dh",
        'न' => "n",
        'प' => "p",
        'फ' => "ph",
        'ब' => "b",
        'भ' => "bh",
        'म' => "m",
        'य' => "y",
        'र' => "r",
        'ल' => "l",
        'व' => "v",
        'श' => "sh",
        'ष' => "sh",
        'स' => "s",
        'ह' => "h",
        'ळ' => "l",
        _ => return None,
    })
}

fn devanagari_matra(ch: char) -> Option<&'static str> {
    Some(match ch {
        'ा' => "aa",
        'ि' => "i",
        'ी' => "ee",
        'ु' => "u",
        'ू' => "oo",
        'ृ' => "ri",
        'े' => "e",
        'ै' => "ai",
        'ो' => "o",
        'ौ' => "au",
        'ॅ' => "e",
        'ॉ' => "o",
        _ => return None,
    })
}

fn devanagari_independent_vowel_or_sign(ch: char) -> Option<&'static str> {
    Some(match ch {
        'अ' => "a",
        'आ' => "aa",
        'इ' => "i",
        'ई' => "ee",
        'उ' => "u",
        'ऊ' => "oo",
        'ऋ' => "ri",
        'ए' => "e",
        'ऐ' => "ai",
        'ओ' => "o",
        'औ' => "au",
        'ं' | 'ँ' => "n",
        'ः' => "h",
        '।' | '॥' => ".",
        '०' => "0",
        '१' => "1",
        '२' => "2",
        '३' => "3",
        '४' => "4",
        '५' => "5",
        '६' => "6",
        '७' => "7",
        '८' => "8",
        '९' => "9",
        _ => return None,
    })
}

fn collapse_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Non-blocking async translator trait for optional lyric translation providers.
pub trait Translator: Send + Sync {
    fn translate<'a>(
        &'a self,
        text: &'a str,
        target_lang: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>, String>> + Send + 'a>>;
}

/// Default no-op translator when no translation backend is configured.
#[derive(Default, Debug, Clone, Copy)]
pub struct NoopTranslator;

impl Translator for NoopTranslator {
    fn translate<'a>(
        &'a self,
        _text: &'a str,
        _target_lang: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>, String>> + Send + 'a>> {
        Box::pin(async { Ok(None) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_latin_lines() {
        assert_eq!(detect_script("Never gonna give you up"), DetectedScript::Latin);
        assert_eq!(romanize_line("Never gonna give you up"), None);
    }

    #[test]
    fn romanizes_japanese_kanji_and_kana() {
        assert_eq!(detect_script("夜に駆ける"), DetectedScript::Japanese);
        let romaji = romanize_line("夜に駆ける").unwrap();
        assert!(!romaji.is_empty());
        assert!(romaji.is_ascii(), "romaji={romaji}");
    }

    #[test]
    fn romanizes_chinese_korean_devanagari_and_cyrillic() {
        assert_eq!(detect_script("你好世界"), DetectedScript::Chinese);
        let zh = romanize_line("你好世界").unwrap();
        assert_eq!(zh, "nǐ hǎo shì jiè");

        assert_eq!(detect_script("안녕하세요"), DetectedScript::Korean);
        assert_eq!(romanize_line("안녕하세요").unwrap(), "annyeonghaseyo");

        assert_eq!(detect_script("नमस्ते"), DetectedScript::Devanagari);
        assert_eq!(romanize_line("नमस्ते").unwrap(), "namaste");

        assert_eq!(detect_script("Привет"), DetectedScript::Cyrillic);
        assert_eq!(romanize_line("Привет").unwrap(), "Privet");
    }

    #[tokio::test]
    async fn noop_translator_returns_none() {
        let t = NoopTranslator;
        assert_eq!(t.translate("hello", "en").await.unwrap(), None);
    }
}
