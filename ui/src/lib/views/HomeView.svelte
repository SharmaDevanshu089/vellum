<script lang="ts">
  import type {
    AttentionReason,
    LayoutMode,
    NavTab,
    OverlaySnapshot,
    VellumSettings,
  } from '../types';
  import { closeToOverlay } from '../tauri';

  interface Props {
    snapshot: OverlaySnapshot;
    settings: VellumSettings;
    connected: boolean;
    attention: AttentionReason | null;
    launchReason: string | null;
    onUpdateSettings: (next: VellumSettings) => void;
    onAdjustOffset: (deltaMs: number) => void;
    onNavigate: (tab: NavTab) => void;
    onReconnectSpotify: () => void;
    onSwitchToGsmtc: () => void;
    onDismissAttention: () => void;
  }

  let {
    snapshot,
    settings,
    connected,
    attention,
    launchReason,
    onUpdateSettings,
    onAdjustOffset,
    onNavigate,
    onReconnectSpotify,
    onSwitchToGsmtc,
    onDismissAttention,
  }: Props = $props();

  const activeAttention = $derived(attention ?? snapshot.attention);

  const hasSpotifyDisconnect = $derived.by(() => {
    if (
      activeAttention?.reason === 'spotify_auth_required' ||
      activeAttention?.reason === 'spotify_token_expired'
    ) {
      return true;
    }
    if (
      launchReason &&
      (launchReason.includes('spotify') || launchReason.includes('auth') || launchReason.includes('token'))
    ) {
      return true;
    }
    if (
      snapshot.source === 'spotify_pkce' &&
      (snapshot.source_status.status === 'error' || snapshot.source_status.status === 'disconnected')
    ) {
      return true;
    }
    return false;
  });

  const recoveryInfo = $derived.by(() => {
    if (activeAttention?.reason === 'spotify_auth_required') {
      return {
        title: 'Spotify Authorization Required',
        body: 'Connect your Spotify account via PKCE or switch to Windows GSMTC for zero-config media detection.',
        kind: 'spotify' as const,
      };
    }
    if (activeAttention?.reason === 'spotify_token_expired') {
      return {
        title: 'Spotify Session Expired',
        body: 'Your Spotify access token expired or was revoked. Re-authenticate with one click or fall back to Windows GSMTC.',
        kind: 'spotify' as const,
      };
    }
    if (activeAttention?.reason === 'hook_injection_failed') {
      return {
        title: `Mode B Hook Failed (${activeAttention.process_name})`,
        body: activeAttention.message || 'Falling back to Mode A Windows Compositor overlay.',
        kind: 'hook' as const,
      };
    }
    if (activeAttention?.reason === 'game_allowlist_prompt') {
      return {
        title: `Fullscreen Game Detected: ${activeAttention.process_name}`,
        body: `Process PID ${activeAttention.pid} is running. Review Mode B Allowlist if you want in-process DX11/DX12 injection.`,
        kind: 'allowlist' as const,
      };
    }
    if (activeAttention?.reason === 'lyrics_not_found') {
      return {
        title: 'No Synced Lyrics Found',
        body: 'The active track has no synced timestamps in the lyric providers yet.',
        kind: 'info' as const,
      };
    }
    if (hasSpotifyDisconnect) {
      const msg =
        snapshot.source_status.status === 'error'
          ? snapshot.source_status.message
          : 'Spotify Web API is disconnected. Reconnect PKCE or switch to Windows GSMTC.';
      return {
        title: 'Spotify Connection Interrupted',
        body: msg,
        kind: 'spotify' as const,
      };
    }
    return null;
  });

  function stopToCss(stop: [number, number, number, number]): string {
    const r = Math.round(Math.min(1, Math.max(0, stop[0])) * 255);
    const g = Math.round(Math.min(1, Math.max(0, stop[1])) * 255);
    const b = Math.round(Math.min(1, Math.max(0, stop[2])) * 255);
    const a = Math.min(1, Math.max(0.15, stop[3]));
    return `rgba(${r}, ${g}, ${b}, ${a.toFixed(2)})`;
  }

  function stopToHex(stop: [number, number, number, number]): string {
    const toHex = (v: number) =>
      Math.round(Math.min(1, Math.max(0, v)) * 255)
        .toString(16)
        .padStart(2, '0');
    return `#${toHex(stop[0])}${toHex(stop[1])}${toHex(stop[2])}`.toUpperCase();
  }

  function formatDuration(ms: number): string {
    const totalSec = Math.max(0, Math.floor(ms / 1000));
    const min = Math.floor(totalSec / 60);
    const sec = totalSec % 60;
    return `${min}:${sec.toString().padStart(2, '0')}`;
  }

  const progressPct = $derived.by(() => {
    const dur = snapshot.track?.duration_ms ?? 0;
    if (dur <= 0) return 0;
    return Math.min(100, Math.max(0, (snapshot.position_ms / dur) * 100));
  });

  function setLayout(mode: LayoutMode) {
    onUpdateSettings({ ...settings, layout_mode: mode });
  }

  function toggleSetting(key: 'enable_romanization' | 'enable_word_karaoke' | 'show_interlude_dots') {
    onUpdateSettings({ ...settings, [key]: !settings[key] });
  }

  const sourceLabel = $derived(
    snapshot.source === 'spotify_pkce' ? 'Spotify Web API (PKCE)' : 'Windows GSMTC',
  );

  const sourceStatusText = $derived.by(() => {
    switch (snapshot.source_status.status) {
      case 'connected':
        return 'Connected';
      case 'connecting':
        return 'Connecting…';
      case 'rate_limited':
        return `Rate limited (${snapshot.source_status.retry_after_secs}s)`;
      case 'error':
        return 'Error';
      default:
        return 'Disconnected';
    }
  });

  const renderModeLabel = $derived(
    snapshot.render_mode === 'dll_hook'
      ? 'Mode B · DX11/DX12 DLL Hook'
      : 'Mode A · Windows Compositor',
  );
</script>

<div class="home-grid">
  {#if recoveryInfo}
    <section class="recovery-card glass-card">
      <div class="recovery-head">
        <div class="recovery-badge">
          <span class="pulse-dot"></span>
          <span>Action Needed</span>
        </div>
        <button type="button" class="dismiss-btn" onclick={onDismissAttention}>Dismiss</button>
      </div>
      <h3>{recoveryInfo.title}</h3>
      <p>{recoveryInfo.body}</p>
      <div class="recovery-actions">
        {#if recoveryInfo.kind === 'spotify'}
          <button type="button" class="btn btn-primary btn-sm" onclick={onReconnectSpotify}>
            Reconnect Spotify PKCE
          </button>
          <button type="button" class="btn btn-sm" onclick={onSwitchToGsmtc}>
            Switch to Windows GSMTC
          </button>
          <button type="button" class="btn btn-sm" onclick={() => onNavigate('onboarding')}>
            Open Spotify Guide
          </button>
        {:else if recoveryInfo.kind === 'allowlist' || recoveryInfo.kind === 'hook'}
          <button type="button" class="btn btn-primary btn-sm" onclick={() => onNavigate('allowlist')}>
            Open Mode B Allowlist
          </button>
        {/if}
      </div>
    </section>
  {/if}

  {#if !recoveryInfo}
    <section class="ready-banner glass-card">
      <div class="ready-copy">
        <div class="ready-pill">
          <span class="ready-dot"></span>
          <span>Everything Ready — Safe to Close</span>
        </div>
        <p class="ready-sub">
          The native DirectComposition overlay runs independently in the background. Closing this Companion frees all WebView2 memory.
        </p>
      </div>
      <button type="button" class="btn btn-primary" onclick={closeToOverlay}>
        Switch to Overlay
      </button>
    </section>
  {/if}

  <section class="track-card glass-card">
    <div
      class="track-ambient"
      style:background={`radial-gradient(circle at 12% 20%, ${stopToCss(snapshot.palette.stops[0])}, transparent 55%), radial-gradient(circle at 88% 80%, ${stopToCss(snapshot.palette.stops[1])}, transparent 55%)`}
    ></div>

    <div class="track-body">
      <div class="track-main">
        <div class="art-box">
          {#if snapshot.track?.artwork_url}
            <img src={snapshot.track.artwork_url} alt="Album art" class="art-img" />
          {:else}
            <div
              class="art-placeholder"
              style:background={`linear-gradient(135deg, ${stopToCss(snapshot.palette.stops[0])}, ${stopToCss(snapshot.palette.stops[1])})`}
            >
              <svg viewBox="0 0 24 24" width="28" height="28" fill="none" stroke="rgba(255,255,255,0.75)" stroke-width="1.8">
                <path d="M9 18V5l12-2v13" />
                <circle cx="6" cy="18" r="3" />
                <circle cx="18" cy="16" r="3" />
              </svg>
            </div>
          {/if}
        </div>

        <div class="track-meta">
          <div class="track-kicker">
            <span class="pill {snapshot.playing ? 'pill-emerald' : 'pill-muted'}">
              {snapshot.playing ? 'Playing Now' : connected ? 'Idle / Paused' : 'Waiting for Daemon'}
            </span>
          </div>
          <h2 class="track-title">
            {snapshot.track?.title ?? 'No active media detected'}
          </h2>
          <p class="track-artist">
            {#if snapshot.track}
              {snapshot.track.artist}{snapshot.track.album ? ` · ${snapshot.track.album}` : ''}
            {:else}
              Play a track in Spotify, Apple Music, or your browser to see live lyrics.
            {/if}
          </p>

          <div class="progress-row">
            <span class="time-label">{formatDuration(snapshot.position_ms)}</span>
            <div class="progress-track">
              <div class="progress-fill" style:width={`${progressPct}%`}></div>
            </div>
            <span class="time-label">{formatDuration(snapshot.track?.duration_ms ?? 0)}</span>
          </div>
        </div>
      </div>

      <div class="lyric-preview">
        <div class="lyric-line active">
          {snapshot.active_line ?? (snapshot.interlude_active ? '• • • Instrumental Interlude • • •' : 'Waiting for synced lyric line…')}
        </div>
        {#if snapshot.romanized_line && settings.enable_romanization}
          <div class="lyric-line romanized">{snapshot.romanized_line}</div>
        {/if}
        {#if snapshot.next_line_1}
          <div class="lyric-line next">{snapshot.next_line_1}</div>
        {/if}
      </div>

      <div class="palette-strip">
        <span class="palette-label">Extracted 5-Color Palette</span>
        <div class="swatches">
          {#each snapshot.palette.stops as stop, idx}
            <div class="swatch-chip" title={stopToHex(stop)}>
              <span class="swatch-dot" style:background={stopToCss(stop)}></span>
              <span class="swatch-hex">{idx + 1} · {stopToHex(stop)}</span>
            </div>
          {/each}
        </div>
      </div>
    </div>
  </section>

  <div class="status-pair">
    <section class="glass-card glass-card-interactive info-card">
      <div class="card-header">
        <span class="card-eyebrow">Playback Source</span>
        <button type="button" class="link-btn" onclick={() => onNavigate('onboarding')}>
          Configure
        </button>
      </div>
      <div class="card-title">{sourceLabel}</div>
      <div class="card-sub">
        Status:
        <strong class={snapshot.source_status.status === 'connected' ? 'txt-emerald' : 'txt-amber'}>
          {sourceStatusText}
        </strong>
      </div>
    </section>

    <section class="glass-card glass-card-interactive info-card">
      <div class="card-header">
        <span class="card-eyebrow">Render Mode</span>
        <button type="button" class="link-btn" onclick={() => onNavigate('allowlist')}>
          Allowlist
        </button>
      </div>
      <div class="card-title">{renderModeLabel}</div>
      <div class="card-sub">
        {snapshot.render_mode === 'dll_hook'
          ? 'In-process DX11/DX12 hook for exclusive fullscreen'
          : 'Zero-injection DirectComposition acrylic glass'}
      </div>
    </section>
  </div>

  <section class="glass-card quick-card">
    <div class="card-header">
      <span class="card-eyebrow">Quick Controls</span>
      <span class="sync-hint">Live-synced to overlay</span>
    </div>

    <div class="quick-grid">
      <div class="control-block">
        <div class="control-label">Overlay Layout</div>
        <div class="segmented">
          <button
            type="button"
            class="seg-btn {settings.layout_mode === 'frosted_mesh_card' ? 'active' : ''}"
            onclick={() => setLayout('frosted_mesh_card')}
          >
            Layout A · Frosted Card
          </button>
          <button
            type="button"
            class="seg-btn {settings.layout_mode === 'borderless_hud' ? 'active' : ''}"
            onclick={() => setLayout('borderless_hud')}
          >
            Layout B · Borderless HUD
          </button>
        </div>
      </div>

      <div class="control-block">
        <div class="control-label">Lyric Sync Offset</div>
        <div class="offset-stepper">
          <button type="button" class="btn btn-sm" onclick={() => onAdjustOffset(-50)}>
            -50 ms
          </button>
          <span class="offset-val">
            {snapshot.lyric_offset_ms >= 0 ? `+${snapshot.lyric_offset_ms}` : snapshot.lyric_offset_ms} ms
          </span>
          <button type="button" class="btn btn-sm" onclick={() => onAdjustOffset(50)}>
            +50 ms
          </button>
        </div>
      </div>
    </div>

    <div class="toggles-row">
      <label class="toggle-item">
        <div>
          <div class="toggle-title">Romanization</div>
          <div class="toggle-desc">Show phonetic reading under CJK / Cyrillic lines</div>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={settings.enable_romanization}
          aria-label="Toggle romanization"
          class="switch {settings.enable_romanization ? 'checked' : ''}"
          onclick={() => toggleSetting('enable_romanization')}
        >
          <span class="switch-thumb"></span>
        </button>
      </label>

      <label class="toggle-item">
        <div>
          <div class="toggle-title">Word Karaoke Sweep</div>
          <div class="toggle-desc">Per-word gradient fill & micro-lift</div>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={settings.enable_word_karaoke}
          aria-label="Toggle word karaoke"
          class="switch {settings.enable_word_karaoke ? 'checked' : ''}"
          onclick={() => toggleSetting('enable_word_karaoke')}
        >
          <span class="switch-thumb"></span>
        </button>
      </label>

      <label class="toggle-item">
        <div>
          <div class="toggle-title">Interlude Dots</div>
          <div class="toggle-desc">Breathing • • • indicator during &gt;4s gaps</div>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={settings.show_interlude_dots}
          aria-label="Toggle interlude dots"
          class="switch {settings.show_interlude_dots ? 'checked' : ''}"
          onclick={() => toggleSetting('show_interlude_dots')}
        >
          <span class="switch-thumb"></span>
        </button>
      </label>
    </div>
  </section>
</div>

<style>
  .home-grid {
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .recovery-card {
    padding: 16px 18px;
    border-color: rgba(244, 63, 94, 0.42);
    background: linear-gradient(135deg, rgba(244, 63, 94, 0.12), rgba(19, 23, 33, 0.88));
  }

  .recovery-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 8px;
  }

  .recovery-badge {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    font-size: 11.5px;
    font-weight: 700;
    color: #fda4af;
    text-transform: uppercase;
    letter-spacing: 0.06em;
  }

  .pulse-dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: #f43f5e;
    box-shadow: 0 0 10px #f43f5e;
  }

  .dismiss-btn {
    border: none;
    background: transparent;
    color: var(--text-muted);
    font-size: 12px;
    cursor: pointer;
  }

  .dismiss-btn:hover {
    color: var(--text-primary);
  }

  .recovery-card h3 {
    margin: 0 0 4px;
    font-size: 15px;
    font-weight: 700;
  }

  .recovery-card p {
    margin: 0 0 12px;
    color: var(--text-secondary);
    font-size: 13px;
  }

  .recovery-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  .ready-banner {
    padding: 15px 18px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    border-color: rgba(29, 185, 84, 0.28);
    background: linear-gradient(120deg, rgba(29, 185, 84, 0.12), rgba(19, 23, 33, 0.78) 65%);
  }

  .ready-pill {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 14px;
    font-weight: 700;
    color: #e9fff1;
    margin-bottom: 3px;
  }

  .ready-dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--emerald-bright);
    box-shadow: 0 0 10px var(--emerald);
  }

  .ready-sub {
    margin: 0;
    font-size: 12.5px;
    color: var(--text-secondary);
  }

  .track-card {
    position: relative;
    overflow: hidden;
    padding: 18px;
  }

  .track-ambient {
    position: absolute;
    inset: 0;
    opacity: 0.45;
    pointer-events: none;
  }

  .track-body {
    position: relative;
    z-index: 1;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .track-main {
    display: flex;
    gap: 16px;
    align-items: center;
  }

  .art-box {
    width: 80px;
    height: 80px;
    border-radius: 14px;
    overflow: hidden;
    flex-shrink: 0;
    border: 1px solid rgba(255, 255, 255, 0.12);
    box-shadow: 0 10px 24px rgba(0, 0, 0, 0.45);
  }

  .art-img,
  .art-placeholder {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: grid;
    place-items: center;
  }

  .track-meta {
    flex: 1;
    min-width: 0;
  }

  .track-kicker {
    margin-bottom: 6px;
  }

  .track-title {
    margin: 0;
    font-size: 18px;
    font-weight: 700;
    letter-spacing: -0.02em;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .track-artist {
    margin: 2px 0 10px;
    font-size: 13px;
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .progress-row {
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .time-label {
    font-size: 11px;
    font-family: var(--font-mono);
    color: var(--text-muted);
    min-width: 34px;
  }

  .progress-track {
    flex: 1;
    height: 5px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.1);
    overflow: hidden;
  }

  .progress-fill {
    height: 100%;
    border-radius: 999px;
    background: linear-gradient(90deg, var(--emerald), #6ee7a0);
    transition: width 220ms linear;
  }

  .lyric-preview {
    padding: 11px 14px;
    border-radius: 12px;
    background: rgba(8, 10, 15, 0.56);
    border: 1px solid rgba(255, 255, 255, 0.06);
  }

  .lyric-line.active {
    font-size: 14.5px;
    font-weight: 700;
    color: var(--text-primary);
  }

  .lyric-line.romanized {
    font-size: 12px;
    color: #93c5fd;
    margin-top: 2px;
  }

  .lyric-line.next {
    font-size: 12.5px;
    color: var(--text-muted);
    margin-top: 4px;
  }

  .palette-strip {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
  }

  .palette-label {
    font-size: 11.5px;
    font-weight: 600;
    color: var(--text-muted);
    text-transform: uppercase;
    letter-spacing: 0.05em;
  }

  .swatches {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  .swatch-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px 8px;
    border-radius: 999px;
    background: rgba(8, 10, 15, 0.65);
    border: 1px solid var(--border-subtle);
  }

  .swatch-dot {
    width: 11px;
    height: 11px;
    border-radius: 50%;
    border: 1px solid rgba(255, 255, 255, 0.25);
  }

  .swatch-hex {
    font-size: 11px;
    font-family: var(--font-mono);
    color: var(--text-secondary);
  }

  .status-pair {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 14px;
  }

  .info-card {
    padding: 15px 17px;
  }

  .card-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 6px;
  }

  .card-eyebrow {
    font-size: 11px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--text-muted);
  }

  .link-btn {
    border: none;
    background: transparent;
    color: #6ee7a0;
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    padding: 0;
  }

  .link-btn:hover {
    text-decoration: underline;
  }

  .card-title {
    font-size: 15px;
    font-weight: 700;
    margin-bottom: 3px;
  }

  .card-sub {
    font-size: 12.5px;
    color: var(--text-secondary);
  }

  .txt-emerald {
    color: #6ee7a0;
  }

  .txt-amber {
    color: #fcd34d;
  }

  .quick-card {
    padding: 16px 18px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .sync-hint {
    font-size: 11.5px;
    color: var(--text-muted);
  }

  .quick-grid {
    display: grid;
    grid-template-columns: 1.4fr 1fr;
    gap: 14px;
    align-items: end;
  }

  .control-label {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-secondary);
    margin-bottom: 7px;
  }

  .segmented {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px;
    padding: 4px;
    border-radius: 12px;
    background: rgba(8, 10, 15, 0.72);
    border: 1px solid var(--border-subtle);
  }

  .seg-btn {
    padding: 8px 10px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--text-secondary);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    transition: all 140ms ease;
  }

  .seg-btn.active {
    background: rgba(29, 185, 84, 0.18);
    color: #e9fff1;
    box-shadow: inset 0 0 0 1px rgba(29, 185, 84, 0.42);
  }

  .offset-stepper {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 4px 6px;
    border-radius: 12px;
    background: rgba(8, 10, 15, 0.72);
    border: 1px solid var(--border-subtle);
  }

  .offset-val {
    font-family: var(--font-mono);
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .toggles-row {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 12px;
  }

  .toggle-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 11px 12px;
    border-radius: 12px;
    background: rgba(8, 10, 15, 0.46);
    border: 1px solid var(--border-subtle);
    cursor: pointer;
  }

  .toggle-title {
    font-size: 12.5px;
    font-weight: 600;
  }

  .toggle-desc {
    font-size: 11px;
    color: var(--text-muted);
    margin-top: 2px;
  }
</style>
