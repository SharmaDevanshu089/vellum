//! Native Win32 System Tray (`Shell_NotifyIconW`) with context menu and
//! clickable balloon notifications.

use vellum_core::types::{LayoutMode, OverlaySnapshot, PlaybackSource, RenderMode, SourceStatus};
use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, SetForegroundWindow,
    TrackPopupMenu, IDI_APPLICATION, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, WM_APP, WM_LBUTTONDBLCLK, WM_RBUTTONUP,
};

pub const WM_TRAY_ICON: u32 = WM_APP + 101;
const TRAY_UID: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    OpenCompanion,
    ToggleRenderMode,
    ToggleLayout,
    SetOpacity(u8),
    ToggleRomanization,
    ToggleUnlock,
    TogglePause,
    QuitVellum,
}

const ID_OPEN_COMPANION: u32 = 1001;
const ID_RENDER_COMPOSITOR: u32 = 1002;
const ID_RENDER_HOOK: u32 = 1003;
const ID_LAYOUT_A: u32 = 1004;
const ID_LAYOUT_B: u32 = 1005;
const ID_OPACITY_95: u32 = 1006;
const ID_OPACITY_80: u32 = 1007;
const ID_OPACITY_65: u32 = 1008;
const ID_TOGGLE_ROMANIZATION: u32 = 1009;
const ID_TOGGLE_UNLOCK: u32 = 1010;
const ID_TOGGLE_PAUSE: u32 = 1011;
const ID_QUIT_VELLUM: u32 = 1012;

pub struct TrayIcon {
    hwnd: HWND,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND) -> Self {
        let mut tray = Self { hwnd, added: false };
        tray.add_icon();
        tray
    }

    fn base_nid(&self) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_UID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() },
            ..Default::default()
        };
        let tip = "Vellum — Lyrics Overlay";
        for (i, ch) in tip.encode_utf16().take(nid.szTip.len() - 1).enumerate() {
            nid.szTip[i] = ch;
        }
        nid
    }

    fn add_icon(&mut self) {
        let nid = self.base_nid();
        if unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool() {
            self.added = true;
        }
    }

    pub fn show_balloon(&self, title: &str, body: &str) {
        if !self.added {
            return;
        }
        let mut nid = self.base_nid();
        nid.uFlags |= NIF_INFO;
        nid.dwInfoFlags = NIIF_INFO;
        for (i, ch) in title
            .encode_utf16()
            .take(nid.szInfoTitle.len() - 1)
            .enumerate()
        {
            nid.szInfoTitle[i] = ch;
        }
        for (i, ch) in body.encode_utf16().take(nid.szInfo.len() - 1).enumerate() {
            nid.szInfo[i] = ch;
        }
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    /// Handles `WM_TRAY_ICON` messages and returns an optional [`TrayAction`].
    pub fn handle_message(
        &self,
        lparam: usize,
        snap: &OverlaySnapshot,
        enable_romanization: bool,
    ) -> Option<TrayAction> {
        let msg = (lparam & 0xFFFF) as u32;
        if msg == WM_LBUTTONDBLCLK || msg == NIN_BALLOONUSERCLICK {
            return Some(TrayAction::OpenCompanion);
        }
        if msg == WM_RBUTTONUP {
            return self.show_context_menu(snap, enable_romanization);
        }
        None
    }

    fn show_context_menu(
        &self,
        snap: &OverlaySnapshot,
        enable_romanization: bool,
    ) -> Option<TrayAction> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;

            let _ = AppendMenuW(
                menu,
                MF_STRING,
                ID_OPEN_COMPANION as usize,
                w!("Open Vellum Companion"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

            let source_label = match snap.source {
                PlaybackSource::Gsmtc => "GSMTC",
                PlaybackSource::SpotifyPkce => "Spotify PKCE",
            };
            let status_label = match &snap.source_status {
                SourceStatus::Disconnected => "Disconnected",
                SourceStatus::Connecting => "Connecting",
                SourceStatus::Connected => "Connected",
                SourceStatus::RateLimited { .. } => "Rate Limited",
                SourceStatus::Error { .. } => "Error",
            };
            let badge: Vec<u16> = format!("Source: {source_label} ({status_label})\0")
                .encode_utf16()
                .collect();
            let _ = AppendMenuW(
                menu,
                MF_STRING | MF_GRAYED,
                0,
                windows::core::PCWSTR(badge.as_ptr()),
            );

            // Render Mode submenu
            if let Ok(render_sub) = CreatePopupMenu() {
                let comp_flags = MF_STRING
                    | if snap.render_mode == RenderMode::Compositor {
                        MF_CHECKED
                    } else {
                        Default::default()
                    };
                let hook_flags = MF_STRING
                    | if snap.render_mode == RenderMode::DllHook {
                        MF_CHECKED
                    } else {
                        Default::default()
                    };
                let _ = AppendMenuW(
                    render_sub,
                    comp_flags,
                    ID_RENDER_COMPOSITOR as usize,
                    w!("Mode A: DirectComposition"),
                );
                let _ = AppendMenuW(
                    render_sub,
                    hook_flags,
                    ID_RENDER_HOOK as usize,
                    w!("Mode B: In-Game DLL Hook"),
                );
                let _ = AppendMenuW(
                    menu,
                    MF_POPUP,
                    render_sub.0 as usize,
                    w!("Render Mode"),
                );
            }

            // Layout submenu
            if let Ok(layout_sub) = CreatePopupMenu() {
                let a_flags = MF_STRING
                    | if snap.layout_mode == LayoutMode::FrostedMeshCard {
                        MF_CHECKED
                    } else {
                        Default::default()
                    };
                let b_flags = MF_STRING
                    | if snap.layout_mode == LayoutMode::BorderlessHud {
                        MF_CHECKED
                    } else {
                        Default::default()
                    };
                let _ = AppendMenuW(
                    layout_sub,
                    a_flags,
                    ID_LAYOUT_A as usize,
                    w!("Layout A: Frosted Mesh Card"),
                );
                let _ = AppendMenuW(
                    layout_sub,
                    b_flags,
                    ID_LAYOUT_B as usize,
                    w!("Layout B: Borderless HUD"),
                );
                let _ = AppendMenuW(menu, MF_POPUP, layout_sub.0 as usize, w!("Layout"));
            }

            // Opacity submenu
            if let Ok(op_sub) = CreatePopupMenu() {
                let _ = AppendMenuW(op_sub, MF_STRING, ID_OPACITY_95 as usize, w!("95%"));
                let _ = AppendMenuW(op_sub, MF_STRING, ID_OPACITY_80 as usize, w!("80%"));
                let _ = AppendMenuW(op_sub, MF_STRING, ID_OPACITY_65 as usize, w!("65%"));
                let _ = AppendMenuW(menu, MF_POPUP, op_sub.0 as usize, w!("Opacity"));
            }

            let rom_flags = MF_STRING
                | if enable_romanization {
                    MF_CHECKED
                } else {
                    Default::default()
                };
            let _ = AppendMenuW(
                menu,
                rom_flags,
                ID_TOGGLE_ROMANIZATION as usize,
                w!("Romanization"),
            );

            let unlock_label = if snap.unlocked {
                w!("Lock Overlay (Ctrl+Shift+L)")
            } else {
                w!("Unlock Overlay (Ctrl+Shift+L)")
            };
            let _ = AppendMenuW(menu, MF_STRING, ID_TOGGLE_UNLOCK as usize, unlock_label);

            let pause_label = if snap.paused_by_user {
                w!("Resume Overlay")
            } else {
                w!("Pause Overlay")
            };
            let _ = AppendMenuW(menu, MF_STRING, ID_TOGGLE_PAUSE as usize, pause_label);

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, ID_QUIT_VELLUM as usize, w!("Quit Vellum"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                Some(0),
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);

            match cmd.0 as u32 {
                ID_OPEN_COMPANION => Some(TrayAction::OpenCompanion),
                ID_RENDER_COMPOSITOR if snap.render_mode != RenderMode::Compositor => {
                    Some(TrayAction::ToggleRenderMode)
                }
                ID_RENDER_HOOK if snap.render_mode != RenderMode::DllHook => {
                    Some(TrayAction::ToggleRenderMode)
                }
                ID_LAYOUT_A if snap.layout_mode != LayoutMode::FrostedMeshCard => {
                    Some(TrayAction::ToggleLayout)
                }
                ID_LAYOUT_B if snap.layout_mode != LayoutMode::BorderlessHud => {
                    Some(TrayAction::ToggleLayout)
                }
                ID_OPACITY_95 => Some(TrayAction::SetOpacity(95)),
                ID_OPACITY_80 => Some(TrayAction::SetOpacity(80)),
                ID_OPACITY_65 => Some(TrayAction::SetOpacity(65)),
                ID_TOGGLE_ROMANIZATION => Some(TrayAction::ToggleRomanization),
                ID_TOGGLE_UNLOCK => Some(TrayAction::ToggleUnlock),
                ID_TOGGLE_PAUSE => Some(TrayAction::TogglePause),
                ID_QUIT_VELLUM => Some(TrayAction::QuitVellum),
                _ => None,
            }
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let nid = self.base_nid();
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
        }
    }
}
