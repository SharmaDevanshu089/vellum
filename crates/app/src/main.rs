//! Vellum dual-phase entry point:
//! - Default (no `--daemon` / no `--ui`): checks `Local\VellumDaemonMutex`,
//!   spawns detached `vellum.exe --daemon` if needed, waits for
//!   `\\.\pipe\vellum-control`, and transitions into `--ui` (`settings_ui::run_ui`).
//! - `--daemon`: pure native GPU overlay + tray + hotkeys + Named Pipe server
//!   (never initializes Tauri/WebView2).
//! - `--ui`: Tauri v2 Companion UI (`settings_ui::run_ui`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ipc_pub;
mod overlay;
mod settings_ui;

use std::os::windows::process::CommandExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::net::windows::named_pipe::ClientOptions;
use tokio::sync::{broadcast, mpsc};
use vellum_core::control_ipc::{ControlCommand, ControlEvent, CONTROL_PIPE_NAME};
use vellum_core::settings::{MonitorBounds, VellumSettings};
use vellum_core::types::{AttentionReason, LayoutMode, OverlaySnapshot, RenderMode};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, PostMessageW, SetForegroundWindow, ShowWindow, SW_RESTORE, WM_QUIT,
};

use ipc_pub::{run_control_pipe_server, PipeServerState, SharedMemoryPublisher};
use overlay::window::{
    is_competitive_fullscreen_active, run_overlay_loop, OverlayUiEvent, OverlayWakeup,
    SharedOverlayState,
};

const DAEMON_MUTEX_NAME: PCWSTR = w!("Local\\VellumDaemonMutex");
const UI_MUTEX_NAME: PCWSTR = w!("Local\\VellumUiMutex");
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

struct MutexGuardHandle(HANDLE);

impl Drop for MutexGuardHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn try_acquire_mutex(name: PCWSTR) -> Option<MutexGuardHandle> {
    unsafe {
        let handle = CreateMutexW(None, true, name).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            None
        } else {
            Some(MutexGuardHandle(handle))
        }
    }
}

fn is_mutex_held(name: PCWSTR) -> bool {
    unsafe {
        if let Ok(handle) = CreateMutexW(None, false, name) {
            let held = GetLastError() == ERROR_ALREADY_EXISTS;
            let _ = CloseHandle(handle);
            held
        } else {
            false
        }
    }
}

fn focus_existing_ui_window() -> bool {
    unsafe {
        if let Ok(hwnd) = FindWindowW(None, w!("Vellum")) {
            if !hwnd.0.is_null() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
                return true;
            }
        }
    }
    false
}

fn spawn_detached_self(args: &[&str]) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe)
            .args(args)
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn();
    }
}

fn wait_for_control_pipe(timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if ClientOptions::new().open(CONTROL_PIPE_NAME).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn parse_flag_value(args: &[String], prefix: &str) -> Option<String> {
    args.iter().find_map(|a| a.strip_prefix(prefix).map(|s| s.to_string()))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let is_daemon = args.iter().any(|a| a == "--daemon");
    let is_ui = args.iter().any(|a| a == "--ui");
    let route = parse_flag_value(&args, "--route=");
    let reason = parse_flag_value(&args, "--reason=");

    if is_daemon {
        run_daemon();
        return;
    }

    if is_ui {
        run_ui_phase(route, reason);
        return;
    }

    // Default launcher phase: ensure daemon is running, then open/focus UI.
    if !is_mutex_held(DAEMON_MUTEX_NAME) {
        spawn_detached_self(&["--daemon"]);
        wait_for_control_pipe(Duration::from_secs(3));
    }
    run_ui_phase(route, reason);
}

fn run_ui_phase(route: Option<String>, reason: Option<String>) {
    let Some(_ui_guard) = try_acquire_mutex(UI_MUTEX_NAME) else {
        let _ = focus_existing_ui_window();
        return;
    };
    let code = settings_ui::run_ui(route, reason);
    if code != 0 {
        std::process::exit(code);
    }
}

fn attention_tag(reason: &AttentionReason) -> &'static str {
    match reason {
        AttentionReason::SpotifyAuthRequired => "spotify_auth_required",
        AttentionReason::SpotifyTokenExpired => "spotify_token_expired",
        AttentionReason::LyricsNotFound => "lyrics_not_found",
        AttentionReason::HookInjectionFailed { .. } => "hook_injection_failed",
        AttentionReason::GameAllowlistPrompt { .. } => "game_allowlist_prompt",
    }
}

fn notify_attention(
    reason: &AttentionReason,
    shared: &Arc<Mutex<SharedOverlayState>>,
    wakeup: &OverlayWakeup,
    event_tx: &broadcast::Sender<ControlEvent>,
) {
    let _ = event_tx.send(ControlEvent::AttentionRequired(reason.clone()));
    if is_competitive_fullscreen_active() {
        let (title, body) = match reason {
            AttentionReason::SpotifyAuthRequired | AttentionReason::SpotifyTokenExpired => (
                "Vellum — Spotify Needs Attention",
                "Click to reconnect your Spotify account in Vellum Companion.",
            ),
            AttentionReason::HookInjectionFailed { process_name, .. } => (
                "Vellum — In-Game Hook Failed",
                if process_name.is_empty() {
                    "Click to inspect DLL hook status."
                } else {
                    "Click to inspect hook fallback in Vellum Companion."
                },
            ),
            _ => (
                "Vellum — Action Needed",
                "Click to open Vellum Companion.",
            ),
        };
        {
            let mut guard = shared.lock().unwrap();
            guard.pending_balloon = Some((title.to_string(), body.to_string()));
        }
        wakeup.show_balloon();
    } else {
        let tag = format!("--reason={}", attention_tag(reason));
        spawn_detached_self(&["--ui", &tag]);
    }
}

fn run_daemon() {
    let Some(_daemon_guard) = try_acquire_mutex(DAEMON_MUTEX_NAME) else {
        return;
    };

    let settings = VellumSettings::load_default().unwrap_or_default();
    let initial_bounds = settings
        .monitor_bounds
        .get("primary")
        .cloned()
        .unwrap_or_else(MonitorBounds::default);

    let initial_snapshot = OverlaySnapshot {
        playing: false,
        paused_by_user: false,
        overlay_visible: true,
        unlocked: false,
        position_ms: 0,
        lyric_offset_ms: settings.lyric_offset_ms,
        overall_opacity: settings.overall_opacity,
        source: settings.playback_source,
        render_mode: settings.render_mode,
        layout_mode: settings.layout_mode,
        ..Default::default()
    };

    let shared_overlay = Arc::new(Mutex::new(SharedOverlayState {
        snapshot: initial_snapshot.clone(),
        active_words: Vec::new(),
        show_interlude_dots: settings.show_interlude_dots,
        enable_word_karaoke: settings.enable_word_karaoke,
        enable_romanization: settings.enable_romanization,
        pending_balloon: None,
    }));

    let pipe_state = Arc::new(Mutex::new(PipeServerState {
        snapshot: initial_snapshot,
        settings: settings.clone(),
    }));

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<ControlCommand>();
    let (ui_evt_tx, mut ui_evt_rx) = mpsc::unbounded_channel::<OverlayUiEvent>();
    let (event_tx, _) = broadcast::channel::<ControlEvent>(64);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<OverlayWakeup>();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    // Start Named Pipe server
    rt.spawn(run_control_pipe_server(
        Arc::clone(&pipe_state),
        cmd_tx.clone(),
        event_tx.clone(),
    ));

    // Auto-spawn onboarding UI if onboarding is incomplete
    if !settings.onboarding_complete && !is_competitive_fullscreen_active() {
        spawn_detached_self(&["--ui", "--route=onboarding"]);
    }

    // Spawn coordinator task that processes ControlCommand & OverlayUiEvent
    let shared_clone = Arc::clone(&shared_overlay);
    let pipe_clone = Arc::clone(&pipe_state);
    let event_tx_clone = event_tx.clone();
    rt.spawn(async move {
        let Ok(wakeup) = ready_rx.recv() else {
            return;
        };
        let mut shm_pub = SharedMemoryPublisher::new();
        let mut current_settings = settings;

        loop {
            tokio::select! {
                Some(cmd) = cmd_rx.recv() => {
                    let should_quit = handle_control_command(
                        cmd,
                        &mut current_settings,
                        &shared_clone,
                        &pipe_clone,
                        &event_tx_clone,
                        &wakeup,
                        &mut shm_pub,
                    );
                    if should_quit {
                        unsafe {
                            let _ = PostMessageW(None, WM_QUIT, Default::default(), Default::default());
                        }
                        break;
                    }
                }
                Some(evt) = ui_evt_rx.recv() => {
                    match evt {
                        OverlayUiEvent::Command(cmd) => {
                            let should_quit = handle_control_command(
                                cmd,
                                &mut current_settings,
                                &shared_clone,
                                &pipe_clone,
                                &event_tx_clone,
                                &wakeup,
                                &mut shm_pub,
                            );
                            if should_quit {
                                break;
                            }
                        }
                        OverlayUiEvent::OpenCompanion { route, reason } => {
                            if !focus_existing_ui_window() {
                                let mut spawn_args = vec!["--ui".to_string()];
                                if let Some(r) = route {
                                    spawn_args.push(format!("--route={r}"));
                                }
                                if let Some(rs) = reason {
                                    spawn_args.push(format!("--reason={rs}"));
                                }
                                let refs: Vec<&str> = spawn_args.iter().map(|s| s.as_str()).collect();
                                spawn_detached_self(&refs);
                            }
                        }
                        OverlayUiEvent::ToggleLayout => {
                            current_settings.layout_mode = match current_settings.layout_mode {
                                LayoutMode::FrostedMeshCard => LayoutMode::BorderlessHud,
                                LayoutMode::BorderlessHud => LayoutMode::FrostedMeshCard,
                            };
                            let _ = handle_control_command(
                                ControlCommand::ApplySettings(current_settings.clone()),
                                &mut current_settings,
                                &shared_clone,
                                &pipe_clone,
                                &event_tx_clone,
                                &wakeup,
                                &mut shm_pub,
                            );
                        }
                        OverlayUiEvent::ToggleRenderMode => {
                            current_settings.render_mode = match current_settings.render_mode {
                                RenderMode::Compositor => RenderMode::DllHook,
                                RenderMode::DllHook => RenderMode::Compositor,
                            };
                            let _ = handle_control_command(
                                ControlCommand::ApplySettings(current_settings.clone()),
                                &mut current_settings,
                                &shared_clone,
                                &pipe_clone,
                                &event_tx_clone,
                                &wakeup,
                                &mut shm_pub,
                            );
                        }
                        OverlayUiEvent::SetOpacity(pct) => {
                            current_settings.overall_opacity = (pct as f32 / 100.0).clamp(0.2, 1.0);
                            let _ = handle_control_command(
                                ControlCommand::ApplySettings(current_settings.clone()),
                                &mut current_settings,
                                &shared_clone,
                                &pipe_clone,
                                &event_tx_clone,
                                &wakeup,
                                &mut shm_pub,
                            );
                        }
                        OverlayUiEvent::CycleOpacity => {
                            current_settings.overall_opacity = if current_settings.overall_opacity > 0.9 {
                                0.80
                            } else if current_settings.overall_opacity > 0.72 {
                                0.65
                            } else {
                                0.95
                            };
                            let _ = handle_control_command(
                                ControlCommand::ApplySettings(current_settings.clone()),
                                &mut current_settings,
                                &shared_clone,
                                &pipe_clone,
                                &event_tx_clone,
                                &wakeup,
                                &mut shm_pub,
                            );
                        }
                        OverlayUiEvent::ToggleRomanization => {
                            current_settings.enable_romanization = !current_settings.enable_romanization;
                            let _ = handle_control_command(
                                ControlCommand::ApplySettings(current_settings.clone()),
                                &mut current_settings,
                                &shared_clone,
                                &pipe_clone,
                                &event_tx_clone,
                                &wakeup,
                                &mut shm_pub,
                            );
                        }
                        OverlayUiEvent::BoundsChanged(bounds) => {
                            current_settings.monitor_bounds.insert(bounds.monitor_id.clone(), bounds);
                            let _ = current_settings.save_default();
                            let _ = event_tx_clone.send(ControlEvent::SettingsUpdated(current_settings.clone()));
                        }
                        OverlayUiEvent::QuitDaemon => {
                            let _ = notify_attention; // keep helper referenced cleanly
                            break;
                        }
                    }
                }
            }
        }
    });

    // Run native Win32 + DirectComposition overlay loop on main thread
    let _ = run_overlay_loop(initial_bounds, shared_overlay, ui_evt_tx, ready_tx);
}

fn handle_control_command(
    cmd: ControlCommand,
    settings: &mut VellumSettings,
    shared: &Arc<Mutex<SharedOverlayState>>,
    pipe_state: &Arc<Mutex<PipeServerState>>,
    event_tx: &broadcast::Sender<ControlEvent>,
    wakeup: &OverlayWakeup,
    shm_pub: &mut SharedMemoryPublisher,
) -> bool {
    let mut broadcast_settings = false;
    let mut quit = false;

    {
        let mut guard = shared.lock().unwrap();
        match cmd {
            ControlCommand::ApplySettings(new_settings) => {
                *settings = new_settings;
                let _ = settings.save_default();
                guard.snapshot.layout_mode = settings.layout_mode;
                guard.snapshot.render_mode = settings.render_mode;
                guard.snapshot.overall_opacity = settings.overall_opacity;
                guard.snapshot.lyric_offset_ms = settings.lyric_offset_ms;
                guard.snapshot.source = settings.playback_source;
                guard.show_interlude_dots = settings.show_interlude_dots;
                guard.enable_word_karaoke = settings.enable_word_karaoke;
                guard.enable_romanization = settings.enable_romanization;
                broadcast_settings = true;
            }
            ControlCommand::AdjustOffset { delta_ms } => {
                settings.lyric_offset_ms += delta_ms;
                guard.snapshot.lyric_offset_ms = settings.lyric_offset_ms;
                let _ = settings.save_default();
                broadcast_settings = true;
            }
            ControlCommand::SetOffset { offset_ms } => {
                settings.lyric_offset_ms = offset_ms;
                guard.snapshot.lyric_offset_ms = offset_ms;
                let _ = settings.save_default();
                broadcast_settings = true;
            }
            ControlCommand::SwitchSource(src) => {
                settings.playback_source = src;
                guard.snapshot.source = src;
                let _ = settings.save_default();
                broadcast_settings = true;
            }
            ControlCommand::ToggleUnlock => {
                guard.snapshot.unlocked = !guard.snapshot.unlocked;
            }
            ControlCommand::SetUnlocked(unlocked) => {
                guard.snapshot.unlocked = unlocked;
            }
            ControlCommand::TogglePause => {
                guard.snapshot.paused_by_user = !guard.snapshot.paused_by_user;
            }
            ControlCommand::AddAllowlistEntry(entry) => {
                settings
                    .allowlist
                    .retain(|e| !e.process_name.eq_ignore_ascii_case(&entry.process_name));
                settings.allowlist.push(entry);
                let _ = settings.save_default();
                broadcast_settings = true;
            }
            ControlCommand::RemoveAllowlistEntry { process_name } => {
                settings
                    .allowlist
                    .retain(|e| !e.process_name.eq_ignore_ascii_case(&process_name));
                let _ = settings.save_default();
                broadcast_settings = true;
            }
            ControlCommand::CompleteOnboarding => {
                settings.onboarding_complete = true;
                let _ = settings.save_default();
                broadcast_settings = true;
            }
            ControlCommand::RequestState => {
                broadcast_settings = true;
            }
            ControlCommand::ShutdownDaemon => {
                quit = true;
            }
            ControlCommand::StartSpotifyPkce
            | ControlCommand::DisconnectSpotify => {}
            ControlCommand::InjectHook { .. } | ControlCommand::EjectHook { .. } => {
                let _ = vellum_overlay_hook::default_hook_dll_path();
            }
        }

        shm_pub.publish(&guard.snapshot, &guard.active_words);
        let snap_clone = guard.snapshot.clone();
        drop(guard);

        {
            let mut pguard = pipe_state.lock().unwrap();
            pguard.snapshot = snap_clone.clone();
            pguard.settings = settings.clone();
        }
        let _ = event_tx.send(ControlEvent::StateSnapshot(Box::new(snap_clone)));
        if broadcast_settings {
            let _ = event_tx.send(ControlEvent::SettingsUpdated(settings.clone()));
        }
    }

    wakeup.wake();
    quit
}

#[cfg(test)]
mod tests {
    use super::overlay::gpu::compile_liquid_mesh_shaders;
    use super::overlay::typography::{
        compute_auto_fade, depth_falloff, interlude_dot_states, utf8_range_to_utf16,
        CriticallyDampedSpring,
    };

    #[test]
    fn spring_integrator_converges_without_overshoot() {
        let mut spring = CriticallyDampedSpring::new(0.0, 18.0);
        spring.set_target(100.0);
        let mut max_val = 0.0_f32;
        for _ in 0..120 {
            spring.step(1.0 / 60.0);
            max_val = max_val.max(spring.value);
        }
        assert!(
            (spring.value - 100.0).abs() < 0.01,
            "spring should converge to 100.0, got {}",
            spring.value
        );
        assert!(
            max_val <= 100.05,
            "critically damped spring should not overshoot: max={max_val}"
        );
    }

    #[test]
    fn interlude_dot_math_stays_bounded_and_progresses() {
        let early = interlude_dot_states(0.1, 0.5);
        let late = interlude_dot_states(0.95, 0.5);
        for (op, sc) in early.iter().chain(late.iter()) {
            assert!((0.0..=1.0).contains(op), "opacity out of bounds: {op}");
            assert!(*sc >= 0.8 && *sc <= 1.25, "scale out of bounds: {sc}");
        }
        assert!(late[2].0 > early[2].0, "third dot should brighten near end");
    }

    #[test]
    fn depth_falloff_and_auto_fade_behavior() {
        assert_eq!(depth_falloff(0), (0.0, 1.0));
        assert_eq!(depth_falloff(1), (0.75, 0.55));
        assert!(depth_falloff(-1).1 < depth_falloff(1).1);
        assert_eq!(depth_falloff(2), (2.0, 0.28));
        assert_eq!(depth_falloff(3), (3.5, 0.12));

        let faded = compute_auto_fade(3500, 0.5, 1.0);
        assert!(faded < 1.0);
        let restored = compute_auto_fade(0, 0.5, 0.0);
        assert!(restored > 0.0);
    }

    #[test]
    fn utf8_to_utf16_handles_multibyte_lyrics() {
        let s = "君の名は🎵Test";
        let (pos, len) = utf8_range_to_utf16(s, "君の名は🎵".len(), 4).expect("valid range");
        assert_eq!(pos, 6); // 4 BMP chars (4) + 1 surrogate pair (2)
        assert_eq!(len, 4);
    }

    #[test]
    fn liquid_mesh_hlsl_compiles_with_d3dcompile() {
        let (vs, ps) = compile_liquid_mesh_shaders().expect("HLSL should compile");
        assert!(!vs.is_empty(), "vertex shader DXBC must be non-empty");
        assert!(!ps.is_empty(), "pixel shader DXBC must be non-empty");
    }
}
