<script lang="ts">
  import { onMount } from 'svelte';
  import Titlebar from './lib/components/Titlebar.svelte';
  import HomeView from './lib/views/HomeView.svelte';
  import OnboardingView from './lib/views/OnboardingView.svelte';
  import VisualsView from './lib/views/VisualsView.svelte';
  import ShortcutsView from './lib/views/ShortcutsView.svelte';
  import AllowlistView from './lib/views/AllowlistView.svelte';
  import {
    closeToOverlay,
    getInitialState,
    getLaunchContext,
    listenEvent,
    quitVellumCompletely,
    sendCommand,
  } from './lib/tauri';
  import {
    defaultSettings,
    defaultSnapshot,
    type AllowlistEntry,
    type AttentionReason,
    type HookStatusPayload,
    type NavTab,
    type OverlaySnapshot,
    type PlaybackSource,
    type VellumSettings,
  } from './lib/types';

  let activeTab = $state<NavTab>('home');
  let connected = $state(false);
  let snapshot = $state<OverlaySnapshot>(defaultSnapshot());
  let settings = $state<VellumSettings>(defaultSettings());
  let attention = $state<AttentionReason | null>(null);
  let launchReason = $state<string | null>(null);
  let spotifyAuthUrl = $state<string | null>(null);
  let hookStatus = $state<HookStatusPayload | null>(null);
  let toastError = $state<string | null>(null);

  const navItems: { id: NavTab; label: string; badge?: string }[] = [
    { id: 'home', label: 'Home' },
    { id: 'onboarding', label: 'Sources & Spotify' },
    { id: 'visuals', label: 'Visuals & Timing' },
    { id: 'shortcuts', label: 'Shortcuts' },
    { id: 'allowlist', label: 'Mode B Allowlist' },
  ];

  const ambientStop0 = $derived.by(() => {
    const s = snapshot.palette.stops[0] ?? [0.12, 0.14, 0.22, 0.92];
    const r = Math.round(s[0] * 255);
    const g = Math.round(s[1] * 255);
    const b = Math.round(s[2] * 255);
    return `rgba(${r}, ${g}, ${b}, 0.22)`;
  });

  onMount(() => {
    const unlisteners: Array<() => void> = [];

    (async () => {
      try {
        const [launch, init] = await Promise.all([getLaunchContext(), getInitialState()]);
        connected = init.connected;
        settings = init.settings;
        if (init.snapshot) {
          snapshot = init.snapshot;
        }
        launchReason = launch.reason;

        if (launch.route === 'onboarding' || !init.settings.onboarding_complete) {
          activeTab = 'onboarding';
        } else if (launch.route === 'allowlist') {
          activeTab = 'allowlist';
        } else if (launch.route === 'visuals') {
          activeTab = 'visuals';
        } else {
          activeTab = 'home';
        }
      } catch (err) {
        toastError = String(err);
      }

      unlisteners.push(
        await listenEvent<boolean>('vellum://daemon-connection', (val) => {
          connected = val;
        }),
        await listenEvent<OverlaySnapshot>('vellum://state-snapshot', (snap) => {
          snapshot = snap;
          if (snap.attention) {
            attention = snap.attention;
          }
        }),
        await listenEvent<VellumSettings>('vellum://settings-updated', (updated) => {
          settings = updated;
        }),
        await listenEvent<AttentionReason>('vellum://attention-required', (reason) => {
          attention = reason;
          activeTab = 'home';
        }),
        await listenEvent<string>('vellum://spotify-auth-url', (url) => {
          spotifyAuthUrl = url;
        }),
        await listenEvent<HookStatusPayload>('vellum://hook-status', (payload) => {
          hookStatus = payload;
        }),
        await listenEvent<string>('vellum://daemon-error', (msg) => {
          toastError = msg;
          setTimeout(() => {
            if (toastError === msg) toastError = null;
          }, 5000);
        }),
      );
    })();

    return () => {
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  });

  let pendingSettingsTimer: ReturnType<typeof setTimeout> | null = null;
  let queuedSettings: VellumSettings | null = null;
  let lastSettingsSentAt = 0;

  function updateSettings(next: VellumSettings) {
    settings = next;
    queuedSettings = next;
    const now = performance.now();
    const elapsed = now - lastSettingsSentAt;
    if (elapsed >= 33) {
      if (pendingSettingsTimer) {
        clearTimeout(pendingSettingsTimer);
        pendingSettingsTimer = null;
      }
      lastSettingsSentAt = now;
      const payload = queuedSettings;
      queuedSettings = null;
      void sendCommand({ cmd: 'apply_settings', payload });
    } else if (!pendingSettingsTimer) {
      pendingSettingsTimer = setTimeout(() => {
        pendingSettingsTimer = null;
        if (queuedSettings) {
          lastSettingsSentAt = performance.now();
          const payload = queuedSettings;
          queuedSettings = null;
          void sendCommand({ cmd: 'apply_settings', payload });
        }
      }, 33 - elapsed);
    }
  }

  function adjustOffset(deltaMs: number) {
    const nextOffset = settings.lyric_offset_ms + deltaMs;
    settings = { ...settings, lyric_offset_ms: nextOffset };
    snapshot = { ...snapshot, lyric_offset_ms: nextOffset };
    void sendCommand({ cmd: 'adjust_offset', payload: { delta_ms: deltaMs } });
  }

  let pendingOffsetTimer: ReturnType<typeof setTimeout> | null = null;
  let queuedOffset: number | null = null;
  let lastOffsetSentAt = 0;

  function setOffset(offsetMs: number) {
    settings = { ...settings, lyric_offset_ms: offsetMs };
    snapshot = { ...snapshot, lyric_offset_ms: offsetMs };
    queuedOffset = offsetMs;
    const now = performance.now();
    const elapsed = now - lastOffsetSentAt;
    if (elapsed >= 33) {
      if (pendingOffsetTimer) {
        clearTimeout(pendingOffsetTimer);
        pendingOffsetTimer = null;
      }
      lastOffsetSentAt = now;
      const val = queuedOffset;
      queuedOffset = null;
      void sendCommand({ cmd: 'set_offset', payload: { offset_ms: val } });
    } else if (!pendingOffsetTimer) {
      pendingOffsetTimer = setTimeout(() => {
        pendingOffsetTimer = null;
        if (queuedOffset !== null) {
          lastOffsetSentAt = performance.now();
          const val = queuedOffset;
          queuedOffset = null;
          void sendCommand({ cmd: 'set_offset', payload: { offset_ms: val } });
        }
      }, 33 - elapsed);
    }
  }

  function switchSource(source: PlaybackSource) {
    settings = { ...settings, playback_source: source };
    void sendCommand({ cmd: 'switch_source', payload: source });
  }

  function startSpotifyPkce() {
    void sendCommand({ cmd: 'start_spotify_pkce' });
  }

  function disconnectSpotify() {
    spotifyAuthUrl = null;
    void sendCommand({ cmd: 'disconnect_spotify' });
  }

  function completeOnboarding() {
    settings = { ...settings, onboarding_complete: true };
    void sendCommand({ cmd: 'complete_onboarding' });
  }

  function addAllowlist(entry: AllowlistEntry) {
    const filtered = settings.allowlist.filter((e) => e.process_name !== entry.process_name);
    settings = { ...settings, allowlist: [...filtered, entry] };
    void sendCommand({ cmd: 'add_allowlist_entry', payload: entry });
  }

  function removeAllowlist(processName: string) {
    settings = {
      ...settings,
      allowlist: settings.allowlist.filter((e) => e.process_name !== processName),
    };
    void sendCommand({ cmd: 'remove_allowlist_entry', payload: { process_name: processName } });
  }
</script>

<div
  class="app-shell"
  style:background={`radial-gradient(circle at 85% 0%, ${ambientStop0}, transparent 45%), radial-gradient(circle at 12% 100%, rgba(29, 185, 84, 0.12), transparent 45%), #0b0d12`}
>
  <Titlebar {connected} {snapshot} {attention} />

  <div class="workspace">
    <aside class="sidebar">
      <nav class="nav-list" aria-label="Main navigation">
        {#each navItems as item}
          <button
            type="button"
            class="nav-item {activeTab === item.id ? 'active' : ''}"
            onclick={() => (activeTab = item.id)}
          >
            <span class="nav-indicator"></span>
            <span>{item.label}</span>
            {#if item.id === 'onboarding' && !settings.onboarding_complete}
              <span class="nav-dot" title="Setup recommended"></span>
            {/if}
          </button>
        {/each}
      </nav>

      <div class="sidebar-footer">
        <button type="button" class="btn btn-primary sidebar-btn" onclick={closeToOverlay}>
          Switch to Overlay
        </button>
        <button type="button" class="quit-link" onclick={quitVellumCompletely}>
          Quit Vellum Completely
        </button>
      </div>
    </aside>

    <main class="content">
      {#if toastError}
        <div class="toast-error glass-card">
          <span>{toastError}</span>
          <button type="button" onclick={() => (toastError = null)}>✕</button>
        </div>
      {/if}

      {#if activeTab === 'home'}
        <HomeView
          {snapshot}
          {settings}
          {connected}
          {attention}
          {launchReason}
          onUpdateSettings={updateSettings}
          onAdjustOffset={adjustOffset}
          onNavigate={(tab) => (activeTab = tab)}
          onReconnectSpotify={startSpotifyPkce}
          onSwitchToGsmtc={() => {
            switchSource('gsmtc');
            attention = null;
            launchReason = null;
          }}
          onDismissAttention={() => {
            attention = null;
            launchReason = null;
          }}
        />
      {:else if activeTab === 'onboarding'}
        <OnboardingView
          {settings}
          {snapshot}
          {spotifyAuthUrl}
          onUpdateSettings={updateSettings}
          onSwitchSource={switchSource}
          onStartSpotifyPkce={startSpotifyPkce}
          onDisconnectSpotify={disconnectSpotify}
          onCompleteOnboarding={completeOnboarding}
        />
      {:else if activeTab === 'visuals'}
        <VisualsView
          {settings}
          {snapshot}
          onUpdateSettings={updateSettings}
          onSetOffset={setOffset}
          onToggleUnlock={() => void sendCommand({ cmd: 'toggle_unlock' })}
          onTogglePause={() => void sendCommand({ cmd: 'toggle_pause' })}
        />
      {:else if activeTab === 'shortcuts'}
        <ShortcutsView {settings} onUpdateSettings={updateSettings} />
      {:else if activeTab === 'allowlist'}
        <AllowlistView
          {settings}
          {hookStatus}
          onUpdateSettings={updateSettings}
          onAddAllowlist={addAllowlist}
          onRemoveAllowlist={removeAllowlist}
        />
      {/if}
    </main>
  </div>
</div>

<style>
  .app-shell {
    width: 100%;
    height: 100%;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .workspace {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: 220px minmax(0, 1fr);
  }

  .sidebar {
    padding: 16px 12px;
    border-right: 1px solid var(--border-subtle);
    background: rgba(11, 13, 18, 0.56);
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    gap: 16px;
  }

  .nav-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .nav-item {
    position: relative;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 12px;
    border: none;
    border-radius: 10px;
    background: transparent;
    color: var(--text-secondary);
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
    text-align: left;
    transition: background 140ms ease, color 140ms ease;
  }

  .nav-item:hover {
    background: rgba(255, 255, 255, 0.05);
    color: var(--text-primary);
  }

  .nav-item.active {
    background: rgba(29, 185, 84, 0.14);
    color: #e9fff1;
  }

  .nav-indicator {
    width: 3px;
    height: 16px;
    border-radius: 999px;
    background: transparent;
    transition: background 140ms ease;
  }

  .nav-item.active .nav-indicator {
    background: var(--emerald-bright);
    box-shadow: 0 0 10px var(--emerald);
  }

  .nav-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--emerald-bright);
    margin-left: auto;
  }

  .sidebar-footer {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-top: 12px;
    border-top: 1px solid var(--border-subtle);
  }

  .sidebar-btn {
    width: 100%;
  }

  .quit-link {
    border: none;
    background: transparent;
    color: var(--text-muted);
    font-size: 12px;
    padding: 6px;
    cursor: pointer;
    border-radius: 8px;
    transition: color 130ms ease, background 130ms ease;
  }

  .quit-link:hover {
    color: #fda4af;
    background: rgba(244, 63, 94, 0.1);
  }

  .content {
    padding: 20px 24px 28px;
    overflow-y: auto;
    min-width: 0;
  }

  .toast-error {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 10px 14px;
    margin-bottom: 14px;
    border-color: rgba(244, 63, 94, 0.45);
    background: rgba(244, 63, 94, 0.14);
    color: #fecdd3;
    font-size: 12.5px;
  }

  .toast-error button {
    border: none;
    background: transparent;
    color: inherit;
    cursor: pointer;
  }
</style>
