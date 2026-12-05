//! Named Pipe (`\\.\pipe\vellum-control`) length-delimited JSON control protocol
//! between the Tauri control/tray app and the Vellum background daemon.

use std::io;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};

use crate::settings::{AllowlistEntry, VellumSettings};
use crate::types::{AttentionReason, OverlaySnapshot, PlaybackSource};

/// Win32 Named Pipe path for Vellum control messages.
pub const CONTROL_PIPE_NAME: &str = r"\\.\pipe\vellum-control";

/// Maximum allowed length-delimited JSON frame size (4 MiB).
pub const MAX_CONTROL_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Commands sent from the Tauri UI / tray / CLI to the Vellum daemon.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", content = "payload", rename_all = "snake_case")]
pub enum ControlCommand {
    ApplySettings(VellumSettings),
    AdjustOffset { delta_ms: i64 },
    SetOffset { offset_ms: i64 },
    SwitchSource(PlaybackSource),
    StartSpotifyPkce,
    DisconnectSpotify,
    SaveSpotifySpDc { sp_dc: String },
    ClearSpotifySpDc,
    ToggleUnlock,
    SetUnlocked(bool),
    TogglePause,
    AddAllowlistEntry(AllowlistEntry),
    RemoveAllowlistEntry { process_name: String },
    InjectHook { pid: u32, process_name: String },
    EjectHook { pid: u32 },
    CompleteOnboarding,
    RequestState,
    ShutdownDaemon,
}

/// Events pushed from the Vellum daemon to connected control-pipe clients.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload", rename_all = "snake_case")]
pub enum ControlEvent {
    StateSnapshot(Box<OverlaySnapshot>),
    SettingsUpdated(VellumSettings),
    AttentionRequired(AttentionReason),
    HookStatus {
        active: bool,
        pid: Option<u32>,
        process_name: Option<String>,
        message: Option<String>,
    },
    SpotifyPkceAuthUrl {
        url: String,
    },
    Error {
        message: String,
    },
}

/// Errors produced by length-delimited JSON control-pipe framing.
#[derive(Debug)]
pub enum ControlIpcError {
    FrameTooLarge { len: usize },
    Io(io::Error),
    Json(serde_json::Error),
}

impl std::fmt::Display for ControlIpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FrameTooLarge { len } => {
                write!(f, "control frame length {len} exceeds {MAX_CONTROL_FRAME_BYTES}")
            }
            Self::Io(e) => write!(f, "control pipe I/O error: {e}"),
            Self::Json(e) => write!(f, "control pipe JSON error: {e}"),
        }
    }
}

impl std::error::Error for ControlIpcError {}

impl From<io::Error> for ControlIpcError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<serde_json::Error> for ControlIpcError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

/// Serializes `msg` as JSON and writes a 4-byte little-endian length-prefixed frame.
pub async fn write_frame<W, T>(writer: &mut W, msg: &T) -> Result<(), ControlIpcError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let bytes = serde_json::to_vec(msg)?;
    if bytes.len() > MAX_CONTROL_FRAME_BYTES {
        return Err(ControlIpcError::FrameTooLarge { len: bytes.len() });
    }
    let len_prefix = (bytes.len() as u32).to_le_bytes();
    writer.write_all(&len_prefix).await?;
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Reads a 4-byte little-endian length-prefixed JSON frame and deserializes it.
///
/// Returns `Ok(None)` on clean EOF before the length prefix.
pub async fn read_frame<R, T>(reader: &mut R) -> Result<Option<T>, ControlIpcError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(ControlIpcError::Io(e)),
    }

    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_CONTROL_FRAME_BYTES {
        return Err(ControlIpcError::FrameTooLarge { len });
    }

    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    let value = serde_json::from_slice(&payload)?;
    Ok(Some(value))
}

/// Creates a Win32 Named Pipe server instance for `pipe_name`.
///
/// Pass `first_instance = true` for the initial listener creation and `false`
/// for subsequent instances in the accept loop.
pub fn create_pipe_server(pipe_name: &str, first_instance: bool) -> io::Result<NamedPipeServer> {
    let mut opts = ServerOptions::new();
    opts.first_pipe_instance(first_instance);
    opts.create(pipe_name)
}

/// Creates a Win32 Named Pipe server instance on [`CONTROL_PIPE_NAME`].
pub fn create_default_pipe_server(first_instance: bool) -> io::Result<NamedPipeServer> {
    create_pipe_server(CONTROL_PIPE_NAME, first_instance)
}

/// Connects to a Win32 Named Pipe server at `pipe_name`, retrying briefly if
/// all pipe instances are busy (`ERROR_PIPE_BUSY` / win32 error 231).
pub async fn connect_pipe_client(pipe_name: &str) -> io::Result<NamedPipeClient> {
    const ERROR_PIPE_BUSY: i32 = 231;
    let mut attempts = 0u32;
    loop {
        match ClientOptions::new().open(pipe_name) {
            Ok(client) => return Ok(client),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempts < 20 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Connects to [`CONTROL_PIPE_NAME`].
pub async fn connect_default_pipe_client() -> io::Result<NamedPipeClient> {
    connect_pipe_client(CONTROL_PIPE_NAME).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn control_command_and_event_frame_roundtrip() {
        let (mut client, mut server) = tokio::io::duplex(4096);

        let cmd = ControlCommand::InjectHook {
            pid: 4242,
            process_name: "game.exe".to_string(),
        };
        write_frame(&mut client, &cmd).await.expect("write cmd");

        let recv_cmd: ControlCommand = read_frame(&mut server)
            .await
            .expect("read cmd")
            .expect("expected frame");
        assert_eq!(recv_cmd, cmd);

        let evt = ControlEvent::HookStatus {
            active: true,
            pid: Some(4242),
            process_name: Some("game.exe".to_string()),
            message: None,
        };
        write_frame(&mut server, &evt).await.expect("write evt");

        let recv_evt: ControlEvent = read_frame(&mut client)
            .await
            .expect("read evt")
            .expect("expected frame");
        assert_eq!(recv_evt, evt);
    }

    #[tokio::test]
    async fn control_frame_rejects_oversized_length() {
        let oversized_len = ((MAX_CONTROL_FRAME_BYTES + 1) as u32).to_le_bytes();
        let mut cursor = std::io::Cursor::new(oversized_len.to_vec());
        let res: Result<Option<ControlCommand>, _> = read_frame(&mut cursor).await;
        assert!(matches!(res, Err(ControlIpcError::FrameTooLarge { .. })));
    }

    #[tokio::test]
    async fn named_pipe_server_and_client_roundtrip() {
        let pipe_name = format!(
            r"\\.\pipe\vellum-control-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let mut server = create_pipe_server(&pipe_name, true).expect("create pipe server");
        let pipe_name_client = pipe_name.clone();

        let client_task = tokio::spawn(async move {
            let mut client = connect_pipe_client(&pipe_name_client)
                .await
                .expect("connect pipe client");
            write_frame(&mut client, &ControlCommand::RequestState)
                .await
                .expect("write cmd");
            let evt: ControlEvent = read_frame(&mut client)
                .await
                .expect("read evt")
                .expect("evt frame");
            evt
        });

        server.connect().await.expect("accept client");
        let cmd: ControlCommand = read_frame(&mut server)
            .await
            .expect("read cmd")
            .expect("cmd frame");
        assert_eq!(cmd, ControlCommand::RequestState);

        let sent_evt = ControlEvent::Error {
            message: "ok".to_string(),
        };
        write_frame(&mut server, &sent_evt)
            .await
            .expect("write evt");

        let recv_evt = client_task.await.unwrap();
        assert_eq!(recv_evt, sent_evt);
    }
}
