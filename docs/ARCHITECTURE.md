# Vellum Architecture & Engineering Deep Dive

Vellum is designed around one constraint: **render Apple Music-grade animated lyrics over live DX11/DX12/Vulkan/OpenGL games without stealing focus, dropping frames, or keeping a Chromium/WebView2 process resident in memory.**

---

## 1. Steam-Style Dual-Phase Process Model

A single executable (`vellum.exe`, ~5.1 MB) hosts both runtime phases via CLI dispatch (`crates/app/src/main.rs`):

```mermaid
flowchart LR
  Launcher["vellum.exe (Launcher)"] -->|Spawns if Local\VellumDaemonMutex free| Daemon["vellum.exe --daemon"]
  Launcher -->|Acquires Local\VellumUiMutex| UI["vellum.exe --ui (Tauri v2 + WebView2)"]
  Daemon <-->|"\\\\.\\pipe\\vellum-control (u32 len + JSON)"| UI
  Daemon -->|"Local\\VellumSharedStateV1 (AtomicU64 Seqlock)"| Hook["vellum_overlay_hook.dll (Mode B)"]
```

| Phase | Process Stack | Memory Profile | Lifecycle |
| :--- | :--- | :--- | :--- |
| **`--daemon`** | Win32 `WS_POPUP`, D3D11, Direct2D 1.1, DirectWrite 3 (`IDWriteFactory5`), DirectComposition, Tokio, `vellum-core` | ~53 MB working set, **0** `msedgewebview2.exe` processes | Continuous; runs system tray, hotkeys, playback/lyrics engine, and GPU overlay |
| **`--ui`** | Tauri v2 + Svelte 5 Companion Window | WebView2 spawned **only while configuring** | Opened from Start Menu, `Ctrl+Shift+,`, tray, or auto-pop; closing `[✕]` exits `--ui` immediately (`0 MB` UI footprint restored) |

### Why `--ui` ↔ `--daemon` Stays Responsive Under Rapid Dragging
- **Split Full-Duplex Pipe Tasks (`ipc_pub.rs`, `settings_ui.rs`):** Both server and client split the Named Pipe into dedicated `reader` and `writer` `tokio::spawn` tasks (`while let Ok(Some(...)) = read_frame(...)`), because `AsyncReadExt::read_exact` inside `tokio::select!` is not cancel-safe and would otherwise drop partial frames when 5 Hz `StateSnapshot` broadcasts arrive.
- **UI Throttle + Daemon Debounce (`App.svelte`, `main.rs`):** Continuous sliders throttle outgoing IPC commands to 33 ms (~30 Hz) while keeping local UI responsive at 60+ fps. The daemon applies changes in memory immediately (`<1 ms`), suppresses redundant `SettingsUpdated` echoes back to `--ui`, and coalesces `%LOCALAPPDATA%\Vellum\settings.json` disk writes to 350 ms after the last edit.
- **Single-Thread Win32 Ownership (`window.rs`):** Bounds updates requested by `--ui` write `SharedOverlayState::pending_bounds` and signal `wakeup_event`, so only the Win32 window-owning thread executes `SetWindowPos` — avoiding cross-thread `WM_WINDOWPOSCHANGING` / `WM_SIZE` deadlocks.

---

## 2. Mode A Native GPU Rendering Pipeline

`crates/app/src/overlay/` builds a swapchain composition pipeline without DWM window chrome (`WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST`):

1. **D3D11 + DXGI Composition SwapChain (`gpu.rs`):**
   - `DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL` with `DXGI_ALPHA_MODE_PREMULTIPLIED` and `DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT`.
   - Redundant `ResizeBuffers` calls are skipped when `(width, height, dpi)` match the active backbuffer.
2. **HLSL Liquid Mesh Shader (`shaders/liquid_mesh.hlsl`):**
   - Compiled at startup with `D3DCompile` (`vs_5_0` / `ps_5_0`).
   - Layout A (`FrostedMeshCard`) draws 5 smooth noise/Lissajous palette orbs with rounded-rectangle SDF clipping and adaptive luminance contrast compression; Layout B (`BorderlessHud`) clears to pure transparent alpha (`0, 0, 0, 0`).
3. **Direct2D + DirectWrite Layer (`renderer.rs`, `typography.rs`):**
   - `ID2D1DeviceContext` binds the DXGI swapchain surface (`EndDraw` is always paired inside a scoped closure even on draw error; device/target errors automatically recreate `GpuContext` + `OverlayRenderer`).
   - `IDWriteFactory5` provides native Windows multi-script fallback (Latin, Devanagari, Kanji/Kana, Hanzi, Hangul, Cyrillic, emoji).
   - **Uniform Line Metrics (`DWRITE_LINE_SPACING_METHOD_UNIFORM`):** Line height (`1.38 × font_size`) and baseline (`1.06 × font_size`) are locked on the `IDWriteTextFormat` so scaling the active word (`1.25×`) never shifts baseline position or inter-line vertical gaps.
   - **Word Reflow + Contrast Rim (`typography.rs`, `renderer.rs`):** `apply_active_word_scale` applies `SetFontSize` to the active `DWRITE_TEXT_RANGE` and widens flanking spaces proportionally (`1.0 + (word_scale - 1.0) × 0.75`). Active words crossfade smoothly (`1.0 - e^(-16 dt)`) across adjacent tokens, render a `0.9 px` dark contrast border + `0.52 α` lit interior fill (preventing dark glyph interiors on unsung spans), and sweep via a feathered `ID2D1LinearGradientBrush`.
   - **Kinetic Springs & Idle Pacing (`typography.rs`, `window.rs`):** Line advances trigger a 30 ms staggered critically damped spring cascade (`CriticallyDampedSpring`) with depth-of-field Gaussian blur (`CLSID_D2D1GaussianBlur`). When settled/idle, `MsgWaitForMultipleObjectsEx` sleeps with `INFINITE` timeout until woken by a Named Pipe event or Windows hotkey.

---

## 3. Playback Sync & Multi-Provider Lyrics Engine

### Timeline Extrapolation (`crates/core/src/playback/`)
- **Windows GSMTC (`gsmtc.rs`):** Dedicated WinRT MTA thread (`RoInitialize(RO_INIT_MULTITHREADED)`) polling every 250 ms and prioritizing Spotify sessions (`Spotify.exe` / Store AUMIDs). Because Spotify Desktop updates `GetTimelineProperties()` sparsely, `adjust_position_with_last_updated` extrapolates elapsed milliseconds from Windows FILETIME `LastUpdatedTime()` when `PlaybackStatus == Playing`, then passes samples into `ClockExtrapolator` for 60 fps sub-frame interpolation (smoothing <150 ms drift and snapping ≥900 ms seeks).
- **Spotify Web API PKCE (`spotify.rs`):** OAuth2 PKCE S256 via `http://127.0.0.1:8888/callback` with tokens persisted in Windows Credential Manager (`keyring`). Automatically falls back to GSMTC on HTTP 429 exhaustion, expired auth, or lapsed Premium (Feb 2026 Spotify policy), raising a fullscreen-safe `AttentionReason` if user action is needed.

### Lyrics Providers, Caching & Romanization (`crates/core/src/lyrics/`, `romanize.rs`)
1. **Opt-in Spotify `color-lyrics` (`spotify_lyrics.rs`):** Used when a user supplies an optional `sp_dc` cookie (stored in Windows Credential Manager) and track ID is known.
2. **LRCLIB (`lrclib.rs`):** Queries normalized metadata (`normalize_title` strips `- Remastered`, `(feat. ...)`, `[Live]`) with preference order: YAML word-sync → Enhanced LRC (`<mm:ss.xx>`) → Standard LRC → Plain / Instrumental.
3. **NetEase YRC Word-Sync Upgrade (`netease.rs`):** When `enable_word_sync_providers` is enabled and LRCLIB only provides line-level timing (or misses), fetches word-level YRC timestamps; otherwise `word_timing.rs` generates weighted character-duration timings (`60–420 ms/char`).
4. **Offline Romanization & Persistence (`romanize.rs`, `cache.rs`):**
   - Non-Latin lines are detected via `unicode-script` and romanized offline: lazy-loaded `lindera` (`embed-ipadic`) + `wana_kana` for Japanese Kanji/Kana, `pinyin` for Chinese, pure-Rust Revised Romanization for Hangul, transliteration for Devanagari, and `any_ascii` for Cyrillic/Greek/Arabic.
   - Cached in `%LOCALAPPDATA%\Vellum\cache\vellum.db` (`rusqlite`), including 24 h negative caching for not-found tracks and per-track timing offsets.

---

## 4. Mode B Lock-Free Hook (`crates/ipc-shared/`, `crates/overlay-hook/`)

For legacy Exclusive Fullscreen single-player games where Win32 layered composition cannot overlay the swapchain:

- **Shared Memory Seqlock (`ipc-shared`):** `Local\VellumSharedStateV1` stores `VellumSharedPayload` (`#[repr(C)]`) guarded by an `AtomicU64` sequence counter (odd during write, even when consistent). The DLL hook never acquires locks or allocates inside `Present`.
- **Guardrails (`guardrails.rs`, `injector.rs`):**
  - Never injects globally (`AllowlistPolicy` requires explicit risk acknowledgement and allowlist membership).
  - Enforces a hardcoded anti-cheat blocklist (`vgc.exe`, `vgtray.exe`, `EasyAntiCheat*.exe`, `BEService*.exe`, `BattlEye`, `FACEIT`, `GameGuard`, etc.) before touching OS handles.
  - Optional Companion toggle (**Auto-inject into current large game in focus**) checks foreground window dimensions (`≥ 85%` of screen size) + `QueryFullProcessImageNameW` + anti-cheat blocklist before calling `hudhook` DX9/DX11/DX12/OpenGL3 injection.

---

## 5. Logging & Diagnostics (`crates/core/src/logging.rs`)

- Single-line `tracing` file appender writing to `%LOCALAPPDATA%\Vellum\logs\vellum.log` (automatically rotated to `vellum.log.prev` on startup when exceeding `2 MB`).
- Global `std::panic::set_hook` records panic file/line/message into `vellum.log` for post-mortem diagnostics.
