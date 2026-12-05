<script lang="ts">
  import type {
    AllowlistEntry,
    HookStatusPayload,
    RenderMode,
    VellumSettings,
  } from '../types';

  interface Props {
    settings: VellumSettings;
    hookStatus: HookStatusPayload | null;
    onUpdateSettings: (next: VellumSettings) => void;
    onAddAllowlist: (entry: AllowlistEntry) => void;
    onRemoveAllowlist: (processName: string) => void;
  }

  let {
    settings,
    hookStatus,
    onUpdateSettings,
    onAddAllowlist,
    onRemoveAllowlist,
  }: Props = $props();

  let newProcess = $state('');
  let newNotes = $state('');
  let newAutoInject = $state(false);

  // Anti-Cheat Risk Warning modal state
  let showRiskModal = $state(false);
  let pendingAction = $state<
    | { kind: 'enable_mode_b' }
    | { kind: 'enable_auto_inject_focused' }
    | { kind: 'add_auto_inject'; entry: AllowlistEntry }
    | null
  >(null);

  function toggleFocusedGameAutoInject(e: Event) {
    const checked = (e.currentTarget as HTMLInputElement).checked;
    if (checked) {
      (e.currentTarget as HTMLInputElement).checked = false;
      pendingAction = { kind: 'enable_auto_inject_focused' };
      showRiskModal = true;
      return;
    }
    onUpdateSettings({ ...settings, auto_inject_focused_game: false });
  }

  function requestRenderMode(mode: RenderMode) {
    if (mode === 'dll_hook' && settings.render_mode !== 'dll_hook') {
      pendingAction = { kind: 'enable_mode_b' };
      showRiskModal = true;
      return;
    }
    onUpdateSettings({ ...settings, render_mode: mode });
  }

  function handleAddSubmit(e: SubmitEvent) {
    e.preventDefault();
    const clean = newProcess.trim();
    if (!clean) return;
    const normalized = clean.toLowerCase().endsWith('.exe') ? clean : `${clean}.exe`;
    const entry: AllowlistEntry = {
      process_name: normalized,
      auto_inject: newAutoInject,
      notes: newNotes.trim() ? newNotes.trim() : null,
    };

    if (newAutoInject) {
      pendingAction = { kind: 'add_auto_inject', entry };
      showRiskModal = true;
      return;
    }

    commitAddEntry(entry);
  }

  function commitAddEntry(entry: AllowlistEntry) {
    onAddAllowlist(entry);
    newProcess = '';
    newNotes = '';
    newAutoInject = false;
  }

  function confirmRiskModal() {
    if (!pendingAction) {
      showRiskModal = false;
      return;
    }
    if (pendingAction.kind === 'enable_mode_b') {
      onUpdateSettings({ ...settings, render_mode: 'dll_hook' });
    } else if (pendingAction.kind === 'enable_auto_inject_focused') {
      onUpdateSettings({
        ...settings,
        render_mode: 'dll_hook',
        auto_inject_focused_game: true,
      });
    } else if (pendingAction.kind === 'add_auto_inject') {
      commitAddEntry(pendingAction.entry);
    }
    pendingAction = null;
    showRiskModal = false;
  }

  function cancelRiskModal() {
    pendingAction = null;
    showRiskModal = false;
  }

  function toggleAutoInject(entry: AllowlistEntry) {
    const updated: AllowlistEntry = { ...entry, auto_inject: !entry.auto_inject };
    const nextList = settings.allowlist.map((item) =>
      item.process_name === entry.process_name ? updated : item,
    );
    onUpdateSettings({ ...settings, allowlist: nextList });
  }
</script>

<div class="allowlist-wrap">
  <div class="section-intro">
    <div>
      <h2>Render Mode &amp; Mode B Allowlist</h2>
      <p>
        Mode A works everywhere safely. Mode B injects a DX11/DX12 hook only into explicitly allowlisted games.
      </p>
    </div>
    {#if hookStatus}
      <span class="pill {hookStatus.active ? 'pill-emerald' : 'pill-muted'}">
        {hookStatus.active
          ? `Hook Active: ${hookStatus.process_name ?? 'PID ' + hookStatus.pid}`
          : 'Hook Idle'}
      </span>
    {/if}
  </div>

  <div class="mode-grid">
    <button
      type="button"
      class="mode-card glass-card glass-card-interactive {settings.render_mode === 'compositor' ? 'selected' : ''}"
      onclick={() => requestRenderMode('compositor')}
    >
      <div class="mode-head">
        <span class="pill pill-emerald">Recommended</span>
        {#if settings.render_mode === 'compositor'}
          <span class="active-tag">Selected</span>
        {/if}
      </div>
      <h3>Mode A · Windows Compositor</h3>
      <p>
        Zero-injection DirectComposition overlay. Safe for all competitive anti-cheat games (use Borderless Windowed mode in-game).
      </p>
    </button>

    <button
      type="button"
      class="mode-card glass-card glass-card-interactive {settings.render_mode === 'dll_hook' ? 'selected' : ''}"
      onclick={() => requestRenderMode('dll_hook')}
    >
      <div class="mode-head">
        <span class="pill pill-amber">Opt-In · Anti-Cheat Risk</span>
        {#if settings.render_mode === 'dll_hook'}
          <span class="active-tag">Selected</span>
        {/if}
      </div>
      <h3>Mode B · DX11/DX12 DLL Hook</h3>
      <p>
        Renders lyrics inside exclusive-fullscreen DirectX games via shared memory. Only injects into executables listed below.
      </p>
    </button>
  </div>

  <section class="glass-card add-card">
    <label class="checkbox-label">
      <input
        type="checkbox"
        checked={settings.auto_inject_focused_game}
        onchange={toggleFocusedGameAutoInject}
      />
      <div>
        <strong>Auto-inject into current large game in focus</strong>
        <span style="display:block; font-size:12px; color:var(--text-secondary); margin-top:2px;">
          Automatically injects Mode B into the active fullscreen/large game window (still enforces the anti-cheat blocklist).
        </span>
      </div>
    </label>
  </section>

  <section class="glass-card add-card">
    <h3>Add Executable to Allowlist</h3>
    <form class="add-form" onsubmit={handleAddSubmit}>
      <div class="form-row">
        <input
          type="text"
          class="input-field mono"
          placeholder="Process name (e.g. eldenring.exe)"
          bind:value={newProcess}
        />
        <input
          type="text"
          class="input-field"
          placeholder="Optional notes (e.g. Offline singleplayer)"
          bind:value={newNotes}
        />
      </div>
      <div class="form-footer">
        <label class="checkbox-label">
          <input type="checkbox" bind:checked={newAutoInject} />
          <span>Auto-inject when this process launches</span>
        </label>
        <button type="submit" class="btn btn-primary btn-sm" disabled={!newProcess.trim()}>
          Add to Allowlist
        </button>
      </div>
    </form>
  </section>

  <section class="glass-card list-card">
    <div class="list-header">
      <strong>Allowlisted Processes ({settings.allowlist.length})</strong>
      <span>Never add Vanguard, EAC, BattlEye, or VAC-protected multiplayer titles.</span>
    </div>

    {#if settings.allowlist.length === 0}
      <div class="empty-state">
        No executables in your Mode B allowlist yet.
      </div>
    {:else}
      <div class="entries">
        {#each settings.allowlist as entry (entry.process_name)}
          <div class="entry-row">
            <div class="entry-info">
              <code class="entry-name">{entry.process_name}</code>
              {#if entry.notes}
                <span class="entry-notes">{entry.notes}</span>
              {/if}
            </div>
            <div class="entry-actions">
              <button
                type="button"
                class="btn btn-sm {entry.auto_inject ? 'btn-primary' : ''}"
                onclick={() => toggleAutoInject(entry)}
              >
                {entry.auto_inject ? 'Auto-Inject: ON' : 'Manual Prompt'}
              </button>
              <button
                type="button"
                class="btn btn-danger btn-sm"
                onclick={() => onRemoveAllowlist(entry.process_name)}
              >
                Remove
              </button>
            </div>
          </div>
        {/each}
      </div>
    {/if}
  </section>
</div>

{#if showRiskModal}
  <div class="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="anticheat-title">
    <div class="modal-card glass-card">
      <div class="pill pill-rose">Anti-Cheat &amp; Stability Warning</div>
      <h3 id="anticheat-title">DLL Hook Injection Carries Ban Risk</h3>
      <p>
        Mode B injects a native DirectX 11/12 DLL into the target game process. Kernel and user-mode anti-cheats (such as <strong>Vanguard, Easy Anti-Cheat, BattlEye, Ricochet, and VAC</strong>) may flag or ban accounts for unauthorized DLL injection.
      </p>
      <p class="modal-tip">
        For online or competitive games, keep <strong>Mode A (Windows Compositor)</strong> and run the game in <strong>Borderless Windowed</strong> mode. Only use Mode B for single-player or non-anti-cheat titles.
      </p>
      <div class="modal-actions">
        <button type="button" class="btn" onclick={cancelRiskModal}>
          Cancel (Stay Safe)
        </button>
        <button type="button" class="btn btn-danger" onclick={confirmRiskModal}>
          I Understand the Risk — Proceed
        </button>
      </div>
    </div>
  </div>
{/if}

<style>
  .allowlist-wrap {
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

  .mode-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 14px;
  }

  .mode-card {
    text-align: left;
    padding: 16px;
    cursor: pointer;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .mode-card.selected {
    border-color: rgba(29, 185, 84, 0.55);
    box-shadow: 0 0 24px rgba(29, 185, 84, 0.14);
  }

  .mode-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .active-tag {
    font-size: 11.5px;
    font-weight: 700;
    color: #6ee7a0;
  }

  .mode-card h3 {
    margin: 0;
    font-size: 15px;
  }

  .mode-card p {
    margin: 0;
    font-size: 12.5px;
    color: var(--text-secondary);
  }

  .add-card,
  .list-card {
    padding: 16px 18px;
  }

  .add-card h3 {
    margin: 0 0 12px;
    font-size: 14.5px;
  }

  .add-form {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .form-row {
    display: grid;
    grid-template-columns: 1fr 1.2fr;
    gap: 10px;
  }

  .form-footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  .checkbox-label {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 12.5px;
    color: var(--text-secondary);
    cursor: pointer;
  }

  .mono {
    font-family: var(--font-mono);
  }

  .list-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin-bottom: 12px;
    flex-wrap: wrap;
  }

  .list-header strong {
    font-size: 14px;
  }

  .list-header span {
    font-size: 12px;
    color: var(--text-muted);
  }

  .empty-state {
    padding: 20px;
    text-align: center;
    border-radius: 12px;
    background: rgba(8, 10, 15, 0.45);
    color: var(--text-muted);
    font-size: 13px;
  }

  .entries {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .entry-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 12px;
    border-radius: 12px;
    background: rgba(8, 10, 15, 0.52);
    border: 1px solid var(--border-subtle);
  }

  .entry-info {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .entry-name {
    font-family: var(--font-mono);
    font-size: 13px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .entry-notes {
    font-size: 12px;
    color: var(--text-muted);
  }

  .entry-actions {
    display: flex;
    gap: 8px;
  }

  .modal-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(4, 6, 10, 0.78);
    backdrop-filter: blur(8px);
    display: grid;
    place-items: center;
    padding: 24px;
    z-index: 100;
  }

  .modal-card {
    max-width: 480px;
    width: 100%;
    padding: 22px;
    border-color: rgba(244, 63, 94, 0.45);
    background: rgba(16, 19, 28, 0.96);
  }

  .modal-card h3 {
    margin: 12px 0 8px;
    font-size: 17px;
  }

  .modal-card p {
    margin: 0 0 10px;
    font-size: 13px;
    color: var(--text-secondary);
  }

  .modal-tip {
    padding: 10px 12px;
    border-radius: 10px;
    background: rgba(29, 185, 84, 0.08);
    border: 1px solid rgba(29, 185, 84, 0.25);
  }

  .modal-actions {
    display: flex;
    justify-content: flex-end;
    gap: 10px;
    margin-top: 16px;
  }
</style>
