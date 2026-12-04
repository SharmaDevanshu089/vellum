//! Safe `hudhook::inject::Process` wrapper that enforces [`guardrails`](crate::guardrails)
//! before any DLL injection and watches the target process handle so the
//! daemon can fall back to Mode A if the game exits or errors.

use std::fmt;
use std::path::{Path, PathBuf};

use hudhook::inject::Process;
use windows::Win32::Foundation::{
    CloseHandle, STILL_ACTIVE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessId, WaitForSingleObject,
};

use crate::guardrails::{normalize_process_name, AllowlistPolicy, GuardrailError};

/// Standard compiled DLL filename produced by `vellum-overlay-hook`.
pub const HOOK_DLL_FILENAME: &str = "vellum_overlay_hook.dll";
/// Alternate DLL filename accepted by [`default_hook_dll_path`].
pub const ALT_HOOK_DLL_FILENAME: &str = "vellum_hook.dll";

/// Errors returned by Mode B DLL injection.
#[derive(Debug)]
pub enum InjectError {
    Guardrail(GuardrailError),
    DllNotFound(PathBuf),
    Win32(windows::core::Error),
}

impl fmt::Display for InjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Guardrail(e) => write!(f, "{e}"),
            Self::DllNotFound(path) => {
                write!(f, "overlay hook DLL not found at '{}'", path.display())
            }
            Self::Win32(e) => write!(f, "Win32 injection error: {e}"),
        }
    }
}

impl std::error::Error for InjectError {}

impl From<GuardrailError> for InjectError {
    fn from(err: GuardrailError) -> Self {
        Self::Guardrail(err)
    }
}

impl From<windows::core::Error> for InjectError {
    fn from(err: windows::core::Error) -> Self {
        Self::Win32(err)
    }
}

/// Observed lifecycle status of an injected target process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcessExitStatus {
    Running,
    Exited(u32),
    WaitError(String),
}

/// Active Mode B injection handle wrapping `hudhook::inject::Process`.
pub struct InjectedSession {
    process: Process,
    pid: u32,
    process_name: String,
}

// SAFETY: Win32 process handles are process-wide kernel objects and safe to
// transfer between threads; `hudhook::inject::Process` closes the handle on Drop.
unsafe impl Send for InjectedSession {}
unsafe impl Sync for InjectedSession {}

impl InjectedSession {
    /// Returns the OS process ID of the injected target.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Returns the normalized `.exe` name of the injected target.
    pub fn process_name(&self) -> &str {
        &self.process_name
    }

    /// Non-blocking check of whether the target process is still running.
    pub fn poll_status(&self) -> ProcessExitStatus {
        self.wait_status(0)
    }

    /// Waits up to `timeout_ms` for the target process to exit, returning its
    /// current status so the daemon can fall back to Mode A when it closes.
    pub fn wait_status(&self, timeout_ms: u32) -> ProcessExitStatus {
        let handle = self.process.handle();
        // SAFETY: `handle` is owned by `self.process` and remains valid for `&self`.
        let wait = unsafe { WaitForSingleObject(handle, timeout_ms) };
        if wait == WAIT_TIMEOUT {
            return ProcessExitStatus::Running;
        }
        if wait == WAIT_FAILED {
            let err = windows::core::Error::from_thread();
            return ProcessExitStatus::WaitError(err.to_string());
        }
        if wait == WAIT_OBJECT_0 {
            let mut exit_code: u32 = 0;
            // SAFETY: `handle` is valid and `exit_code` is stack-allocated.
            if let Err(e) = unsafe { GetExitCodeProcess(handle, &mut exit_code) } {
                return ProcessExitStatus::WaitError(e.to_string());
            }
            if exit_code == STILL_ACTIVE.0 as u32 {
                return ProcessExitStatus::Running;
            }
            return ProcessExitStatus::Exited(exit_code);
        }
        ProcessExitStatus::WaitError(format!("unexpected WaitForSingleObject result: {}", wait.0))
    }
}

/// Locates the overlay hook DLL next to the current executable.
pub fn default_hook_dll_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    for candidate in [HOOK_DLL_FILENAME, ALT_HOOK_DLL_FILENAME] {
        let path = dir.join(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// Searches running processes for a case-insensitive match on `process_name`
/// and returns its PID if found.
pub fn find_running_process_pid(process_name: &str) -> Result<Option<u32>, InjectError> {
    let target = normalize_process_name(process_name);
    if target.is_empty() {
        return Ok(None);
    }

    // SAFETY: `CreateToolhelp32Snapshot` returns a valid handle or an error.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)? };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    let mut found_pid = None;
    // SAFETY: `snapshot` is valid and `entry.dwSize` is initialized.
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
        loop {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let exe_name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if normalize_process_name(&exe_name) == target {
                found_pid = Some(entry.th32ProcessID);
                break;
            }
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }

    // SAFETY: `snapshot` was created by `CreateToolhelp32Snapshot`.
    unsafe {
        let _ = CloseHandle(snapshot);
    }
    Ok(found_pid)
}

/// Enforces [`AllowlistPolicy::validate_target`] and injects `dll_path` into
/// the target process via `hudhook::inject::Process`.
pub fn inject_into_process(
    process_name: &str,
    dll_path: &Path,
    policy: &AllowlistPolicy,
) -> Result<InjectedSession, InjectError> {
    let normalized = policy.validate_target(process_name)?;
    if !dll_path.is_file() {
        return Err(InjectError::DllNotFound(dll_path.to_path_buf()));
    }

    let process = Process::by_name(&normalized)?;
    process.inject(dll_path.to_path_buf())?;

    // SAFETY: `process.handle()` is a valid open Win32 process handle.
    let pid = unsafe { GetProcessId(process.handle()) };

    Ok(InjectedSession {
        process,
        pid,
        process_name: normalized,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inject_refuses_blocked_process_before_touching_os() {
        let policy = AllowlistPolicy::new(true, ["cs2.exe"]);
        let err = inject_into_process(
            "cs2.exe",
            Path::new("nonexistent.dll"),
            &policy,
        )
        .err()
        .expect("cs2.exe must be refused by guardrails");
        assert!(matches!(
            err,
            InjectError::Guardrail(GuardrailError::BlockedByAntiCheat { .. })
        ));
    }

    #[test]
    fn inject_refuses_missing_dll_for_valid_allowlisted_target() {
        let policy = AllowlistPolicy::new(true, ["eldenring.exe"]);
        let err = inject_into_process(
            "eldenring.exe",
            Path::new(r"C:\__vellum_missing__\vellum_overlay_hook.dll"),
            &policy,
        )
        .err()
        .expect("missing DLL should fail cleanly");
        assert!(matches!(err, InjectError::DllNotFound(_)));
    }
}
