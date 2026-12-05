<script lang="ts">
  import type { OverlaySnapshot, PlaybackSource, VellumSettings } from '../types';
  import { closeToOverlay, sendCommand } from '../tauri';

  interface Props {
    settings: VellumSettings;
    snapshot: OverlaySnapshot;
    spotifyAuthUrl: string | null;
    onUpdateSettings: (next: VellumSettings) => void;
    onSwitchSource: (source: PlaybackSource) => void;
    onStartSpotifyPkce: () => void;
    onDisconnectSpotify: () => void;
    onCompleteOnboarding: () => void;
  }

  let {
    settings,
    snapshot,
    spotifyAuthUrl,
    onUpdateSettings,
    onSwitchSource,
    onStartSpotifyPkce,
    onDisconnectSpotify,
    onCompleteOnboarding,
  }: Props = $props();

  const REDIRECT_URI = 'http://127.0.0.1:8888/callback';

  let clientIdInput = $state('');
  let spDcInput = $state('');
  let spDcSaved = $state(false);
  let copiedUri = $state(false);
  let pkcePending = $state(false);

  async function saveSpDc() {
    if (!spDcInput.trim()) return;
    await sendCommand({ cmd: 'save_spotify_sp_dc', payload: { sp_dc: spDcInput.trim() } });
    spDcSaved = true;
    spDcInput = '';
  }

  async function clearSpDc() {
    await sendCommand({ cmd: 'clear_spotify_sp_dc' });
    spDcSaved = false;
    spDcInput = '';
  }

  $effect(() => {
    if (settings.spotify_client_id && !clientIdInput) {
      clientIdInput = settings.spotify_client_id;
    }
  });

  function chooseSource(source: PlaybackSource) {
    onUpdateSettings({ ...settings, playback_source: source });
    onSwitchSource(source);
  }

  async function copyRedirectUri() {
    try {
      await navigator.clipboard.writeText(REDIRECT_URI);
      copiedUri = true;
      setTimeout(() => {
        copiedUri = false;
      }, 1800);
    } catch {
      // Clipboard may be unavailable in restricted contexts.
    }
  }

  function handlePkceLogin() {
    const trimmed = clientIdInput.trim();
    if (!trimmed) return;
    pkcePending = true;
    onUpdateSettings({
      ...settings,
      playback_source: 'spotify_pkce',
      spotify_client_id: trimmed,
    });
    onSwitchSource('spotify_pkce');
    onStartSpotifyPkce();
    setTimeout(() => {
      pkcePending = false;
    }, 3000);
  }

  async function finishAndClose() {
    onCompleteOnboarding();
    await closeToOverlay();
  }
</script>

<div class="onboarding-wrap">
  <div class="section-intro">
    <div>
      <h2>Playback Source & Onboarding</h2>
      <p>Choose how Vellum reads your currently playing track and lyric timing.</p>
    </div>
    {#if !settings.onboarding_complete}
      <button type="button" class="btn btn-primary" onclick={finishAndClose}>
        Finish Setup & Launch Overlay
      </button>
    {/if}
  </div>

  <div class="chooser-grid">
    <button
      type="button"
      class="source-card glass-card glass-card-interactive {settings.playback_source === 'gsmtc' ? 'selected' : ''}"
      onclick={() => chooseSource('gsmtc')}
    >
      <div class="source-top">
        <span class="source-badge">Zero Config</span>
        {#if settings.playback_source === 'gsmtc'}
          <span class="pill pill-emerald">Active</span>
        {/if}
      </div>
      <h3>Windows GSMTC</h3>
      <p>
        Uses Windows Global System Media Transport Controls. Works automatically with Spotify Desktop, Apple Music, Tidal, Chrome, Edge, and local players.
      </p>
      <ul class="feature-list">
        <li>No developer account or login required</li>
        <li>Automatic player switching</li>
        <li>~250ms timeline interpolation</li>
      </ul>
    </button>

    <button
      type="button"
      class="source-card glass-card glass-card-interactive {settings.playback_source === 'spotify_pkce' ? 'selected' : ''}"
      onclick={() => chooseSource('spotify_pkce')}
    >
      <div class="source-top">
        <span class="source-badge spotify">Precision Sync</span>
        {#if settings.playback_source === 'spotify_pkce'}
          <span class="pill pill-emerald">Active</span>
        {/if}
      </div>
      <h3>Spotify Web API (PKCE)</h3>
      <p>
        Direct OAuth 2.0 PKCE connection to your own Spotify Developer app for crisp track metadata, album art, and exact playback state.
      </p>
      <ul class="feature-list">
        <li>Bring-your-own Client ID (no client secret)</li>
        <li>High-resolution album art &amp; palette extraction</li>
        <li>Requires Spotify Premium (Feb 2026 rules)</li>
      </ul>
    </button>
  </div>

  <section class="glass-card pkce-guide">
    <div class="guide-header">
      <div>
        <h3>Spotify Developer Setup Guide</h3>
        <p>Follow these steps on <code>developer.spotify.com/dashboard</code> to enable PKCE:</p>
      </div>
      {#if snapshot.source === 'spotify_pkce' && snapshot.source_status.status === 'connected'}
        <span class="pill pill-emerald">Spotify Connected</span>
      {/if}
    </div>

    <div class="steps-list">
      <div class="step-row">
        <span class="step-num">1</span>
        <div>
          <strong>Verify Spotify Premium (Feb 2026 Requirement)</strong>
          <p>
            As of February 2026, Spotify Development Mode Web API apps require the app owner to hold an active <strong>Spotify Premium</strong> subscription.
          </p>
        </div>
      </div>

      <div class="step-row">
        <span class="step-num">2</span>
        <div>
          <strong>Create an App &amp; Add Your Account to the 5-User Allowlist</strong>
          <p>
            In <code>developer.spotify.com/dashboard</code>, click <em>Create App</em>, enable <em>Web API</em>, and open <strong>User Management</strong> to add your Spotify email (Development Mode allows up to <strong>5 allowlisted users</strong>).
          </p>
        </div>
      </div>

      <div class="step-row">
        <span class="step-num">3</span>
        <div>
          <strong>Set the Exact Redirect URI</strong>
          <p>Under <em>Redirect URIs</em>, add this exact loopback URL and click Save:</p>
          <div class="uri-copy-row">
            <code class="uri-code">{REDIRECT_URI}</code>
            <button type="button" class="btn btn-sm" onclick={copyRedirectUri}>
              {copiedUri ? 'Copied!' : 'Copy URI'}
            </button>
          </div>
        </div>
      </div>
    </div>

    <div class="client-id-box">
      <label class="field-label" for="spotify-client-id">Spotify App Client ID</label>
      <div class="client-id-row">
        <input
          id="spotify-client-id"
          type="text"
          class="input-field mono"
          placeholder="e.g. 9f1c8d7e6a5b4c3d2e1f0a9b8c7d6e5f"
          bind:value={clientIdInput}
        />
        <button
          type="button"
          class="btn btn-primary"
          disabled={!clientIdInput.trim() || pkcePending}
          onclick={handlePkceLogin}
        >
          {pkcePending ? 'Opening Browser…' : 'Connect Spotify PKCE'}
        </button>
        {#if snapshot.source === 'spotify_pkce'}
          <button type="button" class="btn btn-danger" onclick={onDisconnectSpotify}>
            Disconnect
          </button>
        {/if}
      </div>

      <div class="client-id-box" style="margin-top: 14px;">
        <label class="field-label" for="spotify-sp-dc">
          Optional: Spotify <code>sp_dc</code> Cookie (Direct <code>color-lyrics</code> — Unofficial)
        </label>
        <div class="client-id-row">
          <input
            id="spotify-sp-dc"
            type="password"
            class="input-field mono"
            placeholder={spDcSaved ? 'Saved in Windows Credential Manager' : 'Paste sp_dc cookie from open.spotify.com'}
            bind:value={spDcInput}
          />
          <button
            type="button"
            class="btn btn-sm"
            disabled={!spDcInput.trim()}
            onclick={saveSpDc}
          >
            Save Cookie
          </button>
          <button type="button" class="btn btn-sm" onclick={clearSpDc}>
            Clear
          </button>
        </div>
      </div>

      {#if spotifyAuthUrl}
        <div class="auth-fallback">
          <span>If your browser did not open automatically, open this link:</span>
          <a href={spotifyAuthUrl} target="_blank" rel="noreferrer">{spotifyAuthUrl}</a>
        </div>
      {/if}
    </div>
  </section>
</div>

<style>
  .onboarding-wrap {
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .section-intro {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
  }

  .section-intro h2 {
    margin: 0 0 3px;
    font-size: 18px;
    font-weight: 700;
    letter-spacing: -0.02em;
  }

  .section-intro p {
    margin: 0;
    color: var(--text-secondary);
    font-size: 13px;
  }

  .chooser-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 14px;
  }

  .source-card {
    text-align: left;
    padding: 18px;
    cursor: pointer;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .source-card.selected {
    border-color: rgba(29, 185, 84, 0.55);
    background: linear-gradient(155deg, rgba(29, 185, 84, 0.12), rgba(19, 23, 33, 0.85));
    box-shadow: 0 0 28px rgba(29, 185, 84, 0.14);
  }

  .source-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .source-badge {
    font-size: 11px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--text-muted);
  }

  .source-badge.spotify {
    color: #6ee7a0;
  }

  .source-card h3 {
    margin: 0;
    font-size: 16px;
    font-weight: 700;
  }

  .source-card p {
    margin: 0;
    font-size: 12.5px;
    color: var(--text-secondary);
  }

  .feature-list {
    margin: 2px 0 0;
    padding-left: 16px;
    color: var(--text-muted);
    font-size: 12px;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .pkce-guide {
    padding: 18px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .guide-header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
  }

  .guide-header h3 {
    margin: 0 0 3px;
    font-size: 15.5px;
    font-weight: 700;
  }

  .guide-header p {
    margin: 0;
    font-size: 12.5px;
    color: var(--text-secondary);
  }

  code {
    font-family: var(--font-mono);
    font-size: 12px;
    padding: 2px 6px;
    border-radius: 6px;
    background: rgba(255, 255, 255, 0.07);
    color: #d1fae5;
  }

  .steps-list {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .step-row {
    display: flex;
    gap: 12px;
    align-items: flex-start;
    padding: 12px;
    border-radius: 12px;
    background: rgba(8, 10, 15, 0.5);
    border: 1px solid var(--border-subtle);
  }

  .step-num {
    width: 24px;
    height: 24px;
    border-radius: 50%;
    background: rgba(29, 185, 84, 0.18);
    border: 1px solid rgba(29, 185, 84, 0.42);
    color: #6ee7a0;
    font-size: 12px;
    font-weight: 700;
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }

  .step-row strong {
    display: block;
    font-size: 13px;
    margin-bottom: 3px;
  }

  .step-row p {
    margin: 0;
    font-size: 12.5px;
    color: var(--text-secondary);
  }

  .uri-copy-row {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 8px;
  }

  .uri-code {
    padding: 6px 10px;
    border: 1px solid rgba(29, 185, 84, 0.3);
    background: rgba(29, 185, 84, 0.08);
  }

  .client-id-box {
    padding-top: 4px;
    border-top: 1px solid var(--border-subtle);
  }

  .field-label {
    display: block;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-secondary);
    margin-bottom: 7px;
  }

  .client-id-row {
    display: flex;
    gap: 10px;
    align-items: center;
  }

  .mono {
    font-family: var(--font-mono);
  }

  .auth-fallback {
    margin-top: 10px;
    padding: 10px 12px;
    border-radius: 10px;
    background: rgba(29, 185, 84, 0.08);
    border: 1px solid rgba(29, 185, 84, 0.25);
    font-size: 12px;
    color: var(--text-secondary);
    display: flex;
    flex-direction: column;
    gap: 4px;
    word-break: break-all;
  }

  .auth-fallback a {
    color: #6ee7a0;
  }
</style>
