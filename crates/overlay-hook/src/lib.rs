//! Optional Mode B Exclusive Fullscreen overlay hook (`cdylib` + `rlib`).
//!
//! - `guardrails`: hardcoded anti-cheat blocklist & strict per-process allowlist.
//! - `injector`: safe `hudhook::inject::Process` wrapper + process watcher.
//! - `renderer`: `hudhook::ImguiRenderLoop` reading `vellum_ipc` seqlock state.

pub mod guardrails;
pub mod injector;
pub mod renderer;

use std::time::{Duration, Instant};

use hudhook::hooks::dx11::ImguiDx11Hooks;
use hudhook::hooks::dx12::ImguiDx12Hooks;
use hudhook::hooks::dx9::ImguiDx9Hooks;
use hudhook::hooks::opengl3::ImguiOpenGl3Hooks;
use hudhook::windows::Win32::Foundation::HINSTANCE as HudHinstance;
use hudhook::windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use hudhook::Hudhook;
use windows::core::w;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;

pub use guardrails::{check_anticheat_blocklist, normalize_process_name, AllowlistPolicy, GuardrailError};
pub use injector::{
    default_hook_dll_path, find_running_process_pid, inject_into_process, InjectError,
    InjectedSession, ProcessExitStatus, ALT_HOOK_DLL_FILENAME, HOOK_DLL_FILENAME,
};
pub use renderer::VellumHookRenderer;
pub use vellum_ipc::VellumSharedPayload;

/// Graphics APIs supported by the in-process `hudhook` backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphicsApi {
    Dx12,
    Dx11,
    Dx9,
    OpenGl3,
}

/// Detects which supported graphics runtime DLL is currently loaded in the
/// host process.
pub fn detect_loaded_graphics_api() -> Option<GraphicsApi> {
    // SAFETY: `GetModuleHandleW` with static wide literals only queries already-loaded
    // modules in the current process without incrementing reference counts.
    unsafe {
        if GetModuleHandleW(w!("d3d12.dll")).is_ok() {
            return Some(GraphicsApi::Dx12);
        }
        if GetModuleHandleW(w!("d3d11.dll")).is_ok() {
            return Some(GraphicsApi::Dx11);
        }
        if GetModuleHandleW(w!("d3d9.dll")).is_ok() {
            return Some(GraphicsApi::Dx9);
        }
        if GetModuleHandleW(w!("opengl32.dll")).is_ok() {
            return Some(GraphicsApi::OpenGl3);
        }
    }
    None
}

/// Applies the `hudhook` render-loop hook for the specified [`GraphicsApi`].
pub fn apply_hook_for_api(api: GraphicsApi, hmodule: HudHinstance) -> Result<(), String> {
    let builder = Hudhook::builder().with_hmodule(hmodule);
    let hooks = match api {
        GraphicsApi::Dx12 => builder.with::<ImguiDx12Hooks>(VellumHookRenderer::new()),
        GraphicsApi::Dx11 => builder.with::<ImguiDx11Hooks>(VellumHookRenderer::new()),
        GraphicsApi::Dx9 => builder.with::<ImguiDx9Hooks>(VellumHookRenderer::new()),
        GraphicsApi::OpenGl3 => builder.with::<ImguiOpenGl3Hooks>(VellumHookRenderer::new()),
    };
    hooks
        .build()
        .apply()
        .map_err(|status| format!("hudhook apply failed for {api:?}: {status:?}"))
}

/// Requests clean hook removal and DLL ejection from the host process.
#[no_mangle]
pub extern "system" fn vellum_eject_hook() {
    hudhook::eject();
}

/// DLL entrypoint invoked by Windows when injected into a target process.
///
/// # Safety
/// Must only be called by the Windows loader.
#[no_mangle]
pub unsafe extern "system" fn DllMain(
    hmodule: HudHinstance,
    reason: u32,
    _reserved: *mut std::ffi::c_void,
) {
    if reason == DLL_PROCESS_ATTACH {
        let hmodule_raw = hmodule.0 as usize;
        std::thread::spawn(move || {
            let hmodule = HudHinstance(hmodule_raw as _);
            let deadline = Instant::now() + Duration::from_secs(5);
            let detected = loop {
                if let Some(api) = detect_loaded_graphics_api() {
                    break Some(api);
                }
                if Instant::now() >= deadline {
                    break None;
                }
                std::thread::sleep(Duration::from_millis(100));
            };

            match detected {
                Some(api) => {
                    if let Err(err) = apply_hook_for_api(api, hmodule) {
                        hudhook::tracing::error!("{err}");
                        hudhook::eject();
                    }
                }
                None => {
                    hudhook::tracing::warn!(
                        "No supported graphics API (DX12/DX11/DX9/GL3) detected; ejecting"
                    );
                    hudhook::eject();
                }
            }
        });
    }
}
