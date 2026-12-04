# Vellum

A high-performance, zero-focus-stealing Windows desktop gaming lyrics overlay written in Rust. Vellum pairs **Apple Music Lyrics** visual craft (liquid mesh shader, depth-of-field Gaussian blur, per-word karaoke luminance sweeps, critically damped spring motion) with an **RTSS-tier native runtime footprint** (~15–25 MB RAM, zero `msedgewebview2.exe` during gameplay).

---

## Architecture: Steam-Style Dual-Phase Lifecycle

Vellum ships as a single executable (`vellum.exe`) with two cleanly separated runtime phases communicating over a length-prefixed Named Pipe (`\\.\pipe\vellum-control`):

1. **Overlay Daemon (`vellum.exe --daemon`)**
   - Pure native **Win32 + Direct3D 11 + Direct2D + DirectWrite + DirectComposition** (`DXGI_ALPHA_MODE_PREMULTIPLIED`).
   - Runs continuously with **zero WebView2** initialized.
   - Hosts the native System Tray icon, `RegisterHotKey` global shortcuts, `vellum-core` playback/lyrics engine, and the lock-free `Local\VellumLyricStateV1` shared-memory seqlock publisher.
2. **Companion Window (`vellum.exe --ui`, default when launched from Start Menu / Taskbar)**
   - Sleek **Tauri v2 + Svelte 5** desktop control center with a custom frameless glassmorphic titlebar, live playback/palette diagnostics, onboarding & Spotify PKCE wizard, visual tuning sliders, hotkey config, and Mode B `.exe` allowlist controls.
   - **Auto-Pop on Attention Needed:** If onboarding is incomplete or an actionable error occurs (e.g., Spotify token expired or lapsed Premium), the daemon automatically pops the Companion UI (with a fullscreen-game check + clickable tray notification so competitive gameplay is never violently alt-tabbed).
   - **Safe to Close:** Once healthy, the Home view displays an **"Everything Ready — Safe to Close"** notice. Closing (`✕`) exits only the `--ui` process, tearing down all `msedgewebview2.exe` processes back to `0 MB` while `--daemon` continues uninterrupted.
   - **Clean Exit:** Selecting **Quit Vellum** in either the System Tray context menu or the Companion titlebar menu cleanly shuts down the daemon, removes the tray icon, checkpoints SQLite, and exits.

---

## Workspace Layout

```text
vellum/
├── crates/
│   ├── ipc-shared/     # Lock-free Win32 Shared Memory seqlock structs (Local\VellumLyricStateV1)
│   ├── core/           # GSMTC + Spotify PKCE + clock extrapolator, LRCLIB + parsers,
│   │                   # SQLite cache, k-means palette extractor, romanization, Named Pipe IPC
│   ├── app/            # vellum.exe (--daemon native D3D11/D2D/DWrite/DComp + --ui Tauri v2)
│   └── overlay-hook/   # Optional Mode B hudhook cdylib (DX9/DX11/DX12/OpenGL3) + anti-cheat guardrails
└── ui/                 # Svelte 5 + TypeScript + Vite Companion UI
```

---

## Visual Modes & Motion

- **Layout A — Frosted Mesh Card:** Custom D3D11 HLSL pixel shader (`crates/app/shaders/liquid_mesh.hlsl`) driving 5 animated album-palette orbs with smooth crossfading, rounded SDF clipping, subtle specular rim, and automatic edge-preserving contrast.
- **Layout B — Borderless Floating HUD:** Ultra-clean transparent typography with dark luminance shadow and ambient album-accent bloom for minimal HUD coverage.
- **Typography & Kinetic Motion:**
  - `IDWriteFactory5` multi-script layout with native Windows font fallback (Latin, CJK, Hangul, Devanagari, Cyrillic, emoji).
  - Exact analytical **critically damped spring** stack (`CriticallyDampedSpring`) for overshoot-free line transitions.
  - Distance-based **depth-of-field Gaussian blur** (`CLSID_D2D1GaussianBlur`) and opacity falloff on inactive lines.
  - Per-word feathered `ID2D1LinearGradientBrush` karaoke sweep with subtle micro-lift, plus 3 breathing interlude dots during instrumental breaks (`> 5s`).

---

## Playback Sources & Spotify PKCE Setup

Vellum supports two playback sources with automatic fallback:

1. **Windows Media Session (GSMTC) — Zero-Config Default**
   - Uses `GlobalSystemMediaTransportControlsSessionManager` on a dedicated WinRT MTA worker thread with 60 fps `ClockExtrapolator` drift smoothing. Works immediately with Spotify Desktop, Apple Music, Tidal, YouTube Music, and browsers.
2. **Spotify Web API (PKCE OAuth2) — Optional Precision Sync**
   - Uses `127.0.0.1` loopback PKCE S256 (tokens stored in Windows Credential Manager via `keyring`) with adaptive polling and automatic fallback to GSMTC on `429` rate limits or auth expiration.
   - **Setup Walkthrough (`developer.spotify.com/dashboard`):**
     1. Ensure your Spotify account has an active **Spotify Premium** subscription (required by Spotify's February 2026 Web API Developer Mode policy; Development Mode apps are also limited to 5 allowlisted users).
     2. Create an app in the [Spotify Developer Dashboard](https://developer.spotify.com/dashboard).
     3. Under **Redirect URIs**, add the exact loopback URI:
        ```text
        http://127.0.0.1:8888/callback
        ```
        *(Do **not** use `localhost` — Spotify requires explicit `127.0.0.1` loopback URIs.)*
     4. Copy your **Client ID** into Vellum's **Onboarding / Sources** view and click **Connect with Spotify**.

---

## Lyrics, Romanization & Local Cache

- **Providers:** Queries [LRCLIB](https://lrclib.net) with track normalization (stripping `- Remastered`, `(feat. ...)`, `[Live]`) and supports YAML word-sync, Enhanced LRC (`<mm:ss.xx>`), standard LRC, plain lyrics, and `[au: instrumental]`.
- **Romanization:** Lazy-loaded offline transliteration for Japanese Kanji/Kana (`lindera` + `wana_kana`), Chinese Pinyin (`pinyin`), Korean Hangul Revised Romanization, Devanagari, and Cyrillic (`any_ascii`).
- **Cache:** Local SQLite database at `%LOCALAPPDATA%\Vellum\cache\vellum.db` storing fetched lyrics (with 24h TTL negative caching), romanized lines, and per-track timing offsets.

---

## Mode B: Exclusive Fullscreen Hook (`vellum_hook.dll`)

For legacy **Exclusive Fullscreen** single-player games where Mode A (layered DirectComposition) cannot composite on top, Vellum includes an optional `hudhook` DX9/DX11/DX12/OpenGL3 DLL (`vellum-overlay-hook`) reading `Local\VellumLyricStateV1`.

> **Anti-Cheat Safety Warning:** DLL injection into processes protected by kernel or user-mode anti-cheat can trigger account bans. Vellum **never** injects globally, ships with a hardcoded anti-cheat blocklist (`vgc.exe`, `EasyAntiCheat.exe`, `BEService.exe`, `BattlEye`, `FACEIT`, `GameGuard`, etc.), and requires explicit per-process `.exe` allowlisting and risk acknowledgement in the Companion UI.

---

## Default Global Hotkeys

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+Shift+L` | Toggle Unlock mode (drag, resize, and native mini-toolbar) |
| `Ctrl+Shift+,` | Open or focus the Companion window (`--ui`) |
| `Ctrl+Shift+M` | Cycle Layout A (Frosted Mesh Card) / Layout B (Borderless HUD) |
| `Ctrl+Shift+[` | Nudge lyric timing earlier (`-50ms`) |
| `Ctrl+Shift+]` | Nudge lyric timing later (`+50ms`) |

---

## Building from Source

### Prerequisites
- Windows 10/11 (x64) with **Microsoft Edge WebView2 Runtime** (pre-installed on Windows 11)
- **Rust** (`stable-x86_64-pc-windows-msvc`, 1.85+)
- **Visual Studio Build Tools / C++ Desktop Development** + Windows 10/11 SDK
- **Node.js** (20+) and `npm`

### Build & Test
```powershell
# 1. Build the Svelte 5 Companion UI (required before compiling vellum)
npm --prefix ui install
npm --prefix ui run check
npm --prefix ui run build

# 2. Check, lint, and run all workspace unit tests
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 3. Build optimized release binaries (vellum.exe + vellum_overlay_hook.dll)
cargo build --workspace --release
```

The release binaries will be emitted to `target\release\vellum.exe` and `target\release\vellum_overlay_hook.dll`.

---

## License & Attribution

Licensed under the [MIT License](LICENSE). See [NOTICE](NOTICE) for open-source attributions.
