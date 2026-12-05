//! Mode B shared-memory publisher (`Local\VellumSharedStateV1`) and
//! Named Pipe (`\\.\pipe\vellum-control`) server for `--ui` Companion clients.

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::io::split;
use tokio::net::windows::named_pipe::ServerOptions;
use tokio::sync::{broadcast, mpsc};
use crate::overlay::window::SharedOverlayState;
use vellum_core::control_ipc::{
    read_frame, write_frame, ControlCommand, ControlEvent, CONTROL_PIPE_NAME,
};
use vellum_core::settings::VellumSettings;
use vellum_core::types::{OverlaySnapshot, RenderMode};
use vellum_ipc::{SharedStateWriter, VellumSharedPayload, MAX_ACTIVE_WORDS};

/// Publishes live overlay state into `vellum_ipc::SharedStateWriter` when
/// Mode B (`RenderMode::DllHook`) is active.
pub struct SharedMemoryPublisher {
    writer: Option<SharedStateWriter>,
}

impl SharedMemoryPublisher {
    pub fn new() -> Self {
        Self { writer: None }
    }

    pub fn publish(&mut self, state: &SharedOverlayState) {
        let snap = &state.snapshot;
        let active_words = &state.active_words;
        if snap.render_mode != RenderMode::DllHook {
            return;
        }
        if self.writer.is_none() {
            match SharedStateWriter::create_default() {
                Ok(w) => self.writer = Some(w),
                Err(_) => return,
            }
        }
        let Some(writer) = &self.writer else {
            return;
        };

        let heartbeat_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let mut payload = VellumSharedPayload {
            heartbeat_ms,
            position_ms: snap.position_ms,
            playing: u8::from(snap.playing),
            layout_mode: snap.layout_mode.as_u8(),
            overlay_visible: u8::from(snap.overlay_visible && !snap.paused_by_user),
            interlude_active: u8::from(snap.interlude_active),
            overall_opacity: snap.overall_opacity,
            interlude_progress: snap.interlude_progress,
            active_word_count: active_words.len().min(MAX_ACTIVE_WORDS) as u32,
            enable_word_scale: u8::from(state.enable_word_scale),
            enable_word_borders: u8::from(state.enable_word_borders),
            enable_card_border: u8::from(state.enable_card_border),
            invert_backdrop: u8::from(state.invert_backdrop),
            word_scale_factor: state.word_scale_factor.clamp(1.0, 1.6),
            palette_rgba: snap.palette.stops,
            ..Default::default()
        };

        if let Some(s) = snap.prev_line.as_deref() {
            payload.prev.set_str(s);
        }
        if let Some(s) = snap.active_line.as_deref() {
            payload.active.set_str(s);
        }
        if let Some(s) = snap.romanized_line.as_deref() {
            payload.romanized.set_str(s);
        }
        if let Some(s) = snap.next_line_1.as_deref() {
            payload.next1.set_str(s);
        }
        if let Some(s) = snap.next_line_2.as_deref() {
            payload.next2.set_str(s);
        }
        for (i, w) in active_words.iter().take(MAX_ACTIVE_WORDS).enumerate() {
            payload.active_words[i] = *w;
        }

        writer.write(&payload);
    }
}

/// Shared daemon state snapshot + settings accessed by newly connected pipe clients.
pub struct PipeServerState {
    pub snapshot: OverlaySnapshot,
    pub settings: VellumSettings,
}

/// Runs the `\\.\pipe\vellum-control` Named Pipe server, accepting concurrent
/// `--ui` clients, forwarding `ControlCommand`s to `cmd_tx`, and broadcasting
/// `ControlEvent`s from `event_tx`.
pub async fn run_control_pipe_server(
    state: Arc<Mutex<PipeServerState>>,
    cmd_tx: mpsc::UnboundedSender<ControlCommand>,
    event_tx: broadcast::Sender<ControlEvent>,
) {
    let mut first_instance = true;
    loop {
        let mut opts = ServerOptions::new();
        opts.first_pipe_instance(first_instance);
        first_instance = false;

        let server = match opts.create(CONTROL_PIPE_NAME) {
            Ok(s) => s,
            Err(_) => {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                continue;
            }
        };

        if server.connect().await.is_err() {
            continue;
        }

        let state_clone = Arc::clone(&state);
        let cmd_tx_clone = cmd_tx.clone();
        let mut event_rx = event_tx.subscribe();

        tokio::spawn(async move {
            let (mut reader, mut writer) = split(server);

            // Send initial state snapshot & settings upon connection
            let (init_snap, init_settings) = {
                let guard = state_clone.lock().unwrap_or_else(|e| e.into_inner());
                (guard.snapshot.clone(), guard.settings.clone())
            };
            let _ = write_frame(&mut writer, &ControlEvent::StateSnapshot(Box::new(init_snap))).await;
            let _ = write_frame(&mut writer, &ControlEvent::SettingsUpdated(init_settings)).await;

            // Dedicated reader & writer tasks so `read_frame` is never cancelled mid-frame
            // by `tokio::select!` when `event_rx` fires.
            let reader_task = tokio::spawn(async move {
                while let Ok(Some(cmd)) = read_frame::<_, ControlCommand>(&mut reader).await {
                    let _ = cmd_tx_clone.send(cmd);
                }
            });

            let writer_task = tokio::spawn(async move {
                loop {
                    match event_rx.recv().await {
                        Ok(evt) => {
                            if write_frame(&mut writer, &evt).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            tokio::select! {
                _ = reader_task => {}
                _ = writer_task => {}
            }
        });
    }
}
