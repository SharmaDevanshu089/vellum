<script lang="ts">
  import { defaultSettings, type HotkeyConfig, type VellumSettings } from '../types';

  interface Props {
    settings: VellumSettings;
    onUpdateSettings: (next: VellumSettings) => void;
  }

  let { settings, onUpdateSettings }: Props = $props();

  let capturing = $state<keyof HotkeyConfig | null>(null);
  let draftHotkeys = $derived<HotkeyConfig>({ ...settings.hotkeys });

  const hotkeyRows: { key: keyof HotkeyConfig; label: string; desc: string }[] = [
    {
      key: 'toggle_visibility',
      label: 'Toggle Overlay Visibility',
      desc: 'Show or hide the lyric overlay without stopping playback tracking',
    },
    {
      key: 'toggle_unlock',
      label: 'Unlock / Lock Overlay',
      desc: 'Switch between click-through mode and drag/resize toolbar mode',
    },
    {
      key: 'offset_earlier',
      label: 'Sync Offset -50ms (Earlier)',
      desc: 'Shift lyrics 50ms earlier when vocals feel ahead of the card',
    },
    {
      key: 'offset_later',
      label: 'Sync Offset +50ms (Later)',
      desc: 'Delay lyrics by 50ms when lyrics appear too early',
    },
  ];

  function formatKeyEvent(e: KeyboardEvent): string | null {
    if (['Control', 'Shift', 'Alt', 'Meta'].includes(e.key)) {
      return null;
    }
    const parts: string[] = [];
    if (e.ctrlKey) parts.push('Ctrl');
    if (e.altKey) parts.push('Alt');
    if (e.shiftKey) parts.push('Shift');

    let mainKey = e.key;
    if (mainKey.startsWith('Arrow')) mainKey = mainKey.replace('Arrow', '');
    if (mainKey === ' ') mainKey = 'Space';
    if (mainKey.length === 1) mainKey = mainKey.toUpperCase();
    parts.push(mainKey);
    return parts.join('+');
  }

  function handleWindowKeyDown(e: KeyboardEvent) {
    if (!capturing) return;
    e.preventDefault();
    e.stopPropagation();

    if (e.key === 'Escape') {
      capturing = null;
      return;
    }

    const combo = formatKeyEvent(e);
    if (!combo) return;

    const next = { ...draftHotkeys, [capturing]: combo };
    capturing = null;
    onUpdateSettings({ ...settings, hotkeys: next });
  }

  function resetDefaults() {
    const defaults = defaultSettings().hotkeys;
    onUpdateSettings({ ...settings, hotkeys: defaults });
  }
</script>

<svelte:window onkeydown={handleWindowKeyDown} />

<div class="shortcuts-wrap">
  <div class="section-intro">
    <div>
      <h2>Global Shortcuts</h2>
      <p>System-wide Win32 hotkeys active while the Vellum daemon is running.</p>
    </div>
    <button type="button" class="btn btn-sm" onclick={resetDefaults}>
      Reset Defaults
    </button>
  </div>

  <section class="glass-card shortcuts-card">
    {#each hotkeyRows as row}
      <div class="shortcut-row">
        <div class="shortcut-info">
          <strong>{row.label}</strong>
          <span>{row.desc}</span>
        </div>
        <button
          type="button"
          class="hotkey-btn {capturing === row.key ? 'recording' : ''}"
          onclick={() => (capturing = capturing === row.key ? null : row.key)}
        >
          {capturing === row.key ? 'Press key combo… (Esc to cancel)' : draftHotkeys[row.key]}
        </button>
      </div>
    {/each}
  </section>

  <section class="glass-card note-card">
    <strong>Built-in Daemon Hotkeys</strong>
    <p>
      In addition to your customizable bindings above, the daemon also binds
      <code>Ctrl+Shift+,</code> to open this Companion window and
      <code>Ctrl+Shift+M</code> to swap between Layout A and Layout B.
    </p>
  </section>
</div>

<style>
  .shortcuts-wrap {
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

  .shortcuts-card {
    padding: 8px 18px;
    display: flex;
    flex-direction: column;
  }

  .shortcut-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 14px 0;
    border-bottom: 1px solid var(--border-subtle);
  }

  .shortcut-row:last-child {
    border-bottom: none;
  }

  .shortcut-info strong {
    display: block;
    font-size: 13.5px;
    margin-bottom: 2px;
  }

  .shortcut-info span {
    font-size: 12px;
    color: var(--text-secondary);
  }

  .hotkey-btn {
    min-width: 170px;
    padding: 8px 14px;
    border-radius: 10px;
    border: 1px solid var(--border-strong);
    background: rgba(8, 10, 15, 0.78);
    color: var(--text-primary);
    font-family: var(--font-mono);
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
    transition: all 140ms ease;
  }

  .hotkey-btn:hover {
    border-color: var(--emerald);
  }

  .hotkey-btn.recording {
    border-color: var(--amber);
    background: rgba(245, 158, 11, 0.14);
    color: #fcd34d;
  }

  .note-card {
    padding: 15px 18px;
  }

  .note-card strong {
    display: block;
    font-size: 13.5px;
    margin-bottom: 4px;
  }

  .note-card p {
    margin: 0;
    font-size: 12.5px;
    color: var(--text-secondary);
  }

  code {
    font-family: var(--font-mono);
    font-size: 12px;
    padding: 2px 6px;
    border-radius: 6px;
    background: rgba(255, 255, 255, 0.08);
    color: #d1fae5;
  }
</style>
