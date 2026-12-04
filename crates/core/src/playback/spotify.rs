//! Spotify Web API OAuth 2.0 PKCE (`S256`) authentication, loopback callback
//! listener (`127.0.0.1:<port>/callback`), Windows Credential Manager token
//! persistence via `keyring`, and adaptive `GET /v1/me/player` polling.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

use crate::types::TrackMetadata;

/// Default loopback port for the Spotify OAuth PKCE redirect URI.
pub const DEFAULT_REDIRECT_PORT: u16 = 8888;

const SPOTIFY_AUTH_URL: &str = "https://accounts.spotify.com/authorize";
const SPOTIFY_TOKEN_URL: &str = "https://accounts.spotify.com/api/token";
const SPOTIFY_PLAYER_URL: &str = "https://api.spotify.com/v1/me/player";
const SPOTIFY_SCOPES: &str = "user-read-playback-state user-read-currently-playing";
const KEYRING_SERVICE: &str = "Vellum";
const KEYRING_USER: &str = "spotify_refresh_token";

/// Errors returned by Spotify PKCE auth or Web API polling.
#[derive(Debug)]
pub enum SpotifyError {
    InvalidClientId,
    LoopbackBindFailed(std::io::Error),
    CallbackTimeout,
    CallbackRejected(String),
    StateMismatch,
    MissingCode,
    Http(reqwest::Error),
    TokenExchangeFailed { status: u16, body: String },
    Keyring(String),
}

impl std::fmt::Display for SpotifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidClientId => write!(f, "Spotify Client ID is empty"),
            Self::LoopbackBindFailed(e) => {
                write!(f, "failed to bind loopback listener on 127.0.0.1: {e}")
            }
            Self::CallbackTimeout => write!(f, "timed out waiting for Spotify OAuth callback"),
            Self::CallbackRejected(err) => write!(f, "Spotify OAuth error: {err}"),
            Self::StateMismatch => write!(f, "OAuth state parameter mismatch"),
            Self::MissingCode => write!(f, "OAuth callback missing authorization code"),
            Self::Http(e) => write!(f, "Spotify HTTP error: {e}"),
            Self::TokenExchangeFailed { status, body } => {
                write!(f, "Spotify token endpoint returned HTTP {status}: {body}")
            }
            Self::Keyring(msg) => write!(f, "Windows Credential Manager error: {msg}"),
        }
    }
}

impl std::error::Error for SpotifyError {}

impl From<reqwest::Error> for SpotifyError {
    fn from(err: reqwest::Error) -> Self {
        Self::Http(err)
    }
}

/// Returns the strict loopback redirect URI (`http://127.0.0.1:<port>/callback`, never `localhost`).
pub fn redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}/callback")
}

/// Generated OAuth 2.0 PKCE (`S256`) verifier, challenge, and CSRF state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PkceChallenge {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

/// Generates a fresh cryptographic PKCE `S256` verifier/challenge pair and state token.
pub fn generate_pkce() -> PkceChallenge {
    let mut verifier_bytes = [0u8; 48];
    let mut state_bytes = [0u8; 16];
    let mut rng = rand::thread_rng();
    rng.fill_bytes(&mut verifier_bytes);
    rng.fill_bytes(&mut state_bytes);

    let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
    let challenge_hash = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(challenge_hash);
    let state = URL_SAFE_NO_PAD.encode(state_bytes);

    PkceChallenge {
        verifier,
        challenge,
        state,
    }
}

/// Builds the Spotify `/authorize` URL for PKCE `S256` authentication.
pub fn build_authorize_url(
    client_id: &str,
    redirect_uri_str: &str,
    pkce: &PkceChallenge,
) -> Result<String, SpotifyError> {
    if client_id.trim().is_empty() {
        return Err(SpotifyError::InvalidClientId);
    }
    let mut url = Url::parse(SPOTIFY_AUTH_URL).expect("valid static spotify auth url");
    url.query_pairs_mut()
        .append_pair("client_id", client_id.trim())
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", redirect_uri_str)
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", &pkce.challenge)
        .append_pair("state", &pkce.state)
        .append_pair("scope", SPOTIFY_SCOPES);
    Ok(url.to_string())
}

/// Binds a single-use TCP listener strictly on `127.0.0.1:<port>` and waits for
/// `/callback?code=...&state=...`.
pub async fn await_loopback_callback(
    port: u16,
    expected_state: &str,
    timeout: Duration,
) -> Result<String, SpotifyError> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(SpotifyError::LoopbackBindFailed)?;

    tokio::time::timeout(timeout, async move {
        let (mut stream, _) = listener
            .accept()
            .await
            .map_err(SpotifyError::LoopbackBindFailed)?;

        let mut buf = [0u8; 4096];
        let n = stream
            .read(&mut buf)
            .await
            .map_err(SpotifyError::LoopbackBindFailed)?;
        let req = String::from_utf8_lossy(&buf[..n]);
        let path = req
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or("/");

        let parsed = parse_callback_query(path, expected_state);
        let (status_line, body) = match &parsed {
            Ok(_) => (
                "HTTP/1.1 200 OK",
                "<html><body style='background:#0b0d12;color:#f5f5f8;font-family:sans-serif;padding:40px'><h2>Vellum connected to Spotify</h2><p>You can close this browser tab and return to Vellum.</p></body></html>",
            ),
            Err(e) => (
                "HTTP/1.1 400 Bad Request",
                &*format!(
                    "<html><body style='background:#0b0d12;color:#f87171;font-family:sans-serif;padding:40px'><h2>Spotify authorization failed</h2><p>{e}</p></body></html>"
                ),
            ),
        };

        let response = format!(
            "{status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;

        parsed
    })
    .await
    .map_err(|_| SpotifyError::CallbackTimeout)?
}

pub(crate) fn parse_callback_query(path: &str, expected_state: &str) -> Result<String, SpotifyError> {
    let full = format!("http://127.0.0.1{path}");
    let url = Url::parse(&full).map_err(|_| SpotifyError::MissingCode)?;
    let params: HashMap<String, String> = url.query_pairs().into_owned().collect();

    if let Some(err) = params.get("error") {
        return Err(SpotifyError::CallbackRejected(err.clone()));
    }
    let state = params.get("state").map(String::as_str).unwrap_or("");
    if state != expected_state {
        return Err(SpotifyError::StateMismatch);
    }
    params
        .get("code")
        .filter(|c| !c.is_empty())
        .cloned()
        .ok_or(SpotifyError::MissingCode)
}

/// Abstract token persistence so tests can swap Windows Credential Manager for
/// an in-memory store.
pub trait CredentialStore: Send + Sync {
    fn save_refresh_token(&self, token: &str) -> Result<(), SpotifyError>;
    fn load_refresh_token(&self) -> Result<Option<String>, SpotifyError>;
    fn delete_refresh_token(&self) -> Result<(), SpotifyError>;
}

/// Windows Credential Manager backend powered by `keyring` 4.2.0.
#[derive(Default, Debug, Clone)]
pub struct KeyringCredentialStore;

impl CredentialStore for KeyringCredentialStore {
    fn save_refresh_token(&self, token: &str) -> Result<(), SpotifyError> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
            .map_err(|e| SpotifyError::Keyring(e.to_string()))?;
        entry
            .set_password(token)
            .map_err(|e| SpotifyError::Keyring(e.to_string()))
    }

    fn load_refresh_token(&self) -> Result<Option<String>, SpotifyError> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
            .map_err(|e| SpotifyError::Keyring(e.to_string()))?;
        match entry.get_password() {
            Ok(pw) if !pw.is_empty() => Ok(Some(pw)),
            Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(SpotifyError::Keyring(e.to_string())),
        }
    }

    fn delete_refresh_token(&self) -> Result<(), SpotifyError> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
            .map_err(|e| SpotifyError::Keyring(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SpotifyError::Keyring(e.to_string())),
        }
    }
}

/// OAuth token bundle held in memory during a session.
#[derive(Clone, Debug)]
pub struct SpotifyToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: Instant,
}

impl SpotifyToken {
    /// Returns `true` if the access token has expired or will expire within 30 seconds.
    pub fn is_expiring(&self) -> bool {
        Instant::now() + Duration::from_secs(30) >= self.expires_at
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
}

/// Outcome of a single `GET /v1/me/player` poll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpotifyPollResult {
    Active {
        track: TrackMetadata,
        playing: bool,
        position_ms: u64,
    },
    NoActiveDevice,
    RateLimited {
        retry_after_secs: u64,
    },
    Unauthorized,
    PremiumRequired,
    Error(String),
}

#[derive(Deserialize)]
struct PlayerResponse {
    is_playing: bool,
    progress_ms: Option<u64>,
    item: Option<PlayerItem>,
}

#[derive(Deserialize)]
struct PlayerItem {
    id: Option<String>,
    name: String,
    duration_ms: u64,
    artists: Vec<PlayerArtist>,
    album: Option<PlayerAlbum>,
}

#[derive(Deserialize)]
struct PlayerArtist {
    name: String,
}

#[derive(Deserialize)]
struct PlayerAlbum {
    name: String,
    images: Vec<PlayerImage>,
}

#[derive(Deserialize)]
struct PlayerImage {
    url: String,
}

/// Stateful Spotify Web API client for PKCE token exchange, refresh, and
/// adaptive `GET /v1/me/player` polling.
pub struct SpotifyClient {
    http: Client,
    client_id: String,
    token: Option<SpotifyToken>,
}

impl SpotifyClient {
    pub fn new(client_id: impl Into<String>) -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            http,
            client_id: client_id.into(),
            token: None,
        }
    }

    pub fn set_client_id(&mut self, client_id: impl Into<String>) {
        self.client_id = client_id.into();
    }

    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }

    pub fn clear_token(&mut self) {
        self.token = None;
    }

    /// Exchanges an authorization code for access + refresh tokens and saves the
    /// refresh token in `store`.
    pub async fn exchange_code(
        &mut self,
        code: &str,
        redirect_uri_str: &str,
        verifier: &str,
        store: &dyn CredentialStore,
    ) -> Result<(), SpotifyError> {
        let resp = self
            .http
            .post(SPOTIFY_TOKEN_URL)
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect_uri_str),
                ("client_id", self.client_id.trim()),
                ("code_verifier", verifier),
            ])
            .send()
            .await?;

        self.apply_token_response(resp, None, store).await
    }

    /// Refreshes the access token using the stored refresh token.
    pub async fn refresh_access_token(
        &mut self,
        refresh_token: &str,
        store: &dyn CredentialStore,
    ) -> Result<(), SpotifyError> {
        let resp = self
            .http
            .post(SPOTIFY_TOKEN_URL)
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
                ("client_id", self.client_id.trim()),
            ])
            .send()
            .await?;

        self.apply_token_response(resp, Some(refresh_token.to_string()), store)
            .await
    }

    async fn apply_token_response(
        &mut self,
        resp: reqwest::Response,
        fallback_refresh: Option<String>,
        store: &dyn CredentialStore,
    ) -> Result<(), SpotifyError> {
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(SpotifyError::TokenExchangeFailed {
                status: status.as_u16(),
                body,
            });
        }

        let parsed: TokenResponse = resp.json().await?;
        let refresh = parsed.refresh_token.or(fallback_refresh);
        if let Some(ref rt) = refresh {
            store.save_refresh_token(rt)?;
        }

        self.token = Some(SpotifyToken {
            access_token: parsed.access_token,
            refresh_token: refresh,
            expires_at: Instant::now() + Duration::from_secs(parsed.expires_in),
        });
        Ok(())
    }

    /// Polls `GET /v1/me/player`, automatically refreshing an expiring token if
    /// possible, and honoring `Retry-After` on HTTP 429.
    pub async fn poll_player(&mut self, store: &dyn CredentialStore) -> SpotifyPollResult {
        if let Some(tok) = &self.token {
            if tok.is_expiring() {
                if let Some(rt) = tok.refresh_token.clone() {
                    if self.refresh_access_token(&rt, store).await.is_err() {
                        return SpotifyPollResult::Unauthorized;
                    }
                }
            }
        } else {
            return SpotifyPollResult::Unauthorized;
        }

        let access = match &self.token {
            Some(t) => t.access_token.clone(),
            None => return SpotifyPollResult::Unauthorized,
        };

        let resp = match self
            .http
            .get(SPOTIFY_PLAYER_URL)
            .bearer_auth(&access)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => return SpotifyPollResult::Error(e.to_string()),
        };

        match resp.status() {
            StatusCode::NO_CONTENT => SpotifyPollResult::NoActiveDevice,
            StatusCode::UNAUTHORIZED => SpotifyPollResult::Unauthorized,
            StatusCode::FORBIDDEN => SpotifyPollResult::PremiumRequired,
            StatusCode::TOO_MANY_REQUESTS => {
                let retry_after = parse_retry_after(resp.headers());
                SpotifyPollResult::RateLimited {
                    retry_after_secs: retry_after,
                }
            }
            s if s.is_success() => match resp.json::<PlayerResponse>().await {
                Ok(player) => match player.item {
                    Some(item) => {
                        let artist = item
                            .artists
                            .into_iter()
                            .map(|a| a.name)
                            .collect::<Vec<_>>()
                            .join(", ");
                        let (album, artwork_url) = match item.album {
                            Some(alb) => (
                                Some(alb.name),
                                alb.images.into_iter().next().map(|img| img.url),
                            ),
                            None => (None, None),
                        };
                        SpotifyPollResult::Active {
                            track: TrackMetadata {
                                title: item.name,
                                artist,
                                album,
                                duration_ms: item.duration_ms,
                                track_id: item.id,
                                artwork_url,
                            },
                            playing: player.is_playing,
                            position_ms: player.progress_ms.unwrap_or(0),
                        }
                    }
                    None => SpotifyPollResult::NoActiveDevice,
                },
                Err(e) => SpotifyPollResult::Error(format!("invalid player JSON: {e}")),
            },
            other => SpotifyPollResult::Error(format!("HTTP {}", other.as_u16())),
        }
    }
}

/// Parses the `Retry-After` header in seconds, defaulting to `5` seconds.
pub fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> u64 {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|s| s.max(1))
        .unwrap_or(5)
}

/// Computes the next poll delay based on playback state and rate-limit status.
pub fn adaptive_poll_interval(playing: bool, retry_after_secs: Option<u64>) -> Duration {
    if let Some(secs) = retry_after_secs {
        return Duration::from_secs(secs.max(1));
    }
    if playing {
        Duration::from_millis(1_200)
    } else {
        Duration::from_millis(3_500)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_uri_uses_127_0_0_1_never_localhost() {
        let uri = redirect_uri(DEFAULT_REDIRECT_PORT);
        assert_eq!(uri, "http://127.0.0.1:8888/callback");
        assert!(!uri.contains("localhost"));
    }

    #[test]
    fn pkce_challenge_matches_s256_of_verifier() {
        let pkce = generate_pkce();
        assert!(pkce.verifier.len() >= 43);
        let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(pkce.verifier.as_bytes()));
        assert_eq!(pkce.challenge, expected);
    }

    #[test]
    fn authorize_url_contains_required_pkce_params() {
        let pkce = generate_pkce();
        let url = build_authorize_url("my_client_id", &redirect_uri(8888), &pkce).unwrap();
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("http%3A%2F%2F127.0.0.1%3A8888%2Fcallback"));
        assert!(url.contains(&pkce.challenge));
        assert!(url.contains(&pkce.state));
    }

    #[test]
    fn callback_query_validates_state_and_extracts_code() {
        let ok = parse_callback_query("/callback?code=abc123&state=xyz", "xyz").unwrap();
        assert_eq!(ok, "abc123");

        let mismatch = parse_callback_query("/callback?code=abc123&state=wrong", "xyz");
        assert!(matches!(mismatch, Err(SpotifyError::StateMismatch)));

        let denied = parse_callback_query("/callback?error=access_denied&state=xyz", "xyz");
        assert!(matches!(denied, Err(SpotifyError::CallbackRejected(_))));
    }

    #[test]
    fn retry_after_and_adaptive_intervals() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, "17".parse().unwrap());
        assert_eq!(parse_retry_after(&headers), 17);
        assert_eq!(adaptive_poll_interval(true, Some(17)), Duration::from_secs(17));
        assert_eq!(adaptive_poll_interval(true, None), Duration::from_millis(1_200));
        assert_eq!(adaptive_poll_interval(false, None), Duration::from_millis(3_500));
    }

    #[tokio::test]
    async fn loopback_listener_receives_callback_on_127_0_0_1() {
        // Bind ephemeral port 0 first to find a free port, then drop and pass to listener.
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        let handle = tokio::spawn(async move {
            await_loopback_callback(port, "state_ok", Duration::from_secs(3)).await
        });

        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        client
            .write_all(b"GET /callback?code=auth_code_99&state=state_ok HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();

        let code = handle.await.unwrap().unwrap();
        assert_eq!(code, "auth_code_99");
    }
}
