<script lang="ts">
  import type { AttentionReason, OverlaySnapshot } from '../types';
  import {
    closeToOverlay,
    minimizeWindow,
    quitVellumCompletely,
    toggleMaximizeWindow,
  } from '../tauri';

  interface Props {
    connected: boolean;
    snapshot: OverlaySnapshot;
    attention: AttentionReason | null;
  }

  let { connected, snapshot, attention }: Props = $props();

  let menuOpen = $state(false);

  const daemonPill = $derived.by(() => {
    if (!connected) {
      return {
        label: 'Connecting…',
        className: 'pill-muted',
        dotColor: '#6e7891',
      };
    }
    if (attention || snapshot.attention) {
      return {
        label: 'Action Needed',
        className: 'pill-rose',
        dotColor: '#f43f5e',
      };
    }
    if (snapshot.source_status.status === 'rate_limited' || snapshot.source_status.status === 'error') {
      return {
        label: 'Fallback Active',
        className: 'pill-amber',
        dotColor: '#f59e0b',
      };
    }
    if (!snapshot.overlay_visible || snapshot.paused_by_user) {
      return {
        label: 'Overlay Paused',
        className: 'pill-muted',
        dotColor: '#a2acc2',
      };
    }
    return {
      label: 'Overlay Active',
      className: 'pill-emerald',
      dotColor: '#1db954',
    };
  });

  function handleWindowClick() {
    if (menuOpen) {
      menuOpen = false;
    }
  }
</script>

<svelte:window onclick={handleWindowClick} />

<header class="titlebar" data-tauri-drag-region>
  <div class="titlebar-left" data-tauri-drag-region>
    <div class="brand" data-tauri-drag-region>
      <div class="logo-mark" aria-hidden="true">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none">
          <path
            d="M4.5 6.5L12 18.5L19.5 6.5"
            stroke="#1db954"
            stroke-width="2.6"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
          <circle cx="12" cy="6.5" r="1.6" fill="#6ee7a0" />
        </svg>
      </div>
      <span class="brand-name" data-tauri-drag-region>Vellum</span>
      <span class="brand-sub" data-tauri-drag-region>Companion</span>
    </div>

    <div class="pill {daemonPill.className}" title="Live daemon status">
      <span class="status-dot" style:background={daemonPill.dotColor}></span>
      <span>{daemonPill.label}</span>
    </div>
  </div>

  <div class="titlebar-right">
    <div class="menu-wrap">
      <button
        type="button"
        class="win-btn menu-trigger"
        title="Vellum Menu"
        onclick={(e) => {
          e.stopPropagation();
          menuOpen = !menuOpen;
        }}
      >
        <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2">
          <circle cx="12" cy="5" r="1.2" fill="currentColor" />
          <circle cx="12" cy="12" r="1.2" fill="currentColor" />
          <circle cx="12" cy="19" r="1.2" fill="currentColor" />
        </svg>
      </button>

      {#if menuOpen}
        <div
          class="dropdown glass-card"
          role="menu"
          tabindex="-1"
          onclick={(e) => e.stopPropagation()}
          onkeydown={(e) => {
            if (e.key === 'Escape') menuOpen = false;
          }}
        >
          <button
            type="button"
            class="dropdown-item"
            onclick={() => {
              menuOpen = false;
              closeToOverlay();
            }}
          >
            <span>Close to Overlay</span>
            <span class="dropdown-hint">Keep daemon</span>
          </button>
          <div class="dropdown-sep"></div>
          <button
            type="button"
            class="dropdown-item danger"
            onclick={() => {
              menuOpen = false;
              quitVellumCompletely();
            }}
          >
            <span>Quit Vellum</span>
            <span class="dropdown-hint">Exit all</span>
          </button>
        </div>
      {/if}
    </div>

    <button type="button" class="win-btn" title="Minimize" onclick={minimizeWindow}>
      <span aria-hidden="true">—</span>
    </button>
    <button type="button" class="win-btn" title="Maximize" onclick={toggleMaximizeWindow}>
      <span aria-hidden="true">□</span>
    </button>
    <button
      type="button"
      class="win-btn close-btn"
      title="Close to Overlay (Daemon stays active)"
      onclick={closeToOverlay}
    >
      <span aria-hidden="true">✕</span>
    </button>
  </div>
</header>

<style>
  .titlebar {
    height: 48px;
    padding: 0 12px 0 16px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    border-bottom: 1px solid var(--border-subtle);
    background: rgba(11, 13, 18, 0.88);
    backdrop-filter: blur(20px);
    -webkit-backdrop-filter: blur(20px);
    position: relative;
    z-index: 40;
    flex-shrink: 0;
  }

  .titlebar-left {
    display: flex;
    align-items: center;
    gap: 14px;
    min-width: 0;
  }

  .brand {
    display: flex;
    align-items: center;
    gap: 9px;
  }

  .logo-mark {
    width: 26px;
    height: 26px;
    border-radius: 8px;
    background: linear-gradient(145deg, rgba(29, 185, 84, 0.2), rgba(19, 24, 36, 0.95));
    border: 1px solid rgba(29, 185, 84, 0.35);
    display: grid;
    place-items: center;
    box-shadow: 0 0 16px rgba(29, 185, 84, 0.16);
  }

  .brand-name {
    font-size: 14.5px;
    font-weight: 700;
    letter-spacing: -0.02em;
    color: var(--text-primary);
  }

  .brand-sub {
    font-size: 12px;
    font-weight: 500;
    color: var(--text-muted);
  }

  .status-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    box-shadow: 0 0 8px currentColor;
  }

  .titlebar-right {
    display: flex;
    align-items: center;
    gap: 4px;
  }

  .win-btn {
    width: 34px;
    height: 30px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--text-secondary);
    display: grid;
    place-items: center;
    font-size: 13px;
    cursor: pointer;
    transition: background 130ms ease, color 130ms ease;
  }

  .win-btn:hover {
    background: rgba(255, 255, 255, 0.08);
    color: var(--text-primary);
  }

  .close-btn:hover {
    background: rgba(29, 185, 84, 0.18);
    color: #6ee7a0;
  }

  .menu-wrap {
    position: relative;
    margin-right: 4px;
  }

  .dropdown {
    position: absolute;
    top: calc(100% + 6px);
    right: 0;
    width: 210px;
    padding: 6px;
    background: rgba(16, 20, 29, 0.96);
    border: 1px solid var(--border-strong);
    border-radius: 12px;
    z-index: 60;
  }

  .dropdown-item {
    width: 100%;
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 10px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--text-primary);
    font-size: 12.5px;
    font-weight: 500;
    cursor: pointer;
    text-align: left;
    transition: background 120ms ease;
  }

  .dropdown-item:hover {
    background: rgba(255, 255, 255, 0.08);
  }

  .dropdown-item.danger {
    color: #fda4af;
  }

  .dropdown-item.danger:hover {
    background: rgba(244, 63, 94, 0.16);
  }

  .dropdown-hint {
    font-size: 11px;
    color: var(--text-muted);
  }

  .dropdown-sep {
    height: 1px;
    margin: 5px 4px;
    background: var(--border-subtle);
  }
</style>
