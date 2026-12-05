//! Playback coordination across Spotify PKCE and Windows GSMTC with automatic
//! health-based fallback and smooth clock extrapolation.

pub mod clock;
pub mod gsmtc;
pub mod spotify;

use std::time::Duration;

use crate::types::{AttentionReason, PlaybackSource, SourceStatus, TrackMetadata};

use self::clock::ClockExtrapolator;
use self::gsmtc::GsmtcSample;
use self::spotify::{CredentialStore, SpotifyClient, SpotifyPollResult};

/// Number of consecutive HTTP 429 responses before falling back to GSMTC.
const MAX_CONSECUTIVE_RATE_LIMITS: u32 = 2;

/// Number of consecutive network/API errors before falling back to GSMTC.
const MAX_CONSECUTIVE_ERRORS: u32 = 2;

/// Unified playback state produced by [`PlaybackCoordinator`].
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackState {
    pub active_source: PlaybackSource,
    pub configured_source: PlaybackSource,
    pub fallback_active: bool,
    pub source_status: SourceStatus,
    pub track: Option<TrackMetadata>,
    pub playing: bool,
    pub position_ms: u64,
    pub thumbnail_bytes: Option<Vec<u8>>,
    pub attention: Option<AttentionReason>,
}

/// Coordinates Spotify Web API polling and Windows GSMTC fallback, driving a
/// shared [`ClockExtrapolator`].
pub struct PlaybackCoordinator {
    configured_source: PlaybackSource,
    active_source: PlaybackSource,
    fallback_active: bool,
    source_status: SourceStatus,
    clock: ClockExtrapolator,
    current_track: Option<TrackMetadata>,
    thumbnail_bytes: Option<Vec<u8>>,
    attention: Option<AttentionReason>,
    consecutive_429: u32,
    consecutive_errors: u32,
    last_gsmtc_marker: Option<(u64, i64, bool)>,
}

impl PlaybackCoordinator {
    /// Creates a new coordinator configured for `source`.
    pub fn new(source: PlaybackSource) -> Self {
        Self {
            configured_source: source,
            active_source: source,
            fallback_active: false,
            source_status: SourceStatus::Connecting,
            clock: ClockExtrapolator::new(),
            current_track: None,
            thumbnail_bytes: None,
            attention: None,
            consecutive_429: 0,
            consecutive_errors: 0,
            last_gsmtc_marker: None,
        }
    }

    /// Changes the user's preferred playback source and resets fallback state.
    pub fn set_configured_source(&mut self, source: PlaybackSource) {
        self.configured_source = source;
        self.active_source = source;
        self.fallback_active = false;
        self.consecutive_429 = 0;
        self.consecutive_errors = 0;
        self.attention = None;
        self.source_status = SourceStatus::Connecting;
    }

    /// Returns `true` when GSMTC samples should be used to drive playback.
    pub fn should_use_gsmtc(&self) -> bool {
        self.configured_source == PlaybackSource::Gsmtc || self.fallback_active
    }

    /// Applies a GSMTC sample if GSMTC is the active source (either primary or
    /// fallback).
    pub fn apply_gsmtc_sample(&mut self, sample: Option<GsmtcSample>) {
        if !self.should_use_gsmtc() {
            return;
        }
        self.active_source = PlaybackSource::Gsmtc;
        match sample {
            Some(s) => {
                if !self.fallback_active {
                    self.source_status = SourceStatus::Connected;
                }
                let marker = (s.raw_position_ms, s.last_updated_100ns, s.playing);
                let same_track = self.current_track.as_ref().is_some_and(|prev| {
                    prev.title == s.track.title && prev.artist == s.track.artist
                });
                if !same_track || self.last_gsmtc_marker != Some(marker) {
                    self.last_gsmtc_marker = Some(marker);
                    self.update_track_and_clock(s.track, s.position_ms, s.playing);
                } else {
                    self.current_track = Some(s.track);
                }
                self.thumbnail_bytes = s.thumbnail_bytes;
            }
            None => {
                if !self.fallback_active {
                    self.source_status = SourceStatus::Disconnected;
                }
                self.current_track = None;
                self.thumbnail_bytes = None;
                self.last_gsmtc_marker = None;
                self.clock.set_playing(false);
            }
        }
    }

    /// Polls Spotify (when configured and not currently bypassed) and falls back
    /// seamlessly to GSMTC on expired auth, 429 exhaustion, offline network, or
    /// lapsed Premium.
    pub async fn poll_spotify(
        &mut self,
        client: &mut SpotifyClient,
        store: &dyn CredentialStore,
    ) -> Duration {
        if self.configured_source != PlaybackSource::SpotifyPkce {
            return Duration::from_millis(1_000);
        }
        let result = client.poll_player(store).await;
        self.handle_spotify_poll_result(result)
    }

    /// Pure state transition for a [`SpotifyPollResult`], returning the next
    /// recommended poll delay.
    pub fn handle_spotify_poll_result(&mut self, result: SpotifyPollResult) -> Duration {
        match result {
            SpotifyPollResult::Active {
                track,
                playing,
                position_ms,
            } => {
                self.consecutive_429 = 0;
                self.consecutive_errors = 0;
                self.fallback_active = false;
                self.active_source = PlaybackSource::SpotifyPkce;
                self.source_status = SourceStatus::Connected;
                self.attention = None;
                self.update_track_and_clock(track, position_ms, playing);
                spotify::adaptive_poll_interval(playing, None)
            }
            SpotifyPollResult::NoActiveDevice => {
                self.consecutive_429 = 0;
                self.consecutive_errors = 0;
                self.fallback_active = false;
                self.active_source = PlaybackSource::SpotifyPkce;
                self.source_status = SourceStatus::Connected;
                self.current_track = None;
                self.clock.set_playing(false);
                spotify::adaptive_poll_interval(false, None)
            }
            SpotifyPollResult::RateLimited { retry_after_secs } => {
                self.consecutive_429 += 1;
                self.source_status = SourceStatus::RateLimited { retry_after_secs };
                if self.consecutive_429 >= MAX_CONSECUTIVE_RATE_LIMITS || retry_after_secs > 15 {
                    self.activate_gsmtc_fallback(None);
                }
                spotify::adaptive_poll_interval(false, Some(retry_after_secs))
            }
            SpotifyPollResult::Unauthorized => {
                self.source_status = SourceStatus::Error {
                    message: "Spotify authorization expired".to_string(),
                };
                self.activate_gsmtc_fallback(Some(AttentionReason::SpotifyTokenExpired));
                Duration::from_secs(15)
            }
            SpotifyPollResult::PremiumRequired => {
                self.source_status = SourceStatus::Error {
                    message: "Spotify Premium is required for Web API playback".to_string(),
                };
                self.activate_gsmtc_fallback(Some(AttentionReason::SpotifyAuthRequired));
                Duration::from_secs(30)
            }
            SpotifyPollResult::Error(msg) => {
                self.consecutive_errors += 1;
                self.source_status = SourceStatus::Error { message: msg };
                if self.consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                    self.activate_gsmtc_fallback(None);
                }
                Duration::from_secs(5)
            }
        }
    }

    /// Returns a live [`PlaybackState`] snapshot with the extrapolated clock position.
    pub fn snapshot(&mut self) -> PlaybackState {
        let position_ms = self.clock.position_ms();
        PlaybackState {
            active_source: self.active_source,
            configured_source: self.configured_source,
            fallback_active: self.fallback_active,
            source_status: self.source_status.clone(),
            track: self.current_track.clone(),
            playing: self.clock.is_playing(),
            position_ms,
            thumbnail_bytes: self.thumbnail_bytes.clone(),
            attention: self.attention.clone(),
        }
    }

    /// Clears any pending [`AttentionReason`] once acknowledged by the UI.
    pub fn clear_attention(&mut self) {
        self.attention = None;
    }

    fn activate_gsmtc_fallback(&mut self, attention: Option<AttentionReason>) {
        self.fallback_active = true;
        self.active_source = PlaybackSource::Gsmtc;
        if attention.is_some() {
            self.attention = attention;
        }
    }

    fn update_track_and_clock(
        &mut self,
        track: TrackMetadata,
        position_ms: u64,
        playing: bool,
    ) {
        let same_track = self.current_track.as_ref().is_some_and(|prev| {
            prev.title == track.title && prev.artist == track.artist
        });

        let duration_ms = track.duration_ms;
        if same_track {
            self.clock.sync(position_ms, duration_ms, playing);
        } else {
            self.clock.reset(position_ms, duration_ms, playing);
        }
        self.current_track = Some(track);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(title: &str) -> TrackMetadata {
        TrackMetadata {
            title: title.to_string(),
            artist: "Artist".to_string(),
            album: Some("Album".to_string()),
            duration_ms: 210_000,
            track_id: None,
            artwork_url: None,
        }
    }

    #[test]
    fn falls_back_to_gsmtc_on_expired_auth_and_recovers_on_active() {
        let mut coord = PlaybackCoordinator::new(PlaybackSource::SpotifyPkce);
        let delay = coord.handle_spotify_poll_result(SpotifyPollResult::Unauthorized);
        assert!(delay >= Duration::from_secs(10));
        assert!(coord.should_use_gsmtc());

        let snap = coord.snapshot();
        assert!(snap.fallback_active);
        assert_eq!(snap.active_source, PlaybackSource::Gsmtc);
        assert_eq!(snap.attention, Some(AttentionReason::SpotifyTokenExpired));

        // GSMTC sample updates track while in fallback mode.
        coord.apply_gsmtc_sample(Some(GsmtcSample {
            app_id: "Spotify.exe".to_string(),
            track: sample_track("Fallback Song"),
            playing: true,
            position_ms: 12_000,
            raw_position_ms: 12_000,
            last_updated_100ns: 1,
            thumbnail_bytes: None,
        }));
        assert_eq!(
            coord.snapshot().track.as_ref().map(|t| t.title.as_str()),
            Some("Fallback Song")
        );

        // Once Spotify recovers, fallback clears automatically.
        coord.handle_spotify_poll_result(SpotifyPollResult::Active {
            track: sample_track("Spotify Song"),
            playing: true,
            position_ms: 30_000,
        });
        let recovered = coord.snapshot();
        assert!(!recovered.fallback_active);
        assert_eq!(recovered.active_source, PlaybackSource::SpotifyPkce);
        assert_eq!(recovered.attention, None);
    }

    #[test]
    fn falls_back_on_429_exhaustion_and_lapsed_premium() {
        let mut coord = PlaybackCoordinator::new(PlaybackSource::SpotifyPkce);
        let d1 = coord.handle_spotify_poll_result(SpotifyPollResult::RateLimited {
            retry_after_secs: 4,
        });
        assert_eq!(d1, Duration::from_secs(4));
        assert!(!coord.should_use_gsmtc());

        coord.handle_spotify_poll_result(SpotifyPollResult::RateLimited {
            retry_after_secs: 8,
        });
        assert!(coord.should_use_gsmtc());

        let mut coord2 = PlaybackCoordinator::new(PlaybackSource::SpotifyPkce);
        coord2.handle_spotify_poll_result(SpotifyPollResult::PremiumRequired);
        assert!(coord2.should_use_gsmtc());
        assert_eq!(
            coord2.snapshot().attention,
            Some(AttentionReason::SpotifyAuthRequired)
        );
    }
}
