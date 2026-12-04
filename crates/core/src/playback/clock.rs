//! Playback position extrapolation with smooth drift correction and seek snapping.

use std::time::{Duration, Instant};

/// Threshold in milliseconds below which position drift is smoothly eased
/// instead of snapping immediately.
pub const SMOOTH_DRIFT_THRESHOLD_MS: i64 = 120;

/// Threshold in milliseconds above which a position jump is treated as a seek
/// and snapped immediately.
pub const INSTANT_SEEK_THRESHOLD_MS: i64 = 400;

/// Extrapolates live track position (`live_ms = anchor_ms + elapsed`) between
/// sparse playback timeline updates from GSMTC or Spotify.
#[derive(Clone, Debug)]
pub struct ClockExtrapolator {
    anchor_ms: u64,
    anchor_instant: Instant,
    playing: bool,
    duration_ms: u64,
    drift_offset_ms: f64,
}

impl Default for ClockExtrapolator {
    fn default() -> Self {
        Self::new()
    }
}

impl ClockExtrapolator {
    /// Creates a new paused extrapolator anchored at `0 ms`.
    pub fn new() -> Self {
        Self {
            anchor_ms: 0,
            anchor_instant: Instant::now(),
            playing: false,
            duration_ms: 0,
            drift_offset_ms: 0.0,
        }
    }

    /// Resets the clock to a new track starting at `position_ms`.
    pub fn reset(&mut self, position_ms: u64, duration_ms: u64, playing: bool) {
        self.reset_at(position_ms, duration_ms, playing, Instant::now());
    }

    /// Deterministic version of [`Self::reset`] for testing.
    pub fn reset_at(&mut self, position_ms: u64, duration_ms: u64, playing: bool, now: Instant) {
        self.anchor_ms = clamp_duration(position_ms, duration_ms);
        self.anchor_instant = now;
        self.playing = playing;
        self.duration_ms = duration_ms;
        self.drift_offset_ms = 0.0;
    }

    /// Updates play/pause state without losing the current extrapolated position.
    pub fn set_playing(&mut self, playing: bool) {
        self.set_playing_at(playing, Instant::now());
    }

    /// Deterministic version of [`Self::set_playing`] for testing.
    pub fn set_playing_at(&mut self, playing: bool, now: Instant) {
        if self.playing == playing {
            return;
        }
        let current = self.position_ms_at(now);
        self.anchor_ms = current;
        self.anchor_instant = now;
        self.playing = playing;
        self.drift_offset_ms = 0.0;
    }

    /// Incorporates a new timeline sample from GSMTC or Spotify.
    ///
    /// - Drift `<= 120 ms` is absorbed smoothly via `drift_offset_ms`.
    /// - Drift `> 400 ms` snaps immediately (seek / track jump).
    /// - Intermediate drift (`121..=400 ms`) snaps the anchor directly to avoid
    ///   lingering desync.
    pub fn sync(&mut self, reported_ms: u64, duration_ms: u64, playing: bool) {
        self.sync_at(reported_ms, duration_ms, playing, Instant::now());
    }

    /// Deterministic version of [`Self::sync`] for testing.
    pub fn sync_at(
        &mut self,
        reported_ms: u64,
        duration_ms: u64,
        playing: bool,
        now: Instant,
    ) {
        self.duration_ms = duration_ms;
        let clamped_reported = clamp_duration(reported_ms, duration_ms);
        let predicted = self.position_ms_at(now);
        let delta = clamped_reported as i64 - predicted as i64;
        let abs_delta = delta.abs();

        if !self.playing || !playing || abs_delta > INSTANT_SEEK_THRESHOLD_MS {
            self.anchor_ms = clamped_reported;
            self.anchor_instant = now;
            self.playing = playing;
            self.drift_offset_ms = 0.0;
            return;
        }

        if abs_delta <= SMOOTH_DRIFT_THRESHOLD_MS {
            // Keep our current visual position continuous and ease the residual
            // drift out over subsequent ticks.
            self.anchor_ms = predicted;
            self.anchor_instant = now;
            self.drift_offset_ms = delta as f64;
        } else {
            self.anchor_ms = clamped_reported;
            self.anchor_instant = now;
            self.drift_offset_ms = 0.0;
        }
        self.playing = playing;
    }

    /// Returns the current extrapolated playback position in milliseconds.
    pub fn position_ms(&mut self) -> u64 {
        self.position_ms_at(Instant::now())
    }

    /// Deterministic version of [`Self::position_ms`] for testing.
    pub fn position_ms_at(&mut self, now: Instant) -> u64 {
        if !self.playing {
            return clamp_duration(self.anchor_ms, self.duration_ms);
        }
        let elapsed = now
            .saturating_duration_since(self.anchor_instant)
            .as_millis() as i64;

        // Smoothly bleed 25% of remaining small drift per query (bounded by 4ms/step).
        let correction = if self.drift_offset_ms.abs() >= 0.5 {
            let step = self.drift_offset_ms * 0.25;
            self.drift_offset_ms -= step;
            step.round() as i64
        } else {
            self.drift_offset_ms = 0.0;
            0
        };

        if correction != 0 {
            self.anchor_ms = (self.anchor_ms as i64 + correction).max(0) as u64;
        }

        let live = (self.anchor_ms as i64 + elapsed).max(0) as u64;
        clamp_duration(live, self.duration_ms)
    }

    /// Returns whether the clock is currently advancing.
    pub const fn is_playing(&self) -> bool {
        self.playing
    }

    /// Returns the known track duration in milliseconds (`0` if unknown).
    pub const fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    /// Advances the internal anchor by `dt` without wall-clock sleep (useful for tests).
    pub fn advance_for_test(&mut self, dt: Duration) -> u64 {
        let target = self.anchor_instant + dt;
        self.position_ms_at(target)
    }
}

fn clamp_duration(pos_ms: u64, duration_ms: u64) -> u64 {
    if duration_ms > 0 {
        pos_ms.min(duration_ms)
    } else {
        pos_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extrapolates_while_playing_and_freezes_when_paused() {
        let t0 = Instant::now();
        let mut clock = ClockExtrapolator::new();
        clock.reset_at(10_000, 180_000, true, t0);

        assert_eq!(clock.position_ms_at(t0 + Duration::from_millis(500)), 10_500);
        clock.set_playing_at(false, t0 + Duration::from_millis(500));
        assert_eq!(clock.position_ms_at(t0 + Duration::from_millis(2_500)), 10_500);
    }

    #[test]
    fn smooths_small_drift_and_snaps_large_seek() {
        let t0 = Instant::now();
        let mut clock = ClockExtrapolator::new();
        clock.reset_at(20_000, 200_000, true, t0);

        // At t0 + 1000ms, predicted is 21_000ms. Report 21_080ms (+80ms <= 120ms).
        let t1 = t0 + Duration::from_millis(1_000);
        clock.sync_at(21_080, 200_000, true, t1);
        let p1 = clock.position_ms_at(t1);
        // Should not jump straight to 21_080 on the first tick; should ease smoothly.
        assert!(p1 > 21_000 && p1 < 21_080, "p1={p1}");

        // Large seek (>400ms) snaps immediately.
        let t2 = t1 + Duration::from_millis(500);
        clock.sync_at(95_000, 200_000, true, t2);
        assert_eq!(clock.position_ms_at(t2), 95_000);
    }

    #[test]
    fn clamps_to_track_duration() {
        let t0 = Instant::now();
        let mut clock = ClockExtrapolator::new();
        clock.reset_at(99_000, 100_000, true, t0);
        assert_eq!(clock.position_ms_at(t0 + Duration::from_millis(5_000)), 100_000);
    }
}
