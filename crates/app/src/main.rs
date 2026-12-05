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
use vellum_core::lyrics::cache::{CachedLyrics, LyricsCache};
use vellum_core::lyrics::lrclib::{LrclibClient, LrclibFetchResult};
use vellum_core::lyrics::netease::NeteaseClient;
use vellum_core::lyrics::spotify_lyrics::{clear_sp_dc, save_sp_dc, SpotifyLyricsClient};
use vellum_core::lyrics::word_timing::generate_word_timings;
use vellum_core::lyrics::{active_line_index, fetch_lyrics_with_providers, track_key};
use vellum_core::palette::extract_palette_from_bytes;
use vellum_core::playback::gsmtc::GsmtcWorker;
use vellum_core::playback::spotify::{
    await_loopback_callback, build_authorize_url, generate_pkce, redirect_uri,
    KeyringCredentialStore, SpotifyClient,
};
use vellum_core::playback::{PlaybackCoordinator, PlaybackState};
use vellum_core::romanize::romanize_line;
use vellum_core::settings::{MonitorBounds, VellumSettings};
use vellum_core::types::{
    AttentionReason, LayoutMode, LyricsPayload, OverlaySnapshot, PaletteColors, PlaybackSource,
    RenderMode, SourceStatus,
};
use vellum_ipc::ActiveWord;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, RECT};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetForegroundWindow, GetSystemMetrics, GetWindowRect, GetWindowThreadProcessId,
    SetForegroundWindow, ShowWindow, SM_CXSCREEN, SM_CYSCREEN, SW_RESTORE,
};

use ipc_pub::{run_control_pipe_server, PipeServerState, SharedMemoryPublisher};
use vellum_overlay_hook::{
    default_hook_dll_path, inject_into_process, AllowlistPolicy, InjectedSession,
};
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

fn detect_focused_large_game() -> Option<(u32, String)> {
    const IGNORED_EXES: &[&str] = &[
        "vellum.exe",
        "explorer.exe",
        "dwm.exe",
        "applicationframehost.exe",
        "searchhost.exe",
        "shellexperiencehost.exe",
        "chrome.exe",
        "msedge.exe",
        "firefox.exe",
        "code.exe",
        "windowsterminal.exe",
        "powershell.exe",
        "cmd.exe",
    ];

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return None;
        }
        let screen_w = GetSystemMetrics(SM_CXSCREEN).max(1);
        let screen_h = GetSystemMetrics(SM_CYSCREEN).max(1);
        let win_w = rect.right - rect.left;
        let win_h = rect.bottom - rect.top;
        if win_w < (screen_w * 85) / 100 || win_h < (screen_h * 85) / 100 {
            return None;
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return None;
        }

        let proc_handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            proc_handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(proc_handle);
        if !ok || len == 0 {
            return None;
        }
        let full_path = String::from_utf16_lossy(&buf[..len as usize]);
        let exe_name = std::path::Path::new(&full_path)
            .file_name()?
            .to_string_lossy()
            .to_string();
        let lower = exe_name.to_ascii_lowercase();
        if IGNORED_EXES.contains(&lower.as_str()) {
            return None;
        }
        if vellum_overlay_hook::check_anticheat_blocklist(&exe_name).is_some() {
            return None;
        }
        Some((pid, exe_name))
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
    let _ = vellum_core::logging::init_logging("ui");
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
    let _ = vellum_core::logging::init_logging("daemon");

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
        enable_word_scale: settings.enable_word_scale,
        word_scale_factor: settings.word_scale_factor,
        enable_word_borders: settings.enable_word_borders,
        enable_card_border: settings.enable_card_border,
        enable_adaptive_colors: settings.enable_adaptive_colors,
        shadow_intensity: settings.shadow_intensity,
        enable_line_animations: settings.enable_line_animations,
        enable_depth_blur: settings.enable_depth_blur,
        enable_auto_fade: settings.enable_auto_fade,
        invert_backdrop: settings.invert_backdrop,
        enable_romanization: settings.enable_romanization,
        pending_bounds: None,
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

    let gsmtc_worker = GsmtcWorker::spawn(Duration::from_millis(250));
    let mut gsmtc_rx = gsmtc_worker.subscribe();
    let lyrics_cache = LyricsCache::open_default()
        .ok()
        .map(|c| Arc::new(Mutex::new(c)));
    let lrclib_client = Arc::new(LrclibClient::new());
    let netease_client = Arc::new(NeteaseClient::new());
    let spotify_lyrics_client = Arc::new(SpotifyLyricsClient::new());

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

    // Spawn coordinator task that drives GSMTC/Spotify playback, lyrics, palette,
    // ControlCommand, and OverlayUiEvent.
    let shared_clone = Arc::clone(&shared_overlay);
    let pipe_clone = Arc::clone(&pipe_state);
    let event_tx_clone = event_tx.clone();
    rt.spawn(async move {
        let Ok(wakeup) = ready_rx.recv() else {
            return;
        };
        let mut shm_pub = SharedMemoryPublisher::new();
        let mut current_settings = settings;
        let mut coordinator = PlaybackCoordinator::new(current_settings.playback_source);
        coordinator.apply_gsmtc_sample(gsmtc_rx.borrow_and_update().clone());

        let mut spotify_client = SpotifyClient::new(
            current_settings
                .spotify_client_id
                .clone()
                .unwrap_or_default(),
        );
        let cred_store = KeyringCredentialStore;

        let (lyrics_tx, mut lyrics_rx) =
            mpsc::unbounded_channel::<(String, LrclibFetchResult)>();
        let (pkce_tx, mut pkce_rx) = mpsc::unbounded_channel::<Result<(), String>>();

        let mut current_track_key: Option<String> = None;
        let mut current_lyrics: Option<LyricsPayload> = None;
        let mut current_palette = PaletteColors::default();
        let mut has_art_palette = false;
        let mut last_attention: Option<AttentionReason> = None;
        let mut spotify_next_poll = tokio::time::Instant::now();
        let mut frame_tick = tokio::time::interval(Duration::from_millis(16));
        frame_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut hook_tick = tokio::time::interval(Duration::from_millis(1500));
        hook_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut active_hook: Option<vellum_overlay_hook::InjectedSession> = None;
        let mut last_ui_broadcast = Instant::now();
        let mut settings_dirty = false;
        let mut save_deadline = tokio::time::Instant::now() + Duration::from_secs(3600);
        let mut last_summary: (Option<String>, Option<String>, bool, SourceStatus) =
            (None, None, false, SourceStatus::Connecting);

        loop {
            tokio::select! {
                Ok(()) = gsmtc_rx.changed() => {
                    let sample = gsmtc_rx.borrow_and_update().clone();
                    coordinator.apply_gsmtc_sample(sample);
                }
                _ = tokio::time::sleep_until(spotify_next_poll), if current_settings.playback_source == PlaybackSource::SpotifyPkce => {
                    let delay = coordinator.poll_spotify(&mut spotify_client, &cred_store).await;
                    spotify_next_poll = tokio::time::Instant::now() + delay;
                }
                Some((key, result)) = lyrics_rx.recv() => {
                    if current_track_key.as_deref() == Some(key.as_str()) {
                        match result {
                            LrclibFetchResult::Found(mut payload) => {
                                tracing::info!(track = %key, lines = payload.lines.len(), synced = payload.synced, "lyrics loaded");
                                for line in &mut payload.lines {
                                    if line.romanized.is_none() {
                                        line.romanized = romanize_line(&line.text);
                                    }
                                }
                                current_lyrics = Some(payload);
                            }
                            LrclibFetchResult::NotFound => {
                                tracing::info!(track = %key, "lyrics not found");
                                current_lyrics = None;
                            }
                            LrclibFetchResult::TransientError(err) => {
                                tracing::warn!(track = %key, error = %err, "lyrics transient error");
                                current_lyrics = None;
                            }
                        }
                    }
                }
                _ = tokio::time::sleep_until(save_deadline), if settings_dirty => {
                    settings_dirty = false;
                    if let Err(err) = current_settings.save_default() {
                        tracing::warn!(error = %err, "failed to flush settings");
                    }
                }
                Some(pkce_res) = pkce_rx.recv() => {
                    if pkce_res.is_ok() {
                        current_settings.playback_source = PlaybackSource::SpotifyPkce;
                        let _ = current_settings.save_default();
                        coordinator.set_configured_source(PlaybackSource::SpotifyPkce);
                        spotify_next_poll = tokio::time::Instant::now();
                        let _ = event_tx_clone.send(ControlEvent::SettingsUpdated(current_settings.clone()));
                    }
                }
                Some(cmd) = cmd_rx.recv() => {
                    let (should_quit, dirty) = handle_control_command(
                        cmd,
                        &mut current_settings,
                        &mut coordinator,
                        &mut spotify_client,
                        &cred_store,
                        &pkce_tx,
                        &shared_clone,
                        &pipe_clone,
                        &event_tx_clone,
                        &wakeup,
                        &mut shm_pub,
                    );
                    if dirty {
                        settings_dirty = true;
                        save_deadline = tokio::time::Instant::now() + Duration::from_millis(350);
                    }
                    if should_quit {
                        if settings_dirty {
                            let _ = current_settings.save_default();
                        }
                        tracing::info!("daemon shutting down cleanly");
                        wakeup.quit();
                        break;
                    }
                }
                Some(evt) = ui_evt_rx.recv() => {
                    match evt {
                        OverlayUiEvent::Command(cmd) => {
                            let (should_quit, dirty) = handle_control_command(
                                cmd,
                                &mut current_settings,
                                &mut coordinator,
                                &mut spotify_client,
                                &cred_store,
                                &pkce_tx,
                                &shared_clone,
                                &pipe_clone,
                                &event_tx_clone,
                                &wakeup,
                                &mut shm_pub,
                            );
                            if dirty {
                                settings_dirty = true;
                                save_deadline = tokio::time::Instant::now() + Duration::from_millis(350);
                            }
                            if should_quit {
                                if settings_dirty {
                                    let _ = current_settings.save_default();
                                }
                                tracing::info!("daemon shutting down from overlay");
                                wakeup.quit();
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
                                &mut coordinator,
                                &mut spotify_client,
                                &cred_store,
                                &pkce_tx,
                                &shared_clone,
                                &pipe_clone,
                                &event_tx_clone,
                                &wakeup,
                                &mut shm_pub,
                            );
                        }
                        OverlayUiEvent::CycleSize => {
                            let mut bounds = current_settings
                                .monitor_bounds
                                .get("primary")
                                .cloned()
                                .unwrap_or_default();
                            let (nw, nh) = if bounds.width < 510 {
                                (560, 260)
                            } else if bounds.width < 660 {
                                (720, 340)
                            } else {
                                (460, 210)
                            };
                            bounds.width = nw;
                            bounds.height = nh;
                            current_settings
                                .monitor_bounds
                                .insert(bounds.monitor_id.clone(), bounds);
                            let _ = handle_control_command(
                                ControlCommand::ApplySettings(current_settings.clone()),
                                &mut current_settings,
                                &mut coordinator,
                                &mut spotify_client,
                                &cred_store,
                                &pkce_tx,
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
                                &mut coordinator,
                                &mut spotify_client,
                                &cred_store,
                                &pkce_tx,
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
                                &mut coordinator,
                                &mut spotify_client,
                                &cred_store,
                                &pkce_tx,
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
                                &mut coordinator,
                                &mut spotify_client,
                                &cred_store,
                                &pkce_tx,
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
                                &mut coordinator,
                                &mut spotify_client,
                                &cred_store,
                                &pkce_tx,
                                &shared_clone,
                                &pipe_clone,
                                &event_tx_clone,
                                &wakeup,
                                &mut shm_pub,
                            );
                        }
                        OverlayUiEvent::BoundsChanged(bounds) => {
                            current_settings.monitor_bounds.insert(bounds.monitor_id.clone(), bounds);
                            settings_dirty = true;
                            save_deadline = tokio::time::Instant::now() + Duration::from_millis(350);
                            {
                                let mut pguard = pipe_clone.lock().unwrap_or_else(|e| e.into_inner());
                                pguard.settings = current_settings.clone();
                            }
                            let _ = event_tx_clone.send(ControlEvent::SettingsUpdated(current_settings.clone()));
                        }
                        OverlayUiEvent::QuitDaemon => {
                            if settings_dirty {
                                let _ = current_settings.save_default();
                            }
                            tracing::info!("daemon quit requested from tray");
                            break;
                        }
                    }
                }
                _ = frame_tick.tick() => {
                    let pb = coordinator.snapshot();

                    // Detect track changes -> palette + async LRCLIB fetch
                    let new_key = pb.track.as_ref().map(track_key);
                    if new_key != current_track_key {
                        current_track_key = new_key.clone();
                        current_lyrics = None;
                        has_art_palette = false;
                        current_palette = PaletteColors::default();
                        if let Some(ref k) = new_key {
                            tracing::info!(track = %k, source = ?pb.active_source, "track changed");
                        }

                        if let Some(bytes) = pb.thumbnail_bytes.as_deref() {
                            current_palette = extract_palette_from_bytes(bytes);
                            has_art_palette = true;
                        }

                        if let (Some(key), Some(track)) = (new_key, pb.track.clone()) {
                            let cache_opt = lyrics_cache.clone();
                            let client = Arc::clone(&lrclib_client);
                            let netease = Arc::clone(&netease_client);
                            let sp_lyrics = Arc::clone(&spotify_lyrics_client);
                            let use_word_providers = current_settings.enable_word_sync_providers;
                            let ltx = lyrics_tx.clone();
                            tokio::spawn(async move {
                                let cached_res = cache_opt.as_ref().and_then(|c| {
                                    let guard = c.lock().ok()?;
                                    match guard.get_lyrics(&key).ok()? {
                                        CachedLyrics::Hit(p) => Some(LrclibFetchResult::Found(p)),
                                        CachedLyrics::NegativeHit => Some(LrclibFetchResult::NotFound),
                                        CachedLyrics::Miss => None,
                                    }
                                });
                                let res = if let Some(hit) = cached_res {
                                    hit
                                } else {
                                    let fetched = fetch_lyrics_with_providers(
                                        &client,
                                        &netease,
                                        &sp_lyrics,
                                        &track,
                                        use_word_providers,
                                    )
                                    .await;
                                    if let Some(c) = &cache_opt {
                                        if let Ok(guard) = c.lock() {
                                            match &fetched {
                                                LrclibFetchResult::Found(p) => {
                                                    let _ = guard.put_lyrics(&key, p);
                                                }
                                                LrclibFetchResult::NotFound => {
                                                    let _ = guard.put_negative_hit(&key);
                                                }
                                                LrclibFetchResult::TransientError(_) => {}
                                            }
                                        }
                                    }
                                    fetched
                                };
                                let _ = ltx.send((key, res));
                            });
                        }
                    } else if !has_art_palette {
                        if let Some(bytes) = pb.thumbnail_bytes.as_deref() {
                            current_palette = extract_palette_from_bytes(bytes);
                            has_art_palette = true;
                        }
                    }

                    if pb.attention != last_attention {
                        last_attention = pb.attention.clone();
                        if let Some(reason) = &pb.attention {
                            notify_attention(reason, &shared_clone, &wakeup, &event_tx_clone);
                        }
                    }

                    let (snap_clone, active_words_changed) = apply_playback_to_overlay(
                        &pb,
                        current_lyrics.as_ref(),
                        &current_palette,
                        &current_settings,
                        &shared_clone,
                        &mut shm_pub,
                    );

                    {
                        let mut pguard = pipe_clone.lock().unwrap_or_else(|e| e.into_inner());
                        pguard.snapshot = snap_clone.clone();
                        pguard.settings = current_settings.clone();
                    }

                    let summary = (
                        snap_clone.track.as_ref().map(|t| t.title.clone()),
                        snap_clone.active_line.clone(),
                        snap_clone.playing,
                        snap_clone.source_status.clone(),
                    );
                    let major_change = summary != last_summary || active_words_changed;
                    if major_change || (pb.playing && last_ui_broadcast.elapsed() >= Duration::from_millis(200)) {
                        last_summary = summary;
                        last_ui_broadcast = Instant::now();
                        let _ = event_tx_clone.send(ControlEvent::StateSnapshot(Box::new(snap_clone)));
                    }
                    if pb.playing || major_change {
                        wakeup.wake();
                    }
                }
                _ = hook_tick.tick() => {
                    if let Some(session) = active_hook.as_ref() {
                        if session.poll_status() != vellum_overlay_hook::ProcessExitStatus::Running {
                            active_hook = None;
                            let _ = event_tx_clone.send(ControlEvent::HookStatus {
                                active: false,
                                pid: None,
                                process_name: None,
                                message: Some("Target game exited".to_string()),
                            });
                        }
                    }

                    if current_settings.render_mode == RenderMode::DllHook
                        && current_settings.auto_inject_focused_game
                        && active_hook.is_none()
                    {
                        if let Some((pid, exe_name)) = detect_focused_large_game() {
                            if let Some(dll_path) = vellum_overlay_hook::default_hook_dll_path() {
                                let policy = vellum_overlay_hook::AllowlistPolicy::new(
                                    true,
                                    [exe_name.as_str()],
                                );
                                match vellum_overlay_hook::inject_into_process(
                                    &exe_name,
                                    &dll_path,
                                    &policy,
                                ) {
                                    Ok(session) => {
                                        tracing::info!(pid, exe = %exe_name, "Mode B injected into focused game");
                                        let _ = event_tx_clone.send(ControlEvent::HookStatus {
                                            active: true,
                                            pid: Some(pid),
                                            process_name: Some(exe_name),
                                            message: Some("Injected into focused game".to_string()),
                                        });
                                        active_hook = Some(session);
                                    }
                                    Err(err) => {
                                        tracing::warn!(pid, exe = %exe_name, error = %err, "Mode B focused injection failed");
                                        let _ = event_tx_clone.send(ControlEvent::HookStatus {
                                            active: false,
                                            pid: Some(pid),
                                            process_name: Some(exe_name),
                                            message: Some(err.to_string()),
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    // Run native Win32 + DirectComposition overlay loop on main thread
    let _ = run_overlay_loop(initial_bounds, shared_overlay, ui_evt_tx, ready_tx);
    gsmtc_worker.stop();
}

fn apply_playback_to_overlay(
    pb: &PlaybackState,
    lyrics: Option<&LyricsPayload>,
    palette: &PaletteColors,
    settings: &VellumSettings,
    shared: &Arc<Mutex<SharedOverlayState>>,
    shm_pub: &mut SharedMemoryPublisher,
) -> (OverlaySnapshot, bool) {
    let adjusted_pos_ms = (pb.position_ms as i64 + settings.lyric_offset_ms).max(0) as u64;

    let mut prev_line = None;
    let mut active_line = None;
    let mut romanized_line = None;
    let mut next_line_1 = None;
    let mut next_line_2 = None;
    let mut active_words = Vec::new();
    let mut interlude_active = false;
    let mut interlude_progress = 0.0_f32;

    if let Some(payload) = lyrics {
        if payload.synced && !payload.lines.is_empty() {
            let idx_opt = active_line_index(payload, adjusted_pos_ms);
            match idx_opt {
                Some(idx) => {
                    let line = &payload.lines[idx];
                    let next_start = payload.lines.get(idx + 1).map(|l| l.start_ms);
                    let line_end = line
                        .end_ms
                        .or(next_start)
                        .unwrap_or_else(|| line.start_ms.saturating_add(4_000));

                    if let Some(ns) = next_start {
                        let gap_start = line.end_ms.unwrap_or_else(|| line.start_ms.saturating_add(3_500));
                        if ns > gap_start && ns - gap_start >= 5_000 && adjusted_pos_ms >= gap_start {
                            interlude_active = true;
                            interlude_progress = ((adjusted_pos_ms - gap_start) as f32
                                / (ns - gap_start) as f32)
                                .clamp(0.0, 1.0);
                        }
                    }

                    if !interlude_active {
                        if idx > 0 {
                            prev_line = Some(payload.lines[idx - 1].text.clone());
                        }
                        active_line = Some(line.text.clone());
                        romanized_line = line.romanized.clone();
                        next_line_1 = payload.lines.get(idx + 1).map(|l| l.text.clone());
                        next_line_2 = payload.lines.get(idx + 2).map(|l| l.text.clone());

                        let words = if !line.words.is_empty() {
                            line.words.clone()
                        } else {
                            generate_word_timings(&line.text, line.start_ms, Some(line_end))
                        };
                        for w in words {
                            let dur = w.end_ms.saturating_sub(w.start_ms).max(1) as f32;
                            let progress = if adjusted_pos_ms <= w.start_ms {
                                0.0
                            } else if adjusted_pos_ms >= w.end_ms {
                                1.0
                            } else {
                                ((adjusted_pos_ms - w.start_ms) as f32 / dur).clamp(0.0, 1.0)
                            };
                            active_words.push(ActiveWord {
                                start_ms: w.start_ms as u32,
                                end_ms: w.end_ms as u32,
                                byte_start: w.byte_start,
                                byte_len: w.byte_len,
                                progress,
                            });
                        }
                    } else {
                        next_line_1 = next_start.and_then(|_| payload.lines.get(idx + 1).map(|l| l.text.clone()));
                        next_line_2 = payload.lines.get(idx + 2).map(|l| l.text.clone());
                    }
                }
                None => {
                    let first_start = payload.lines[0].start_ms;
                    if first_start >= 5_000 && adjusted_pos_ms < first_start {
                        interlude_active = true;
                        interlude_progress = (adjusted_pos_ms as f32 / first_start as f32).clamp(0.0, 1.0);
                    }
                    next_line_1 = Some(payload.lines[0].text.clone());
                    next_line_2 = payload.lines.get(1).map(|l| l.text.clone());
                }
            }
        } else if !payload.lines.is_empty() {
            active_line = Some(payload.lines[0].text.clone());
            romanized_line = payload.lines[0].romanized.clone();
            next_line_1 = payload.lines.get(1).map(|l| l.text.clone());
            next_line_2 = payload.lines.get(2).map(|l| l.text.clone());
        }
    } else if let Some(track) = &pb.track {
        active_line = Some(format!("{} — {}", track.title, track.artist));
    }

    let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
    let line_changed = guard.snapshot.active_line != active_line;
    guard.snapshot.playing = pb.playing;
    guard.snapshot.position_ms = pb.position_ms;
    guard.snapshot.source = pb.active_source;
    guard.snapshot.source_status = pb.source_status.clone();
    guard.snapshot.track = pb.track.clone();
    guard.snapshot.palette = *palette;
    guard.snapshot.prev_line = prev_line;
    guard.snapshot.active_line = active_line;
    guard.snapshot.romanized_line = romanized_line;
    guard.snapshot.next_line_1 = next_line_1;
    guard.snapshot.next_line_2 = next_line_2;
    guard.snapshot.interlude_active = interlude_active;
    guard.snapshot.interlude_progress = interlude_progress;
    guard.snapshot.attention = pb.attention.clone();
    guard.active_words = active_words;

    shm_pub.publish(&guard);
    (guard.snapshot.clone(), line_changed)
}

#[allow(clippy::too_many_arguments)]
fn handle_control_command(
    cmd: ControlCommand,
    settings: &mut VellumSettings,
    coordinator: &mut PlaybackCoordinator,
    spotify_client: &mut SpotifyClient,
    cred_store: &KeyringCredentialStore,
    pkce_tx: &mpsc::UnboundedSender<Result<(), String>>,
    shared: &Arc<Mutex<SharedOverlayState>>,
    pipe_state: &Arc<Mutex<PipeServerState>>,
    event_tx: &broadcast::Sender<ControlEvent>,
    wakeup: &OverlayWakeup,
    shm_pub: &mut SharedMemoryPublisher,
) -> (bool, bool) {
    let mut broadcast_settings = false;
    let mut dirty = false;
    let mut quit = false;

    {
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        match cmd {
            ControlCommand::ApplySettings(new_settings) => {
                let source_changed = new_settings.playback_source != settings.playback_source;
                let client_id_changed = new_settings.spotify_client_id != settings.spotify_client_id;
                let bounds_changed =
                    new_settings.monitor_bounds.get("primary") != settings.monitor_bounds.get("primary");
                *settings = new_settings;
                dirty = true;
                if source_changed {
                    coordinator.set_configured_source(settings.playback_source);
                }
                if client_id_changed {
                    spotify_client.set_client_id(
                        settings.spotify_client_id.clone().unwrap_or_default(),
                    );
                }
                if bounds_changed {
                    if let Some(bounds) = settings.monitor_bounds.get("primary") {
                        guard.pending_bounds = Some(bounds.clone());
                    }
                }
                guard.snapshot.layout_mode = settings.layout_mode;
                guard.snapshot.render_mode = settings.render_mode;
                guard.snapshot.overall_opacity = settings.overall_opacity;
                guard.snapshot.lyric_offset_ms = settings.lyric_offset_ms;
                guard.snapshot.source = settings.playback_source;
                guard.show_interlude_dots = settings.show_interlude_dots;
                guard.enable_word_karaoke = settings.enable_word_karaoke;
                guard.enable_word_scale = settings.enable_word_scale;
                guard.word_scale_factor = settings.word_scale_factor;
                guard.enable_word_borders = settings.enable_word_borders;
                guard.enable_card_border = settings.enable_card_border;
                guard.enable_adaptive_colors = settings.enable_adaptive_colors;
                guard.shadow_intensity = settings.shadow_intensity;
                guard.enable_line_animations = settings.enable_line_animations;
                guard.enable_depth_blur = settings.enable_depth_blur;
                guard.enable_auto_fade = settings.enable_auto_fade;
                guard.invert_backdrop = settings.invert_backdrop;
                guard.enable_romanization = settings.enable_romanization;
            }
            ControlCommand::AdjustOffset { delta_ms } => {
                settings.lyric_offset_ms += delta_ms;
                guard.snapshot.lyric_offset_ms = settings.lyric_offset_ms;
                dirty = true;
                broadcast_settings = true;
            }
            ControlCommand::SetOffset { offset_ms } => {
                settings.lyric_offset_ms = offset_ms;
                guard.snapshot.lyric_offset_ms = offset_ms;
                dirty = true;
            }
            ControlCommand::SwitchSource(src) => {
                settings.playback_source = src;
                coordinator.set_configured_source(src);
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
            ControlCommand::StartSpotifyPkce => {
                if let Some(cid) = settings.spotify_client_id.clone().filter(|s| !s.trim().is_empty()) {
                    let pkce = generate_pkce();
                    let redir = redirect_uri(8888);
                    if let Ok(url) = build_authorize_url(&cid, &redir, &pkce) {
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", &url])
                            .creation_flags(DETACHED_PROCESS)
                            .spawn();
                        let tx = pkce_tx.clone();
                        let expected_state = pkce.state.clone();
                        let verifier = pkce.verifier.clone();
                        tokio::spawn(async move {
                            let res = match await_loopback_callback(
                                8888,
                                &expected_state,
                                Duration::from_secs(120),
                            )
                            .await
                            {
                                Ok(code) => {
                                    let mut client = SpotifyClient::new(cid);
                                    let store = KeyringCredentialStore;
                                    client
                                        .exchange_code(&code, &verifier, &redir, &store)
                                        .await
                                        .map(|_| ())
                                        .map_err(|e| e.to_string())
                                }
                                Err(e) => Err(e.to_string()),
                            };
                            let _ = tx.send(res);
                        });
                    }
                } else {
                    guard.snapshot.attention = Some(AttentionReason::SpotifyAuthRequired);
                }
            }
            ControlCommand::DisconnectSpotify => {
                spotify_client.clear_token();
                let _ = cred_store;
                settings.playback_source = PlaybackSource::Gsmtc;
                coordinator.set_configured_source(PlaybackSource::Gsmtc);
                guard.snapshot.source = PlaybackSource::Gsmtc;
                let _ = settings.save_default();
                broadcast_settings = true;
            }
            ControlCommand::SaveSpotifySpDc { sp_dc } => {
                let _ = save_sp_dc(&sp_dc);
            }
            ControlCommand::ClearSpotifySpDc => {
                clear_sp_dc();
            }
            ControlCommand::InjectHook { process_name, .. } => {
                let allowed = settings
                    .allowlist
                    .iter()
                    .map(|e| e.process_name.as_str());
                let policy = AllowlistPolicy::new(!settings.allowlist.is_empty(), allowed);
                let result: Result<InjectedSession, String> = match default_hook_dll_path() {
                    Some(dll_path) => inject_into_process(&process_name, &dll_path, &policy)
                        .map_err(|e| e.to_string()),
                    None => Err("vellum_overlay_hook.dll not found next to vellum.exe".to_string()),
                };
                if let Err(message) = result {
                    let reason = AttentionReason::HookInjectionFailed {
                        process_name,
                        message,
                    };
                    guard.snapshot.attention = Some(reason.clone());
                    let _ = event_tx.send(ControlEvent::AttentionRequired(reason));
                } else {
                    settings.render_mode = RenderMode::DllHook;
                    guard.snapshot.render_mode = RenderMode::DllHook;
                    let _ = settings.save_default();
                    broadcast_settings = true;
                }
            }
            ControlCommand::EjectHook { .. } => {
                settings.render_mode = RenderMode::Compositor;
                guard.snapshot.render_mode = RenderMode::Compositor;
                let _ = settings.save_default();
                broadcast_settings = true;
            }
        }

        shm_pub.publish(&guard);
        let snap_clone = guard.snapshot.clone();
        drop(guard);

        {
            let mut pguard = pipe_state.lock().unwrap_or_else(|e| e.into_inner());
            pguard.snapshot = snap_clone.clone();
            pguard.settings = settings.clone();
        }
        let _ = event_tx.send(ControlEvent::StateSnapshot(Box::new(snap_clone)));
        if broadcast_settings {
            let _ = event_tx.send(ControlEvent::SettingsUpdated(settings.clone()));
        }
    }

    wakeup.wake();
    (quit, dirty)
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
