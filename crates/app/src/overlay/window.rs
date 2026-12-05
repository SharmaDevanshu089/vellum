//! Native Win32 overlay window (`WS_EX_NOACTIVATE | WS_EX_LAYERED |
//! WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW`), global hotkeys, unlock drag/resize/
//! mini-toolbar, and `MsgWaitForMultipleObjectsEx` idle/VSync pacing.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use tokio::sync::mpsc;
use vellum_core::control_ipc::ControlCommand;
use vellum_core::settings::MonitorBounds;
use vellum_core::types::OverlaySnapshot;
use vellum_ipc::ActiveWord;
use windows::core::{w, Result};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
    VK_OEM_4, VK_OEM_6, VK_OEM_COMMA,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE,
    QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetWindowLongPtrW, GetWindowLongW, GetWindowRect, PeekMessageW, PostQuitMessage,
    RegisterClassW, SetWindowLongPtrW, SetWindowLongW,
    SetWindowPos, ShowWindow, TranslateMessage, GWLP_USERDATA, GWL_EXSTYLE, HTBOTTOM,
    HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
    HTTOPRIGHT, HWND_TOPMOST, MA_NOACTIVATE, MSG,
    MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, QS_ALLINPUT, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNOACTIVATE, WM_APP,
    WM_DESTROY, WM_DPICHANGED, WM_EXITSIZEMOVE, WM_HOTKEY, WM_LBUTTONDOWN, WM_MOUSEACTIVATE,
    WM_NCHITTEST, WM_SIZE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::gpu::GpuContext;
use super::renderer::{mini_toolbar_buttons, OverlayRenderer, RenderFrameInput, ToolbarAction};
use super::tray::{TrayAction, TrayIcon, WM_TRAY_ICON};

pub const WM_SHOW_BALLOON: u32 = WM_APP + 103;

const HOTKEY_UNLOCK: i32 = 1;
const HOTKEY_COMPANION: i32 = 2;
const HOTKEY_LAYOUT: i32 = 3;
const HOTKEY_OFFSET_EARLIER: i32 = 4;
const HOTKEY_OFFSET_LATER: i32 = 5;

/// Events emitted by the native overlay window/tray back to the daemon loop.
#[derive(Clone, Debug)]
pub enum OverlayUiEvent {
    Command(ControlCommand),
    OpenCompanion { route: Option<String>, reason: Option<String> },
    ToggleLayout,
    CycleSize,
    ToggleRenderMode,
    SetOpacity(u8),
    CycleOpacity,
    ToggleRomanization,
    BoundsChanged(MonitorBounds),
    QuitDaemon,
}

/// Shared state read by the overlay render thread.
#[derive(Clone, Debug, Default)]
pub struct SharedOverlayState {
    pub snapshot: OverlaySnapshot,
    pub active_words: Vec<ActiveWord>,
    pub show_interlude_dots: bool,
    pub enable_word_karaoke: bool,
    pub enable_word_scale: bool,
    pub word_scale_factor: f32,
    pub enable_word_borders: bool,
    pub enable_card_border: bool,
    pub enable_adaptive_colors: bool,
    pub shadow_intensity: f32,
    pub enable_line_animations: bool,
    pub enable_depth_blur: bool,
    pub enable_auto_fade: bool,
    pub invert_backdrop: bool,
    pub enable_romanization: bool,
    pub pending_bounds: Option<MonitorBounds>,
    pub pending_balloon: Option<(String, String)>,
}

/// Handle used by async daemon tasks to wake the overlay thread or trigger balloons.
#[derive(Clone)]
pub struct OverlayWakeup {
    hwnd_raw: usize,
    event_raw: usize,
}

impl OverlayWakeup {
    pub fn wake(&self) {
        unsafe {
            let _ = SetEvent(HANDLE(self.event_raw as *mut _));
        }
    }

    pub fn show_balloon(&self) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(HWND(self.hwnd_raw as *mut _)),
                WM_SHOW_BALLOON,
                WPARAM(0),
                LPARAM(0),
            );
        }
        self.wake();
    }

    pub fn quit(&self) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(HWND(self.hwnd_raw as *mut _)),
                windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            );
        }
        self.wake();
    }
}

/// Returns `true` if a fullscreen game or presentation is active so `--daemon`
/// should use a clickable tray balloon instead of stealing focus.
pub fn is_competitive_fullscreen_active() -> bool {
    unsafe {
        if let Ok(state) = SHQueryUserNotificationState() {
            return state == QUNS_RUNNING_D3D_FULL_SCREEN
                || state == QUNS_BUSY
                || state == QUNS_PRESENTATION_MODE;
        }
    }
    false
}

struct WindowUserState {
    shared: Arc<Mutex<SharedOverlayState>>,
    tx: mpsc::UnboundedSender<OverlayUiEvent>,
    tray: Option<TrayIcon>,
    unlocked: bool,
    pending_resize: Option<(u32, u32)>,
    dpi: f32,
}

/// Runs the native overlay Win32 window + DirectComposition GPU loop on the
/// current thread. Blocks until `WM_QUIT`.
pub fn run_overlay_loop(
    initial_bounds: MonitorBounds,
    shared: Arc<Mutex<SharedOverlayState>>,
    tx: mpsc::UnboundedSender<OverlayUiEvent>,
    ready_tx: std::sync::mpsc::Sender<OverlayWakeup>,
) -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let hinstance = unsafe { GetModuleHandleW(None)? };
    let class_name = w!("VellumOverlayWindowClass");

    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let wakeup_event = unsafe { CreateEventW(None, false, false, None)? };

    let ex_style = WS_EX_NOACTIVATE
        | WS_EX_LAYERED
        | WS_EX_TRANSPARENT
        | WS_EX_TOOLWINDOW
        | WS_EX_NOREDIRECTIONBITMAP
        | WS_EX_TOPMOST;

    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class_name,
            w!("Vellum Overlay"),
            WS_POPUP,
            initial_bounds.x,
            initial_bounds.y,
            initial_bounds.width as i32,
            initial_bounds.height as i32,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?
    };

    let dpi = unsafe { GetDpiForWindow(hwnd) as f32 }.max(96.0);
    let mut user_state = Box::new(WindowUserState {
        shared: Arc::clone(&shared),
        tx: tx.clone(),
        tray: None,
        unlocked: false,
        pending_resize: None,
        dpi,
    });
    user_state.tray = Some(TrayIcon::new(hwnd));

    unsafe {
        SetWindowLongPtrW(
            hwnd,
            GWLP_USERDATA,
            (&mut *user_state as *mut WindowUserState) as isize,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }

    register_global_hotkeys(hwnd);

    let gpu = GpuContext::new(hwnd, initial_bounds.width, initial_bounds.height, dpi)?;
    let mut renderer = OverlayRenderer::new(gpu)?;

    let _ = ready_tx.send(OverlayWakeup {
        hwnd_raw: hwnd.0 as usize,
        event_raw: wakeup_event.0 as usize,
    });

    let mut last_frame = Instant::now();
    let mut is_animating;

    loop {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == windows::Win32::UI::WindowsAndMessaging::WM_QUIT {
                unregister_global_hotkeys(hwnd);
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
                drop(user_state);
                return Ok(());
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // Apply any pending resize
        if let Some((w, h)) = user_state.pending_resize.take() {
            if let Err(err) = renderer.resize(w, h, user_state.dpi) {
                tracing::warn!(error = %err, width = w, height = h, "overlay resize failed; recreating GPU");
                if let Ok(new_gpu) = GpuContext::new(hwnd, w, h, user_state.dpi) {
                    if let Ok(new_renderer) = OverlayRenderer::new(new_gpu) {
                        renderer = new_renderer;
                    }
                }
            }
        }

        // Sync unlock window style, pending bounds, and render snapshot
        let (
            snap_clone,
            active_words_clone,
            show_interlude_dots,
            enable_word_karaoke,
            enable_word_scale,
            word_scale_factor,
            enable_word_borders,
            enable_card_border,
            enable_adaptive_colors,
            shadow_intensity,
            enable_line_animations,
            enable_depth_blur,
            enable_auto_fade,
            enable_romanization,
            pending_bounds,
        ) = {
            let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            (
                guard.snapshot.clone(),
                guard.active_words.clone(),
                guard.show_interlude_dots,
                guard.enable_word_karaoke,
                guard.enable_word_scale,
                guard.word_scale_factor,
                guard.enable_word_borders,
                guard.enable_card_border,
                guard.enable_adaptive_colors,
                guard.shadow_intensity,
                guard.enable_line_animations,
                guard.enable_depth_blur,
                guard.enable_auto_fade,
                guard.enable_romanization,
                guard.pending_bounds.take(),
            )
        };
        if let Some(b) = pending_bounds {
            let bw = b.width.max(260);
            let bh = b.height.max(140);
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    b.x,
                    b.y,
                    bw as i32,
                    bh as i32,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            user_state.pending_resize = Some((bw, bh));
        }
        if snap_clone.unlocked != user_state.unlocked {
            user_state.unlocked = snap_clone.unlocked;
            apply_unlock_window_style(hwnd, user_state.unlocked);
        }

        let now = Instant::now();
        let dt = (now - last_frame).as_secs_f32().clamp(0.001, 0.05);
        last_frame = now;

        let input = RenderFrameInput {
            snapshot: &snap_clone,
            active_words: &active_words_clone,
            show_interlude_dots,
            enable_word_karaoke,
            enable_word_scale,
            word_scale_factor,
            enable_word_borders,
            enable_card_border,
            enable_adaptive_colors,
            shadow_intensity,
            enable_line_animations,
            enable_depth_blur,
            enable_auto_fade,
            enable_romanization,
        };
        match renderer.render_frame(&input, dt) {
            Ok(anim) => {
                is_animating = anim;
            }
            Err(err) => {
                tracing::warn!(error = %err, "overlay render_frame failed; recreating GPU");
                let mut rc = RECT::default();
                let _ = unsafe { GetClientRect(hwnd, &mut rc) };
                let rw = (rc.right - rc.left).max(260) as u32;
                let rh = (rc.bottom - rc.top).max(140) as u32;
                if let Ok(new_gpu) = GpuContext::new(hwnd, rw, rh, user_state.dpi) {
                    if let Ok(new_renderer) = OverlayRenderer::new(new_gpu) {
                        renderer = new_renderer;
                    }
                }
                is_animating = true;
            }
        }

        // Idle ~0% CPU sleep vs VSync waitable pacing
        if is_animating {
            let handles = [renderer.gpu.waitable_object, wakeup_event];
            unsafe {
                MsgWaitForMultipleObjectsEx(
                    Some(&handles),
                    16,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
            }
        } else {
            let handles = [wakeup_event];
            unsafe {
                MsgWaitForMultipleObjectsEx(
                    Some(&handles),
                    windows::Win32::System::Threading::INFINITE,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
            }
            last_frame = Instant::now();
        }
    }
}

fn apply_unlock_window_style(hwnd: HWND, unlocked: bool) {
    unsafe {
        let mut ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if unlocked {
            ex &= !WS_EX_TRANSPARENT.0;
        } else {
            ex |= WS_EX_TRANSPARENT.0;
        }
        SetWindowLongW(hwnd, GWL_EXSTYLE, ex as i32);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

fn register_global_hotkeys(hwnd: HWND) {
    let mods: HOT_KEY_MODIFIERS = MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT;
    unsafe {
        let _ = RegisterHotKey(Some(hwnd), HOTKEY_UNLOCK, mods, b'L' as u32);
        let _ = RegisterHotKey(Some(hwnd), HOTKEY_COMPANION, mods, VK_OEM_COMMA.0 as u32);
        let _ = RegisterHotKey(Some(hwnd), HOTKEY_LAYOUT, mods, b'M' as u32);
        let _ = RegisterHotKey(Some(hwnd), HOTKEY_OFFSET_EARLIER, mods, VK_OEM_4.0 as u32);
        let _ = RegisterHotKey(Some(hwnd), HOTKEY_OFFSET_LATER, mods, VK_OEM_6.0 as u32);
    }
}

fn unregister_global_hotkeys(hwnd: HWND) {
    unsafe {
        for id in [
            HOTKEY_UNLOCK,
            HOTKEY_COMPANION,
            HOTKEY_LAYOUT,
            HOTKEY_OFFSET_EARLIER,
            HOTKEY_OFFSET_LATER,
        ] {
            let _ = UnregisterHotKey(Some(hwnd), id);
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowUserState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *ptr;

    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as u32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if w > 0 && h > 0 {
                state.pending_resize = Some((w, h));
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as f32;
            state.dpi = new_dpi.max(96.0);
            let rect = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            LRESULT(0)
        }
        WM_NCHITTEST if state.unlocked => {
            let screen_x = (lparam.0 & 0xFFFF) as i16 as i32;
            let screen_y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut pt = POINT {
                x: screen_x,
                y: screen_y,
            };
            let _ = ScreenToClient(hwnd, &mut pt);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            let corner = 16;
            let edge = 9;

            if pt.x < corner && pt.y < corner {
                return LRESULT(HTTOPLEFT as isize);
            }
            if pt.x > w - corner && pt.y < corner {
                return LRESULT(HTTOPRIGHT as isize);
            }
            if pt.x < corner && pt.y > h - corner {
                return LRESULT(HTBOTTOMLEFT as isize);
            }
            if pt.x > w - corner && pt.y > h - corner {
                return LRESULT(HTBOTTOMRIGHT as isize);
            }
            if pt.x < edge {
                return LRESULT(HTLEFT as isize);
            }
            if pt.x > w - edge {
                return LRESULT(HTRIGHT as isize);
            }
            if pt.y < edge {
                return LRESULT(HTTOP as isize);
            }
            if pt.y > h - edge {
                return LRESULT(HTBOTTOM as isize);
            }

            let dip_x = (pt.x as f32) * 96.0 / state.dpi;
            let dip_y = (pt.y as f32) * 96.0 / state.dpi;
            let dip_w = (w as f32) * 96.0 / state.dpi;
            let dip_h = (h as f32) * 96.0 / state.dpi;
            for btn in mini_toolbar_buttons(dip_w, dip_h) {
                if btn.contains(dip_x, dip_y) {
                    return LRESULT(HTCLIENT as isize);
                }
            }
            LRESULT(HTCAPTION as isize)
        }
        WM_LBUTTONDOWN if state.unlocked => {
            let px = (lparam.0 & 0xFFFF) as i16 as f32;
            let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let dip_x = px * 96.0 / state.dpi;
            let dip_y = py * 96.0 / state.dpi;
            let dip_w = ((rc.right - rc.left) as f32) * 96.0 / state.dpi;
            let dip_h = ((rc.bottom - rc.top) as f32) * 96.0 / state.dpi;

            for btn in mini_toolbar_buttons(dip_w, dip_h) {
                if btn.contains(dip_x, dip_y) {
                    let evt = match btn.action {
                        ToolbarAction::ToggleLayout => OverlayUiEvent::ToggleLayout,
                        ToolbarAction::CycleSize => OverlayUiEvent::CycleSize,
                        ToolbarAction::OffsetEarlier => {
                            OverlayUiEvent::Command(ControlCommand::AdjustOffset { delta_ms: -50 })
                        }
                        ToolbarAction::OffsetLater => {
                            OverlayUiEvent::Command(ControlCommand::AdjustOffset { delta_ms: 50 })
                        }
                        ToolbarAction::CycleOpacity => OverlayUiEvent::CycleOpacity,
                        ToolbarAction::OpenCompanion => OverlayUiEvent::OpenCompanion {
                            route: None,
                            reason: None,
                        },
                        ToolbarAction::LockOverlay => {
                            OverlayUiEvent::Command(ControlCommand::SetUnlocked(false))
                        }
                    };
                    let _ = state.tx.send(evt);
                    break;
                }
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            let mut rc = RECT::default();
            if GetWindowRect(hwnd, &mut rc).is_ok() {
                let _ = state.tx.send(OverlayUiEvent::BoundsChanged(MonitorBounds {
                    monitor_id: "primary".to_string(),
                    x: rc.left,
                    y: rc.top,
                    width: (rc.right - rc.left).max(200) as u32,
                    height: (rc.bottom - rc.top).max(100) as u32,
                }));
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            let evt = match wparam.0 as i32 {
                HOTKEY_UNLOCK => Some(OverlayUiEvent::Command(ControlCommand::ToggleUnlock)),
                HOTKEY_COMPANION => Some(OverlayUiEvent::OpenCompanion {
                    route: None,
                    reason: None,
                }),
                HOTKEY_LAYOUT => Some(OverlayUiEvent::ToggleLayout),
                HOTKEY_OFFSET_EARLIER => {
                    Some(OverlayUiEvent::Command(ControlCommand::AdjustOffset {
                        delta_ms: -50,
                    }))
                }
                HOTKEY_OFFSET_LATER => {
                    Some(OverlayUiEvent::Command(ControlCommand::AdjustOffset {
                        delta_ms: 50,
                    }))
                }
                _ => None,
            };
            if let Some(e) = evt {
                let _ = state.tx.send(e);
            }
            LRESULT(0)
        }
        WM_SHOW_BALLOON => {
            let balloon = {
                let mut guard = state.shared.lock().unwrap_or_else(|e| e.into_inner());
                guard.pending_balloon.take()
            };
            if let (Some(tray), Some((title, body))) = (&state.tray, balloon) {
                tray.show_balloon(&title, &body);
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let (snap, rom) = {
                let guard = state.shared.lock().unwrap_or_else(|e| e.into_inner());
                (guard.snapshot.clone(), guard.enable_romanization)
            };
            if let Some(tray) = &state.tray {
                if let Some(action) = tray.handle_message(lparam.0 as usize, &snap, rom) {
                    let evt = match action {
                        TrayAction::OpenCompanion => OverlayUiEvent::OpenCompanion {
                            route: None,
                            reason: None,
                        },
                        TrayAction::ToggleRenderMode => OverlayUiEvent::ToggleRenderMode,
                        TrayAction::ToggleLayout => OverlayUiEvent::ToggleLayout,
                        TrayAction::SetOpacity(pct) => OverlayUiEvent::SetOpacity(pct),
                        TrayAction::ToggleRomanization => OverlayUiEvent::ToggleRomanization,
                        TrayAction::ToggleUnlock => {
                            OverlayUiEvent::Command(ControlCommand::ToggleUnlock)
                        }
                        TrayAction::TogglePause => {
                            OverlayUiEvent::Command(ControlCommand::TogglePause)
                        }
                        TrayAction::QuitVellum => {
                            let _ = state.tx.send(OverlayUiEvent::QuitDaemon);
                            let _ = DestroyWindow(hwnd);
                            return LRESULT(0);
                        }
                    };
                    let _ = state.tx.send(evt);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
