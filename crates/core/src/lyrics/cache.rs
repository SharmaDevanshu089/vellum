//! SQLite persistence layer (`%LOCALAPPDATA%\Vellum\cache\vellum.db`) for
//! lyrics, 24h negative-hit TTLs, romanized line strings, and per-track/global
//! `offset_ms`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

use crate::types::LyricsPayload;

/// Negative-hit cache TTL: 24 hours in seconds.
pub const NEGATIVE_HIT_TTL_SECS: i64 = 24 * 60 * 60;

const GLOBAL_OFFSET_KEY: &str = "__global__";

/// Errors returned by [`LyricsCache`].
#[derive(Debug)]
pub enum CacheError {
    MissingLocalAppData,
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
    Json(serde_json::Error),
}

impl std::fmt::Display for CacheError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingLocalAppData => {
                write!(f, "LOCALAPPDATA environment variable is not set")
            }
            Self::Io(e) => write!(f, "cache I/O error: {e}"),
            Self::Sqlite(e) => write!(f, "cache SQLite error: {e}"),
            Self::Json(e) => write!(f, "cache JSON error: {e}"),
        }
    }
}

impl std::error::Error for CacheError {}

impl From<std::io::Error> for CacheError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<rusqlite::Error> for CacheError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

impl From<serde_json::Error> for CacheError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

/// Result of a lyrics cache lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CachedLyrics {
    Hit(LyricsPayload),
    NegativeHit,
    Miss,
}

/// SQLite-backed cache for lyrics, romanizations, and timing offsets.
pub struct LyricsCache {
    conn: Connection,
}

impl LyricsCache {
    /// Returns the canonical database path: `%LOCALAPPDATA%\Vellum\cache\vellum.db`.
    pub fn default_path() -> Result<PathBuf, CacheError> {
        let base = std::env::var_os("LOCALAPPDATA").ok_or(CacheError::MissingLocalAppData)?;
        Ok(PathBuf::from(base)
            .join("Vellum")
            .join("cache")
            .join("vellum.db"))
    }

    /// Opens or creates the cache at [`Self::default_path`].
    pub fn open_default() -> Result<Self, CacheError> {
        let path = Self::default_path()?;
        Self::open_path(&path)
    }

    /// Opens or creates the cache at `path`.
    pub fn open_path(path: &Path) -> Result<Self, CacheError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::from_connection(conn)
    }

    /// Opens an in-memory SQLite cache (primarily for unit tests).
    pub fn open_in_memory() -> Result<Self, CacheError> {
        let conn = Connection::open_in_memory()?;
        Self::from_connection(conn)
    }

    fn from_connection(conn: Connection) -> Result<Self, CacheError> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS lyrics_cache (
                 track_key    TEXT PRIMARY KEY,
                 found        INTEGER NOT NULL,
                 payload_json TEXT,
                 updated_at   INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS romanize_cache (
                 line_key   TEXT PRIMARY KEY,
                 romanized  TEXT NOT NULL,
                 updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS track_offsets (
                 track_key TEXT PRIMARY KEY,
                 offset_ms INTEGER NOT NULL
             );",
        )?;
        Ok(Self { conn })
    }

    /// Looks up cached lyrics for `track_key`, honoring the 24h negative-hit TTL.
    pub fn get_lyrics(&self, track_key: &str) -> Result<CachedLyrics, CacheError> {
        self.get_lyrics_at(track_key, now_unix_secs())
    }

    /// Deterministic version of [`Self::get_lyrics`] with explicit timestamp for tests.
    pub fn get_lyrics_at(
        &self,
        track_key: &str,
        now_secs: i64,
    ) -> Result<CachedLyrics, CacheError> {
        let row: Option<(i64, Option<String>, i64)> = self
            .conn
            .query_row(
                "SELECT found, payload_json, updated_at FROM lyrics_cache WHERE track_key = ?1",
                params![track_key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;

        let Some((found, payload_json, updated_at)) = row else {
            return Ok(CachedLyrics::Miss);
        };

        if found == 0 {
            if now_secs.saturating_sub(updated_at) >= NEGATIVE_HIT_TTL_SECS {
                let _ = self.conn.execute(
                    "DELETE FROM lyrics_cache WHERE track_key = ?1",
                    params![track_key],
                );
                return Ok(CachedLyrics::Miss);
            }
            return Ok(CachedLyrics::NegativeHit);
        }

        let Some(json) = payload_json else {
            return Ok(CachedLyrics::Miss);
        };
        let payload: LyricsPayload = serde_json::from_str(&json)?;
        Ok(CachedLyrics::Hit(payload))
    }

    /// Stores a positive lyrics hit in SQLite.
    pub fn put_lyrics(&self, track_key: &str, payload: &LyricsPayload) -> Result<(), CacheError> {
        let json = serde_json::to_string(payload)?;
        self.conn.execute(
            "INSERT INTO lyrics_cache (track_key, found, payload_json, updated_at)
             VALUES (?1, 1, ?2, ?3)
             ON CONFLICT(track_key) DO UPDATE SET
               found = 1,
               payload_json = excluded.payload_json,
               updated_at = excluded.updated_at",
            params![track_key, json, now_unix_secs()],
        )?;
        Ok(())
    }

    /// Stores a 24h negative hit in SQLite. Callers must only invoke this on
    /// definitive 404/not-found responses, never on transient HTTP errors.
    pub fn put_negative_hit(&self, track_key: &str) -> Result<(), CacheError> {
        self.put_negative_hit_at(track_key, now_unix_secs())
    }

    /// Deterministic version of [`Self::put_negative_hit`] for tests.
    pub fn put_negative_hit_at(&self, track_key: &str, now_secs: i64) -> Result<(), CacheError> {
        self.conn.execute(
            "INSERT INTO lyrics_cache (track_key, found, payload_json, updated_at)
             VALUES (?1, 0, NULL, ?2)
             ON CONFLICT(track_key) DO UPDATE SET
               found = 0,
               payload_json = NULL,
               updated_at = excluded.updated_at",
            params![track_key, now_secs],
        )?;
        Ok(())
    }

    /// Retrieves a cached romanization string for `line_key`.
    pub fn get_romanized(&self, line_key: &str) -> Result<Option<String>, CacheError> {
        self.conn
            .query_row(
                "SELECT romanized FROM romanize_cache WHERE line_key = ?1",
                params![line_key],
                |r| r.get(0),
            )
            .optional()
            .map_err(CacheError::Sqlite)
    }

    /// Stores a romanization string for `line_key`.
    pub fn put_romanized(&self, line_key: &str, romanized: &str) -> Result<(), CacheError> {
        self.conn.execute(
            "INSERT INTO romanize_cache (line_key, romanized, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(line_key) DO UPDATE SET
               romanized = excluded.romanized,
               updated_at = excluded.updated_at",
            params![line_key, romanized, now_unix_secs()],
        )?;
        Ok(())
    }

    /// Returns the per-track `offset_ms` if set, otherwise `None`.
    pub fn get_track_offset(&self, track_key: &str) -> Result<Option<i64>, CacheError> {
        self.conn
            .query_row(
                "SELECT offset_ms FROM track_offsets WHERE track_key = ?1",
                params![track_key],
                |r| r.get(0),
            )
            .optional()
            .map_err(CacheError::Sqlite)
    }

    /// Sets the per-track `offset_ms`.
    pub fn set_track_offset(&self, track_key: &str, offset_ms: i64) -> Result<(), CacheError> {
        self.conn.execute(
            "INSERT INTO track_offsets (track_key, offset_ms)
             VALUES (?1, ?2)
             ON CONFLICT(track_key) DO UPDATE SET offset_ms = excluded.offset_ms",
            params![track_key, offset_ms],
        )?;
        Ok(())
    }

    /// Returns the global fallback `offset_ms` (`0` if unset).
    pub fn get_global_offset(&self) -> Result<i64, CacheError> {
        Ok(self.get_track_offset(GLOBAL_OFFSET_KEY)?.unwrap_or(0))
    }

    /// Sets the global fallback `offset_ms`.
    pub fn set_global_offset(&self, offset_ms: i64) -> Result<(), CacheError> {
        self.set_track_offset(GLOBAL_OFFSET_KEY, offset_ms)
    }

    /// Resolves the effective `offset_ms` for `track_key`: per-track override
    /// if present, otherwise the global offset.
    pub fn effective_offset(&self, track_key: &str) -> Result<i64, CacheError> {
        if let Some(track_off) = self.get_track_offset(track_key)? {
            return Ok(track_off);
        }
        self.get_global_offset()
    }
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::LyricLine;

    #[test]
    fn lyrics_cache_stores_hits_and_expires_negative_hits_after_24h() {
        let cache = LyricsCache::open_in_memory().unwrap();
        assert_eq!(cache.get_lyrics_at("k1", 1000).unwrap(), CachedLyrics::Miss);

        cache.put_negative_hit_at("k1", 1000).unwrap();
        assert_eq!(
            cache.get_lyrics_at("k1", 1000 + NEGATIVE_HIT_TTL_SECS - 1).unwrap(),
            CachedLyrics::NegativeHit
        );
        assert_eq!(
            cache.get_lyrics_at("k1", 1000 + NEGATIVE_HIT_TTL_SECS).unwrap(),
            CachedLyrics::Miss
        );

        let payload = LyricsPayload {
            track_key: "k2".to_string(),
            synced: true,
            provider: "lrclib:lrc".to_string(),
            lines: vec![LyricLine {
                start_ms: 5000,
                end_ms: Some(8000),
                text: "Test line".to_string(),
                romanized: None,
                words: vec![],
            }],
        };
        cache.put_lyrics("k2", &payload).unwrap();
        assert_eq!(cache.get_lyrics("k2").unwrap(), CachedLyrics::Hit(payload));
    }

    #[test]
    fn romanization_and_offsets_roundtrip() {
        let cache = LyricsCache::open_in_memory().unwrap();
        cache.put_romanized("こんにちは", "konnichiha").unwrap();
        assert_eq!(
            cache.get_romanized("こんにちは").unwrap().as_deref(),
            Some("konnichiha")
        );

        cache.set_global_offset(-150).unwrap();
        assert_eq!(cache.effective_offset("track_a").unwrap(), -150);

        cache.set_track_offset("track_a", 250).unwrap();
        assert_eq!(cache.effective_offset("track_a").unwrap(), 250);
    }
}
