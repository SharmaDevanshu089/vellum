<div align="center">

# Vellum

**A zero-focus-stealing Windows gaming lyrics overlay built in Rust — pairing Apple Music Lyrics motion craft with a native Direct3D 11 + Direct2D + DirectComposition footprint.**

[![CI](https://github.com/SharmaDevanshu089/vellum/actions/workflows/ci.yml/badge.svg)](https://github.com/SharmaDevanshu089/vellum/actions/workflows/ci.yml)
[![Release](https://github.com/SharmaDevanshu089/vellum/actions/workflows/release.yml/badge.svg)](https://github.com/SharmaDevanshu089/vellum/releases/tag/v0.1.0)
[![Latest Release](https://img.shields.io/github/v/release/SharmaDevanshu089/vellum?color=1db954&label=download)](https://github.com/SharmaDevanshu089/vellum/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

[Watch 1080p Gameplay Demo](https://github.com/SharmaDevanshu089/vellum/releases/download/v0.1.0/vellum-demo.mp4) · [Download Windows Release](https://github.com/SharmaDevanshu089/vellum/releases/latest) · [Architecture Deep Dive](docs/ARCHITECTURE.md)

<br/>

[![Vellum Live In-Game Overlay over Forza Horizon (click to watch 1080p demo video)](docs/media/gameplay-forza.png)](https://github.com/SharmaDevanshu089/vellum/releases/download/v0.1.0/vellum-demo.mp4)

*Live synced Hindi + romanized lyrics rendering in Borderless HUD mode during gameplay at 180 km/h — click the image to watch the [51s 1080p demo video (`vellum-demo.mp4`)](https://github.com/SharmaDevanshu089/vellum/releases/download/v0.1.0/vellum-demo.mp4).*

</div>

---

## Why Vellum?

Most desktop lyric overlays keep a Chromium/Electron/WebView2 renderer resident in RAM all the time and struggle with multi-script typography, timeline drift, or clunky positioning in games.

**Vellum separates runtime rendering from configuration (`Steam-style Dual-Phase Lifecycle`):**
- **Gameplay Daemon (`vellum.exe --daemon`):** Pure native **Win32 + D3D11 + Direct2D + DirectWrite (`IDWriteFactory5`) + DirectComposition** (~5 MB binary, ~53 MB working set, **0 `msedgewebview2.exe` processes**).
- **On-Demand Companion (`vellum.exe --ui`):** **Tauri v2 + Svelte 5** glassmorphic control center spawned only when launched or when user attention is required. Closing `[✕]` exits `--ui` completely and frees all WebView2 memory while the native overlay keeps running.
- **Kinetic Typography Without Jitter:** `DWRITE_LINE_SPACING_METHOD_UNIFORM` locks vertical baselines while active words smoothly scale to **1.25×**, expand adjacent space gaps so characters never overlap, crossfade seamlessly across words so line width stays steady, and crisp `0.9 px` dark borders keep white text readable over bright game scenes.

---

## Gallery & Walkthrough

### In-Game Unlock, Drag & 8-Way Resize
Press `Ctrl+Shift+L` anytime (or click **Unlock & Drag** in Companion) to reveal the floating mini-toolbar (`Layout`, `Size`, `-50ms`, `+50ms`, `Opacity`, `Settings`, `Lock`) and 8-direction corner/edge resize grips right over your game.

![Vellum Unlock Mode & Live Resize over Forza Horizon](docs/media/overlay-unlock-game.png)

### Vellum Companion Control Center (Tauri v2 + Svelte 5)

| Home & Extracted Palette | Visuals, Size & Toggles |
| :---: | :---: |
| ![Vellum Companion Home View](docs/media/companion-home.png) | ![Vellum Companion Visuals View](docs/media/companion-visuals.png) |
| **Home:** Live track, romanized lyric preview, k-means 5-color palette, and `"Safe to Close"` banner | **Visuals & Timing:** Layout A/B cards, opacity, sync offset, Compact/Balanced/Theater sizes, `1.25×` scale & toggles |

| Sources & Spotify PKCE Wizard | Global Shortcuts |
| :---: | :---: |
| ![Vellum Companion Sources View](docs/media/companion-sources.png) | ![Vellum Companion Shortcuts View](docs/media/companion-shortcuts.png) |
| **Playback Sources:** Zero-config Windows GSMTC default + step-by-step Spotify PKCE guide | **Global Shortcuts:** System-wide Win32 hotkeys & built-in daemon bindings |

---

## Key Features

### Visual Craft & Customization
- **Two Native Render Layouts:**
  - **Layout A — Frosted Mesh Card:** Custom HLSL pixel shader (`liquid_mesh.hlsl`) animating 5 album-palette orbs with rounded SDF corners and optional `1.25 px` specular glass rim.
  - **Layout B — Borderless Floating HUD:** Zero-box transparent surface with controllable drop shadow (`shadow_intensity`, low `25%` default) for minimal HUD footprint.
- **Fine-Grained Real-Time Toggles & Sliders (30 Hz UI throttle + 350 ms debounced save):**
  - **Current Word Scale Pop** (`1.00×`–`1.45×`, default `1.25×`) with baseline locking and crossfaded word spacing
  - **Word Contrast Borders** (`0.9 px` dark contrast rim on active word only)
  - **Kinetic Inter-Line Glide** (30 ms staggered critically damped spring cascade)
  - **Depth-of-Field Gaussian Blur** (`CLSID_D2D1GaussianBlur`) on past/upcoming lines
  - **Shadow & Glow Intensity**, **Overall Opacity**, **Card Specular Border**, **Album-Adaptive Colors** (off by default for neutral crispness), **Auto-Fade When Paused**, **Word-Level Karaoke Sweep**, **Romanization**, and **Interlude Breathing Dots** (`• • •`)
  - **Live Overlay Size & Scale:** **Compact (`460×210`)**, **Balanced (`560×260`)**, **Theater (`720×340`)**, or Width/Height sliders (`340–1100 × 160–560 px`) with proportional `ui_scale` typography.

### Playback Sync & Multi-Provider Lyrics
- **Windows GSMTC (Zero-Config Default):** Dedicated WinRT MTA thread prioritizing Spotify Desktop (`Spotify.exe` / Microsoft Store), using Windows `LastUpdatedTime()` timeline extrapolation + 60 fps `ClockExtrapolator` for sub-frame smoothness even with sparse GSMTC updates.
- **Spotify Web API PKCE (Optional Precision Sync):** OAuth2 PKCE S256 via `http://127.0.0.1:8888/callback` (Windows Credential Manager token storage) with automatic GSMTC fallback on HTTP 429 rate limits, expired tokens, or lapsed Premium.
- **Multi-Provider Word Sync:**
  1. Opt-in Spotify `color-lyrics` (using optional user-supplied `sp_dc` cookie in Credential Manager)
  2. [LRCLIB](https://lrclib.net) (normalized title matching; YAML word-sync → Enhanced LRC → Standard LRC → Plain/Instrumental)
  3. Automatic **NetEase YRC** word-timing upgrade when LRCLIB lacks word timestamps (plus weighted `60–420 ms/char` sweep fallback)
- **Offline Multi-Script Romanization:** Lazy-loaded **Japanese** Kanji/Kana (`lindera` `embed-ipadic` + `wana_kana`), **Chinese** Pinyin (`pinyin`), **Korean** Hangul Revised Romanization, **Devanagari**, and **Cyrillic** (`any_ascii`).
- **SQLite Cache:** `%LOCALAPPDATA%\Vellum\cache\vellum.db` with 24 h negative-hit TTL and per-track timing offsets.

### Mode B: Optional Exclusive-Fullscreen Hook (`vellum_overlay_hook.dll`)
- Optional `hudhook` DX9 / DX11 / DX12 / OpenGL3 renderer reading lock-free shared memory (`Local\VellumSharedStateV1`, `AtomicU64` seqlock).
- Includes per-process allowlist management and an opt-in **Auto-inject into current large game in focus** checkbox.

> **Anti-Cheat Safety Warning:** Never inject DLLs into games protected by kernel or user-mode anti-cheat. Mode B is opt-in, never injects globally without explicit allowlisting/risk acknowledgement, and enforces a hardcoded anti-cheat blocklist (`vgc.exe`, `EasyAntiCheat.exe`, `BEService.exe`, `BattlEye`, `FACEIT`, `GameGuard`, etc.). Prefer **Mode A** with Borderless Windowed mode for multiplayer/competitive titles.

---

## Spotify Developer Setup (Optional PKCE Mode)

Windows GSMTC works out of the box with zero configuration. If you want direct Spotify Web API sync:
1. Ensure your account has an active **Spotify Premium** subscription (required by Spotify's February 2026 Web API Developer Mode rules; Development Mode apps are limited to 5 allowlisted users).
2. Create an app in the [Spotify Developer Dashboard](https://developer.spotify.com/dashboard) and add your account email under **User Management**.
3. Under **Redirect URIs**, add the exact loopback URL:
   ```text
   http://127.0.0.1:8888/callback
   ```
   *(Do **not** use `localhost` — Spotify requires `127.0.0.1`.)*
4. Paste the **Client ID** into **Sources & Spotify** inside Vellum Companion and click **Connect with Spotify**.

---

## Default Global Hotkeys

Registered system-wide by `--daemon` (`MOD_NOREPEAT` + non-focus-stealing):

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+Shift+L` | Toggle Unlock / Lock mode (8-way resize grips + mini-toolbar) |
| `Ctrl+Shift+,` | Open or focus Vellum Companion (`--ui`) |
| `Ctrl+Shift+M` | Toggle Layout A (Frosted Mesh Card) ↔ Layout B (Borderless HUD) |
| `Ctrl+Shift+[` | Nudge lyric sync earlier (`-50 ms`) |
| `Ctrl+Shift+]` | Nudge lyric sync later (`+50 ms`) |

---

## Repository Structure

```text
vellum/
├── .github/workflows/
│   ├── ci.yml                # Windows CI: UI check/build + cargo check/clippy/test
│   └── release.yml           # Automated tag/dispatch release packaging + SHA256SUMS
├── crates/
│   ├── ipc-shared/           # #[repr(C)] AtomicU64 seqlock payload (Local\VellumSharedStateV1)
│   ├── core/                 # GSMTC, Spotify PKCE, LRCLIB/NetEase/color-lyrics, SQLite cache,
│   │                         # k-means palette, multi-script romanizer, Named Pipe IPC, logging
│   ├── app/                  # vellum.exe (--daemon D3D11/D2D/DWrite/DComp + --ui Tauri v2)
│   └── overlay-hook/         # Optional Mode B hudhook cdylib + anti-cheat guardrails
├── ui/                       # Svelte 5 + TypeScript + Vite Companion UI
└── docs/
    ├── ARCHITECTURE.md       # Deep-dive systems & graphics documentation
    └── media/                # Showcase screenshots (gameplay + Companion UI)
```

---

## Data, Cache & Logs

All persistent state stays cleanly scoped under Windows AppData (delete these after quitting Vellum from the tray for a clean first-run reset):

- **Settings:** `%LOCALAPPDATA%\Vellum\settings.json`
- **Lyrics Cache:** `%LOCALAPPDATA%\Vellum\cache\vellum.db`
- **Logs (2 MB capped + panic hook):** `%LOCALAPPDATA%\Vellum\logs\vellum.log`
- **Companion WebView2 Profile:** `%LOCALAPPDATA%\com.vellum.app\`
- **Credentials (optional PKCE / `sp_dc`):** Windows Credential Manager (`Vellum` / `vellum`)

---

## Building from Source

### Prerequisites
- Windows 10/11 (x64) with **Microsoft Edge WebView2 Runtime** (pre-installed on Windows 11)
- **Rust** (`stable-x86_64-pc-windows-msvc`, 1.85+)
- **Visual Studio Build Tools / C++ Desktop Development** + Windows 10/11 SDK
- **Node.js** (20+) and `npm`

### Build, Lint & Test
```powershell
# 1. Build the Svelte 5 Companion UI (required before compiling vellum)
npm --prefix ui ci
npm --prefix ui run check
npm --prefix ui run build

# 2. Check, lint, and run all 59 workspace unit tests
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 3. Build optimized release binaries
cargo build --workspace --release
```

Outputs: `target\release\vellum.exe` and `target\release\vellum_overlay_hook.dll`. Automated pre-built Windows binaries are also published via [GitHub Releases](https://github.com/SharmaDevanshu089/vellum/releases) on every `v*` tag.

---

## Architecture & Engineering Notes

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for details on the Steam-style process split, DirectWrite uniform baseline locking, cross-thread `SetWindowPos` deadlock elimination, split reader/writer Named Pipe protocol, and seqlock shared memory layout.

---

## License & Attribution

Licensed under the [MIT License](LICENSE). See [NOTICE](NOTICE) for open-source inspirations and attributions (`ijuice-j/lyrics-upfront`, `veeenu/hudhook`, `RobsHs/spotify-lyrics-overlay`).
