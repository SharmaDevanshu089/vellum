//! Lock-free shared-memory IPC (`Local\VellumSharedStateV1`) between the
//! Vellum compositor/daemon and the injected `overlay-hook` DLL.
//!
//! Uses a `#[repr(C)]` struct guarded by an `AtomicU64` seqlock so the reader
//! (render-thread hook) never blocks and never observes torn state.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{fence, AtomicU64, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
    FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};

/// Default Win32 file-mapping object name for Vellum shared state.
pub const SHARED_STATE_MAPPING_NAME: &str = r"Local\VellumSharedStateV1";

/// Maximum UTF-8 byte capacity for each fixed lyric line buffer.
pub const LINE_BUF_CAP: usize = 512;

/// Maximum number of per-word karaoke timings for the active line.
pub const MAX_ACTIVE_WORDS: usize = 32;

/// Per-word timing and highlight progress for the currently active lyric line.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ActiveWord {
    pub start_ms: u32,
    pub end_ms: u32,
    pub byte_start: u16,
    pub byte_len: u16,
    pub progress: f32,
}

/// Fixed-size `#[repr(C)]` lyric buffer stored inside [`VellumSharedPayload`].
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LyricLineBuf {
    pub len: u16,
    pub bytes: [u8; LINE_BUF_CAP],
}

impl Default for LyricLineBuf {
    fn default() -> Self {
        Self {
            len: 0,
            bytes: [0u8; LINE_BUF_CAP],
        }
    }
}

impl LyricLineBuf {
    /// Copies `text` into the fixed buffer, truncating cleanly on a UTF-8
    /// character boundary if `text.len() > LINE_BUF_CAP`.
    pub fn set_str(&mut self, text: &str) {
        let mut end = text.len().min(LINE_BUF_CAP);
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        self.bytes[..end].copy_from_slice(&text.as_bytes()[..end]);
        if end < LINE_BUF_CAP {
            self.bytes[end..].fill(0);
        }
        self.len = end as u16;
    }

    /// Reads the stored UTF-8 slice, returning `""` if the length or UTF-8
    /// bytes are invalid.
    pub fn as_str(&self) -> &str {
        let len = (self.len as usize).min(LINE_BUF_CAP);
        std::str::from_utf8(&self.bytes[..len]).unwrap_or("")
    }
}

/// Seqlock-protected payload inside [`VellumSharedState`].
///
/// Booleans and enums are stored as `u8` so a torn read before sequence
/// validation can never produce an invalid Rust `bool` or `enum` discriminant.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VellumSharedPayload {
    pub heartbeat_ms: u64,
    pub position_ms: u64,
    pub playing: u8,
    pub layout_mode: u8,
    pub overlay_visible: u8,
    pub interlude_active: u8,
    pub overall_opacity: f32,
    pub interlude_progress: f32,
    pub active_word_count: u32,
    pub enable_word_scale: u8,
    pub enable_word_borders: u8,
    pub enable_card_border: u8,
    pub invert_backdrop: u8,
    pub word_scale_factor: f32,
    pub palette_rgba: [[f32; 4]; 5],
    pub prev: LyricLineBuf,
    pub active: LyricLineBuf,
    pub romanized: LyricLineBuf,
    pub next1: LyricLineBuf,
    pub next2: LyricLineBuf,
    pub active_words: [ActiveWord; MAX_ACTIVE_WORDS],
}

impl Default for VellumSharedPayload {
    fn default() -> Self {
        Self {
            heartbeat_ms: 0,
            position_ms: 0,
            playing: 0,
            layout_mode: 0,
            overlay_visible: 1,
            interlude_active: 0,
            overall_opacity: 1.0,
            interlude_progress: 0.0,
            active_word_count: 0,
            enable_word_scale: 1,
            enable_word_borders: 1,
            enable_card_border: 1,
            invert_backdrop: 0,
            word_scale_factor: 1.25,
            palette_rgba: [
                [0.12, 0.14, 0.22, 0.92],
                [0.24, 0.18, 0.36, 0.92],
                [0.95, 0.95, 0.98, 1.0],
                [0.72, 0.76, 0.88, 0.85],
                [0.45, 0.78, 0.98, 1.0],
            ],
            prev: LyricLineBuf::default(),
            active: LyricLineBuf::default(),
            romanized: LyricLineBuf::default(),
            next1: LyricLineBuf::default(),
            next2: LyricLineBuf::default(),
            active_words: [ActiveWord::default(); MAX_ACTIVE_WORDS],
        }
    }
}

/// Top-level `#[repr(C)]` shared-memory structure.
///
/// `seq` follows standard seqlock semantics:
/// - Even `seq`: payload is consistent.
/// - Odd `seq`: writer is actively updating `payload`.
#[repr(C)]
pub struct VellumSharedState {
    pub seq: AtomicU64,
    pub payload: VellumSharedPayload,
}

impl Default for VellumSharedState {
    fn default() -> Self {
        Self {
            seq: AtomicU64::new(0),
            payload: VellumSharedPayload::default(),
        }
    }
}

impl VellumSharedState {
    /// Writes `next` into shared memory using seqlock ordering.
    ///
    /// # Safety
    /// Only one writer may call `write` concurrently on the same `VellumSharedState`.
    pub fn write(&self, next: &VellumSharedPayload) {
        let s = self.seq.load(Ordering::Relaxed);
        let odd = (s & !1).wrapping_add(1);
        self.seq.store(odd, Ordering::Release);
        fence(Ordering::Release);

        // SAFETY: Only a single writer is permitted, and `seq` is odd so readers
        // will discard any torn observation of `payload`.
        unsafe {
            let dst = (&raw const self.payload).cast_mut();
            std::ptr::write_volatile(dst, *next);
        }

        fence(Ordering::Release);
        self.seq.store(odd.wrapping_add(1), Ordering::Release);
    }

    /// Attempts a bounded lock-free seqlock read.
    ///
    /// Returns `Some(payload)` on a consistent snapshot, or `None` if the writer
    /// was continuously active across `max_spins` attempts.
    pub fn try_read(&self, max_spins: usize) -> Option<VellumSharedPayload> {
        for _ in 0..max_spins {
            let seq1 = self.seq.load(Ordering::Acquire);
            if seq1 & 1 != 0 {
                std::hint::spin_loop();
                continue;
            }
            fence(Ordering::Acquire);

            // SAFETY: `VellumSharedPayload` is `#[repr(C)]` and `Copy` with no
            // invalid bit patterns (booleans/enums are stored as `u8`).
            let snapshot = unsafe { std::ptr::read_volatile(&raw const self.payload) };

            fence(Ordering::Acquire);
            let seq2 = self.seq.load(Ordering::Acquire);
            if seq1 == seq2 {
                return Some(snapshot);
            }
            std::hint::spin_loop();
        }
        None
    }
}

/// Errors returned by Win32 shared-memory mapping operations.
#[derive(Debug)]
pub enum IpcError {
    InvalidName,
    Win32(windows::core::Error),
    NullView,
}

impl std::fmt::Display for IpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidName => write!(f, "shared-memory mapping name contains interior NUL"),
            Self::Win32(e) => write!(f, "Win32 shared-memory error: {e}"),
            Self::NullView => write!(f, "MapViewOfFile returned a null view"),
        }
    }
}

impl std::error::Error for IpcError {}

fn to_wide_null(name: &str) -> Result<Vec<u16>, IpcError> {
    if name.contains('\0') {
        return Err(IpcError::InvalidName);
    }
    Ok(name.encode_utf16().chain(std::iter::once(0)).collect())
}

struct MappedRegion {
    handle: HANDLE,
    view: NonNull<c_void>,
}

impl MappedRegion {
    fn state(&self) -> &VellumSharedState {
        // SAFETY: `view` is non-null, properly aligned (page-aligned from
        // MapViewOfFile), and sized to at least `size_of::<VellumSharedState>()`.
        unsafe { &*self.view.as_ptr().cast::<VellumSharedState>() }
    }
}

impl Drop for MappedRegion {
    fn drop(&mut self) {
        // SAFETY: `view` and `handle` were created together by Win32 mapping APIs.
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.view.as_ptr(),
            });
            let _ = CloseHandle(self.handle);
        }
    }
}

// SAFETY: `VellumSharedState` is `Sync` (atomic seqlock) and Win32 file-mapping
// handles/views are process-wide and safe to send across threads.
unsafe impl Send for MappedRegion {}
unsafe impl Sync for MappedRegion {}

/// Owner/writer handle for `Local\VellumSharedStateV1`.
pub struct SharedStateWriter {
    region: MappedRegion,
}

impl SharedStateWriter {
    /// Creates or opens the default `Local\VellumSharedStateV1` mapping with
    /// read/write access and initializes `seq` to 0 if newly created.
    pub fn create_default() -> Result<Self, IpcError> {
        Self::create_or_open(SHARED_STATE_MAPPING_NAME)
    }

    /// Creates or opens a named shared-memory mapping with read/write access.
    pub fn create_or_open(name: &str) -> Result<Self, IpcError> {
        let wide = to_wide_null(name)?;
        let size = std::mem::size_of::<VellumSharedState>();
        let size_high = ((size as u64) >> 32) as u32;
        let size_low = (size as u64 & 0xFFFF_FFFF) as u32;

        // SAFETY: `wide` is NUL-terminated and valid for the call duration.
        let handle = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                size_high,
                size_low,
                PCWSTR(wide.as_ptr()),
            )
            .map_err(IpcError::Win32)?
        };

        // SAFETY: `handle` is valid; mapping the entire `VellumSharedState`.
        let addr = unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size) };
        let Some(view) = NonNull::new(addr.Value) else {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Err(IpcError::NullView);
        };

        let region = MappedRegion { handle, view };
        // Ensure initial state is valid when freshly mapped (Win32 zero-initializes
        // new pagefile-backed mappings; writing default sets non-zero defaults like
        // palette and overlay_visible).
        region.state().write(&VellumSharedPayload::default());

        Ok(Self { region })
    }

    /// Publishes a new payload snapshot to shared memory.
    pub fn write(&self, payload: &VellumSharedPayload) {
        self.region.state().write(payload);
    }

    /// Reads back the current payload snapshot.
    pub fn try_read(&self, max_spins: usize) -> Option<VellumSharedPayload> {
        self.region.state().try_read(max_spins)
    }
}

/// Read-only consumer handle for `Local\VellumSharedStateV1`.
pub struct SharedStateReader {
    region: MappedRegion,
}

impl SharedStateReader {
    /// Opens the default `Local\VellumSharedStateV1` mapping for reading.
    pub fn open_default() -> Result<Self, IpcError> {
        Self::open(SHARED_STATE_MAPPING_NAME)
    }

    /// Opens a named shared-memory mapping for reading.
    pub fn open(name: &str) -> Result<Self, IpcError> {
        let wide = to_wide_null(name)?;
        let size = std::mem::size_of::<VellumSharedState>();

        // SAFETY: `wide` is NUL-terminated and valid for the call duration.
        let handle = unsafe {
            OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(wide.as_ptr()))
                .map_err(IpcError::Win32)?
        };

        // SAFETY: `handle` is valid; mapping `VellumSharedState` read-only.
        let addr = unsafe { MapViewOfFile(handle, FILE_MAP_READ, 0, 0, size) };
        let Some(view) = NonNull::new(addr.Value) else {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Err(IpcError::NullView);
        };

        Ok(Self {
            region: MappedRegion { handle, view },
        })
    }

    /// Attempts a lock-free seqlock read with bounded spins.
    pub fn try_read(&self, max_spins: usize) -> Option<VellumSharedPayload> {
        self.region.state().try_read(max_spins)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32};
    use std::sync::Arc;
    use std::thread;

    static NEXT_TEST_ID: AtomicU32 = AtomicU32::new(1);

    fn unique_mapping_name() -> String {
        let pid = std::process::id();
        let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
        format!(r"Local\VellumSharedStateTest_{pid}_{id}")
    }

    #[test]
    fn layout_and_alignment_invariants() {
        assert_eq!(std::mem::align_of::<VellumSharedState>(), 8);
        assert_eq!(std::mem::offset_of!(VellumSharedState, seq), 0);
        assert!(std::mem::size_of::<ActiveWord>() == 16);
        assert!(std::mem::size_of::<VellumSharedState>() < 8192);
    }

    #[test]
    fn lyric_line_buf_truncates_on_utf8_boundary() {
        let mut buf = LyricLineBuf::default();
        // 4-byte emoji repeated 200 times (800 bytes > 512)
        let s = "🎵".repeat(200);
        buf.set_str(&s);
        assert_eq!(buf.as_str().len(), LINE_BUF_CAP);
        assert!(buf.as_str().chars().all(|c| c == '🎵'));

        // 3-byte char repeated 171 times (513 bytes -> must truncate to 510)
        let s3 = "あ".repeat(171);
        buf.set_str(&s3);
        assert_eq!(buf.as_str().len(), 510);
        assert_eq!(buf.as_str().chars().count(), 170);
    }

    #[test]
    fn seqlock_returns_none_when_writer_locked_odd() {
        let state = VellumSharedState::default();
        state.seq.store(3, Ordering::Release);
        assert!(state.try_read(8).is_none());
        state.seq.store(4, Ordering::Release);
        assert!(state.try_read(8).is_some());
    }

    #[test]
    fn win32_shared_memory_roundtrip() {
        let name = unique_mapping_name();
        let writer = SharedStateWriter::create_or_open(&name).expect("create writer");
        let reader = SharedStateReader::open(&name).expect("open reader");

        let mut payload = VellumSharedPayload {
            heartbeat_ms: 123_456,
            position_ms: 42_000,
            playing: 1,
            layout_mode: 1,
            overall_opacity: 0.85,
            active_word_count: 1,
            ..Default::default()
        };
        payload.active.set_str("Never gonna give you up");
        payload.next1.set_str("Never gonna let you down");
        payload.active_words[0] = ActiveWord {
            start_ms: 41_500,
            end_ms: 42_500,
            byte_start: 0,
            byte_len: 5,
            progress: 0.5,
        };

        writer.write(&payload);
        let read_back = reader.try_read(16).expect("reader should read snapshot");
        assert_eq!(read_back, payload);
        assert_eq!(read_back.active.as_str(), "Never gonna give you up");
        assert_eq!(read_back.next1.as_str(), "Never gonna let you down");
    }

    #[test]
    fn seqlock_torn_read_safety_under_contention() {
        let name = unique_mapping_name();
        let writer = Arc::new(SharedStateWriter::create_or_open(&name).expect("create writer"));
        let reader = SharedStateReader::open(&name).expect("open reader");
        let done = Arc::new(AtomicBool::new(false));

        let writer_clone = Arc::clone(&writer);
        let done_clone = Arc::clone(&done);
        let handle = thread::spawn(move || {
            for i in 1u64..=10_000 {
                let mut p = VellumSharedPayload {
                    heartbeat_ms: i,
                    position_ms: i * 10,
                    playing: (i % 2) as u8,
                    ..Default::default()
                };
                p.active.set_str(&format!("line-{i}"));
                p.next1.set_str(&format!("next-{i}"));
                p.palette_rgba[0] = [i as f32, i as f32, i as f32, 1.0];
                writer_clone.write(&p);
            }
            done_clone.store(true, Ordering::Release);
        });

        let mut observed = 0usize;
        while !done.load(Ordering::Acquire) {
            if let Some(snap) = reader.try_read(64) {
                if snap.heartbeat_ms > 0 {
                    assert_eq!(snap.position_ms, snap.heartbeat_ms * 10);
                    assert_eq!(snap.playing, (snap.heartbeat_ms % 2) as u8);
                    assert_eq!(snap.active.as_str(), format!("line-{}", snap.heartbeat_ms));
                    assert_eq!(snap.next1.as_str(), format!("next-{}", snap.heartbeat_ms));
                    assert_eq!(snap.palette_rgba[0][0], snap.heartbeat_ms as f32);
                    observed += 1;
                }
            }
        }
        handle.join().expect("writer thread panicked");

        let final_snap = reader.try_read(64).expect("final read");
        assert_eq!(final_snap.heartbeat_ms, 10_000);
        assert!(observed > 0, "expected at least one concurrent observation");
    }
}
