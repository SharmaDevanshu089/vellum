//! Windows Global System Media Transport Controls (GSMTC) background worker.
//!
//! Runs on a dedicated MTA WinRT thread, prioritizing Spotify sessions over
//! other media players and reading track metadata, timeline properties,
//! playback status, and album thumbnail bytes via `DataReader`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::watch;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

use crate::types::TrackMetadata;

/// Snapshot emitted by the GSMTC background worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GsmtcSample {
    pub app_id: String,
    pub track: TrackMetadata,
    pub playing: bool,
    pub position_ms: u64,
    pub raw_position_ms: u64,
    pub last_updated_100ns: i64,
    pub thumbnail_bytes: Option<Vec<u8>>,
}

/// Handle to the running GSMTC background worker.
pub struct GsmtcWorker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    rx: watch::Receiver<Option<GsmtcSample>>,
}

impl GsmtcWorker {
    /// Spawns the GSMTC background worker thread and returns a handle with a
    /// `watch::Receiver` for live updates.
    pub fn spawn(poll_interval: Duration) -> Self {
        let (tx, rx) = watch::channel(None);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);

        let handle = thread::Builder::new()
            .name("vellum-gsmtc".to_string())
            .spawn(move || {
                run_worker_loop(poll_interval, stop_flag, tx);
            })
            .ok();

        Self { stop, handle, rx }
    }

    /// Returns a receiver subscribed to the latest [`GsmtcSample`].
    pub fn subscribe(&self) -> watch::Receiver<Option<GsmtcSample>> {
        self.rx.clone()
    }

    /// Returns the most recently observed sample, if any.
    pub fn latest(&self) -> Option<GsmtcSample> {
        self.rx.borrow().clone()
    }

    /// Signals the worker thread to stop.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for GsmtcWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

const WINDOWS_TO_UNIX_EPOCH_100NS: i64 = 116_444_736_000_000_000;

/// Adjusts a sparse GSMTC `Position()` snapshot using `LastUpdatedTime()`
/// (`100 ns` ticks since 1601-01-01 UTC) when playback is active.
pub(crate) fn adjust_position_with_last_updated(
    pos_ms: u64,
    duration_ms: u64,
    playing: bool,
    last_updated_100ns: i64,
    now_unix_100ns: i64,
) -> u64 {
    if !playing || last_updated_100ns <= 0 {
        return pos_ms;
    }
    let now_win_100ns = now_unix_100ns.saturating_add(WINDOWS_TO_UNIX_EPOCH_100NS);
    let elapsed_ms = timespan_to_ms(now_win_100ns.saturating_sub(last_updated_100ns));
    let adjusted = pos_ms.saturating_add(elapsed_ms);
    if duration_ms > 0 {
        adjusted.min(duration_ms)
    } else {
        adjusted
    }
}

fn now_unix_100ns() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_nanos() / 100) as i64)
        .unwrap_or(0)
}

fn samples_match_timeline(a: &Option<GsmtcSample>, b: &Option<GsmtcSample>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.app_id == y.app_id
                && x.track == y.track
                && x.playing == y.playing
                && x.raw_position_ms == y.raw_position_ms
                && x.last_updated_100ns == y.last_updated_100ns
                && x.thumbnail_bytes == y.thumbnail_bytes
        }
        _ => false,
    }
}

/// Converts a WinRT `TimeSpan` (100-nanosecond ticks) to non-negative milliseconds.
pub(crate) fn timespan_to_ms(ticks: i64) -> u64 {
    if ticks <= 0 {
        0
    } else {
        (ticks / 10_000) as u64
    }
}

/// Returns `true` if the GSMTC `SourceAppUserModelId` belongs to Spotify.
pub(crate) fn is_spotify_app_id(app_id: &str) -> bool {
    app_id.to_ascii_lowercase().contains("spotify")
}

fn run_worker_loop(
    poll_interval: Duration,
    stop: Arc<AtomicBool>,
    tx: watch::Sender<Option<GsmtcSample>>,
) {
    let ro_init = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let mut manager: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
    let mut last_track_key = String::new();
    let mut cached_thumb: Option<Vec<u8>> = None;

    while !stop.load(Ordering::Relaxed) {
        if manager.is_none() {
            manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                .ok()
                .and_then(|op| op.join().ok());
        }

        let sample = manager.as_ref().and_then(|mgr| {
            let session = select_preferred_session(mgr)?;
            read_session_sample(&session, &mut last_track_key, &mut cached_thumb)
        });

        if sample.is_none() {
            last_track_key.clear();
            cached_thumb = None;
        }

        let _ = tx.send_if_modified(|current| {
            if !samples_match_timeline(current, &sample) {
                *current = sample;
                true
            } else {
                false
            }
        });

        thread::sleep(poll_interval);
    }

    if ro_init.is_ok() {
        unsafe { RoUninitialize() };
    }
}

fn select_preferred_session(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
) -> Option<GlobalSystemMediaTransportControlsSession> {
    let sessions = manager.GetSessions().ok()?;
    let count = sessions.Size().ok()?;
    if count == 0 {
        return manager.GetCurrentSession().ok();
    }

    let mut spotify_candidate: Option<GlobalSystemMediaTransportControlsSession> = None;
    let mut playing_candidate: Option<GlobalSystemMediaTransportControlsSession> = None;

    for idx in 0..count {
        let Ok(session) = sessions.GetAt(idx) else {
            continue;
        };
        let app_id = session
            .SourceAppUserModelId()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        let is_playing = session
            .GetPlaybackInfo()
            .and_then(|info| info.PlaybackStatus())
            .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
            .unwrap_or(false);

        if is_spotify_app_id(&app_id) {
            if is_playing {
                return Some(session);
            }
            if spotify_candidate.is_none() {
                spotify_candidate = Some(session);
            }
            continue;
        }

        if is_playing && playing_candidate.is_none() {
            playing_candidate = Some(session);
        }
    }

    spotify_candidate
        .or(playing_candidate)
        .or_else(|| manager.GetCurrentSession().ok())
        .or_else(|| sessions.GetAt(0).ok())
}

fn read_session_sample(
    session: &GlobalSystemMediaTransportControlsSession,
    last_track_key: &mut String,
    cached_thumb: &mut Option<Vec<u8>>,
) -> Option<GsmtcSample> {
    let app_id = session
        .SourceAppUserModelId()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();

    let media = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = media.Title().map(|s| s.to_string_lossy()).unwrap_or_default();
    let artist = media
        .Artist()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    if title.trim().is_empty() && artist.trim().is_empty() {
        return None;
    }

    let album_raw = media
        .AlbumTitle()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let album = if album_raw.trim().is_empty() {
        None
    } else {
        Some(album_raw)
    };

    let playing = session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false);

    let (duration_ms, position_ms, raw_position_ms, last_updated_100ns) =
        match session.GetTimelineProperties() {
            Ok(timeline) => {
                let start = timeline.StartTime().map(|t| t.Duration).unwrap_or(0);
                let end = timeline.EndTime().map(|t| t.Duration).unwrap_or(0);
                let pos = timeline.Position().map(|t| t.Duration).unwrap_or(0);
                let last_updated = timeline
                    .LastUpdatedTime()
                    .map(|dt| dt.UniversalTime)
                    .unwrap_or(0);
                let dur = timespan_to_ms(end.saturating_sub(start));
                let raw_pos_ms = timespan_to_ms(pos.saturating_sub(start));
                let adj_pos_ms = adjust_position_with_last_updated(
                    raw_pos_ms,
                    dur,
                    playing,
                    last_updated,
                    now_unix_100ns(),
                );
                (dur, adj_pos_ms, raw_pos_ms, last_updated)
            }
            Err(_) => (0, 0, 0, 0),
        };

    let track_key = format!("{app_id}|{title}|{artist}|{}", album.as_deref().unwrap_or(""));
    if *last_track_key != track_key {
        *last_track_key = track_key;
        *cached_thumb = read_thumbnail_bytes(&media);
    }

    Some(GsmtcSample {
        app_id,
        track: TrackMetadata {
            title,
            artist,
            album,
            duration_ms,
            track_id: None,
            artwork_url: None,
        },
        playing,
        position_ms,
        raw_position_ms,
        last_updated_100ns,
        thumbnail_bytes: cached_thumb.clone(),
    })
}

fn read_thumbnail_bytes(
    media: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Option<Vec<u8>> {
    let thumb_ref = media.Thumbnail().ok()?;
    let stream = thumb_ref.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > 16 * 1024 * 1024 {
        return None;
    }

    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    let loaded = reader.LoadAsync(size as u32).ok()?.join().ok()?;
    if loaded == 0 {
        return None;
    }

    let mut bytes = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timespan_conversion_handles_negative_and_positive() {
        assert_eq!(timespan_to_ms(-50_000), 0);
        assert_eq!(timespan_to_ms(0), 0);
        assert_eq!(timespan_to_ms(12_340_000), 1_234);
    }

    #[test]
    fn detects_spotify_app_id_variants() {
        assert!(is_spotify_app_id("Spotify.exe"));
        assert!(is_spotify_app_id("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"));
        assert!(!is_spotify_app_id("msedge.exe"));
    }

    #[test]
    fn adjust_position_accounts_for_last_updated_and_clamps() {
        let now_unix_100ns = 1_700_000_000_i64 * 10_000_000;
        let last_updated_100ns =
            (now_unix_100ns + WINDOWS_TO_UNIX_EPOCH_100NS) - (12_500 * 10_000);
        // Playing adds 12.5s elapsed
        assert_eq!(
            adjust_position_with_last_updated(10_000, 180_000, true, last_updated_100ns, now_unix_100ns),
            22_500
        );
        // Clamps to duration
        assert_eq!(
            adjust_position_with_last_updated(175_000, 180_000, true, last_updated_100ns, now_unix_100ns),
            180_000
        );
        // Paused does not extrapolate
        assert_eq!(
            adjust_position_with_last_updated(10_000, 180_000, false, last_updated_100ns, now_unix_100ns),
            10_000
        );
    }
}
