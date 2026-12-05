//! Tauri v2 Companion UI (`--ui` process) communicating with the Vellum daemon
//! over the `\\.\pipe\vellum-control` Named Pipe.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tokio::io::split;
use tokio::net::windows::named_pipe::ClientOptions;
use tokio::sync::{mpsc, Mutex, RwLock};
use vellum_core::control_ipc::{
    read_frame, write_frame, ControlCommand, ControlEvent, CONTROL_PIPE_NAME,
};
use vellum_core::settings::VellumSettings;
use vellum_core::types::OverlaySnapshot;

#[derive(Clone, Debug, Serialize)]
pub struct LaunchContext {
    pub route: Option<String>,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct UiInitialState {
    pub snapshot: Option<OverlaySnapshot>,
    pub settings: VellumSettings,
    pub connected: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct HookStatusPayload {
    pub active: bool,
    pub pid: Option<u32>,
    pub process_name: Option<String>,
    pub message: Option<String>,
}

struct UiSharedState {
    launch: LaunchContext,
    connected: RwLock<bool>,
    snapshot: RwLock<Option<OverlaySnapshot>>,
    settings: RwLock<VellumSettings>,
    cmd_tx: Mutex<Option<mpsc::UnboundedSender<ControlCommand>>>,
}

impl UiSharedState {
    fn new(route: Option<String>, reason: Option<String>) -> Self {
        let initial_settings = VellumSettings::load_default().unwrap_or_default();
        Self {
            launch: LaunchContext { route, reason },
            connected: RwLock::new(false),
            snapshot: RwLock::new(None),
            settings: RwLock::new(initial_settings),
            cmd_tx: Mutex::new(None),
        }
    }

    async fn enqueue(&self, cmd: ControlCommand) -> Result<(), String> {
        let guard = self.cmd_tx.lock().await;
        if let Some(tx) = guard.as_ref() {
            tx.send(cmd)
                .map_err(|_| "Daemon control channel is closed".to_string())
        } else {
            Err("Not connected to Vellum daemon yet".to_string())
        }
    }
}

#[tauri::command]
async fn get_launch_context(state: State<'_, Arc<UiSharedState>>) -> Result<LaunchContext, String> {
    Ok(state.launch.clone())
}

#[tauri::command]
async fn get_state(state: State<'_, Arc<UiSharedState>>) -> Result<UiInitialState, String> {
    let snapshot = state.snapshot.read().await.clone();
    let settings = state.settings.read().await.clone();
    let connected = *state.connected.read().await;
    Ok(UiInitialState {
        snapshot,
        settings,
        connected,
    })
}

#[tauri::command]
async fn send_command(
    command: ControlCommand,
    state: State<'_, Arc<UiSharedState>>,
) -> Result<(), String> {
    if let ControlCommand::ApplySettings(ref updated) = command {
        *state.settings.write().await = updated.clone();
    }
    state.enqueue(command).await
}

#[tauri::command]
async fn close_to_overlay() -> Result<(), String> {
    std::process::exit(0);
}

#[tauri::command]
async fn quit_vellum_completely(state: State<'_, Arc<UiSharedState>>) -> Result<(), String> {
    let _ = state.enqueue(ControlCommand::ShutdownDaemon).await;
    // Give the pipe writer a brief moment to flush ShutdownDaemon before tearing down --ui.
    tokio::time::sleep(Duration::from_millis(120)).await;
    std::process::exit(0);
}

async fn pipe_client_loop(app: AppHandle, state: Arc<UiSharedState>) {
    let mut backoff = Duration::from_millis(250);

    loop {
        match ClientOptions::new().open(CONTROL_PIPE_NAME) {
            Ok(client) => {
                backoff = Duration::from_millis(250);
                *state.connected.write().await = true;
                let _ = app.emit("vellum://daemon-connection", true);

                let (tx, mut rx) = mpsc::unbounded_channel::<ControlCommand>();
                {
                    let mut guard = state.cmd_tx.lock().await;
                    *guard = Some(tx.clone());
                }
                let _ = tx.send(ControlCommand::RequestState);

                let (mut reader, mut writer) = split(client);
                let app_reader = app.clone();
                let state_reader = Arc::clone(&state);

                // Dedicated reader & writer tasks so `read_frame` is never cancelled
                // mid-frame when outgoing commands are sent.
                let writer_task = tokio::spawn(async move {
                    while let Some(cmd) = rx.recv().await {
                        if write_frame(&mut writer, &cmd).await.is_err() {
                            break;
                        }
                    }
                });

                let reader_task = tokio::spawn(async move {
                    while let Ok(Some(evt)) = read_frame::<_, ControlEvent>(&mut reader).await {
                        handle_daemon_event(&app_reader, &state_reader, evt).await;
                    }
                });

                tokio::select! {
                    _ = writer_task => {}
                    _ = reader_task => {}
                }

                {
                    let mut guard = state.cmd_tx.lock().await;
                    *guard = None;
                }
                *state.connected.write().await = false;
                let _ = app.emit("vellum://daemon-connection", false);
            }
            Err(_) => {
                *state.connected.write().await = false;
                let _ = app.emit("vellum://daemon-connection", false);
            }
        }

        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(2));
    }
}

async fn handle_daemon_event(app: &AppHandle, state: &Arc<UiSharedState>, evt: ControlEvent) {
    match evt {
        ControlEvent::StateSnapshot(snapshot) => {
            let snap = *snapshot;
            *state.snapshot.write().await = Some(snap.clone());
            let _ = app.emit("vellum://state-snapshot", snap);
        }
        ControlEvent::SettingsUpdated(settings) => {
            *state.settings.write().await = settings.clone();
            let _ = app.emit("vellum://settings-updated", settings);
        }
        ControlEvent::AttentionRequired(reason) => {
            let _ = app.emit("vellum://attention-required", reason);
        }
        ControlEvent::HookStatus {
            active,
            pid,
            process_name,
            message,
        } => {
            let _ = app.emit(
                "vellum://hook-status",
                HookStatusPayload {
                    active,
                    pid,
                    process_name,
                    message,
                },
            );
        }
        ControlEvent::SpotifyPkceAuthUrl { url } => {
            let _ = app.emit("vellum://spotify-auth-url", url);
        }
        ControlEvent::Error { message } => {
            let _ = app.emit("vellum://daemon-error", message);
        }
    }
}

/// Runs the Tauri v2 Companion UI process (`vellum.exe --ui`).
///
/// Closing the window exits the `--ui` process immediately so WebView2 memory
/// is completely reclaimed while `--daemon` continues rendering the overlay.
pub fn run_ui(route: Option<String>, reason: Option<String>) -> i32 {
    let shared = Arc::new(UiSharedState::new(route, reason));
    let shared_for_setup = Arc::clone(&shared);

    let builder = tauri::Builder::default()
        .manage(shared)
        .invoke_handler(tauri::generate_handler![
            get_launch_context,
            get_state,
            send_command,
            close_to_overlay,
            quit_vellum_completely,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            let state_clone = Arc::clone(&shared_for_setup);
            tauri::async_runtime::spawn(async move {
                pipe_client_loop(handle, state_clone).await;
            });

            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_focus();
            }
            Ok(())
        })
        .on_window_event(|_window, event| {
            if let WindowEvent::CloseRequested { .. } = event {
                std::process::exit(0);
            }
        });

    match builder.run(tauri::generate_context!()) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("vellum --ui failed: {err}");
            1
        }
    }
}
