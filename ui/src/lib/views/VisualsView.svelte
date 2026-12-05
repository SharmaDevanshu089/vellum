<script lang="ts">
  import type { LayoutMode, OverlaySnapshot, VellumSettings } from '../types';

  interface Props {
    settings: VellumSettings;
    snapshot: OverlaySnapshot;
    onUpdateSettings: (next: VellumSettings) => void;
    onSetOffset: (offsetMs: number) => void;
    onToggleUnlock: () => void;
    onTogglePause: () => void;
  }

  let {
    settings,
    snapshot,
    onUpdateSettings,
    onSetOffset,
    onToggleUnlock,
    onTogglePause,
  }: Props = $props();

  function setLayout(mode: LayoutMode) {
    onUpdateSettings({ ...settings, layout_mode: mode });
  }

  function handleOpacityInput(e: Event) {
    const val = parseFloat((e.currentTarget as HTMLInputElement).value);
    onUpdateSettings({ ...settings, overall_opacity: val });
  }

  function handleOffsetInput(e: Event) {
    const val = parseInt((e.currentTarget as HTMLInputElement).value, 10);
    onSetOffset(val);
  }

  const primaryBounds = $derived(
    settings.monitor_bounds['primary'] ?? {
      monitor_id: 'primary',
      x: 120,
      y: 120,
      width: 560,
      height: 260,
    },
  );

  function setOverlaySize(width: number, height: number) {
    const nextBounds = {
      ...primaryBounds,
      monitor_id: 'primary',
      width,
      height,
    };
    onUpdateSettings({
      ...settings,
      monitor_bounds: {
        ...settings.monitor_bounds,
        primary: nextBounds,
      },
    });
  }

  function handleWidthInput(e: Event) {
    const width = parseInt((e.currentTarget as HTMLInputElement).value, 10);
    setOverlaySize(width, primaryBounds.height);
  }

  function handleHeightInput(e: Event) {
    const height = parseInt((e.currentTarget as HTMLInputElement).value, 10);
    setOverlaySize(primaryBounds.width, height);
  }

  function handleWordScaleInput(e: Event) {
    const val = parseFloat((e.currentTarget as HTMLInputElement).value);
    onUpdateSettings({ ...settings, word_scale_factor: val });
  }

  function handleShadowInput(e: Event) {
    const val = parseFloat((e.currentTarget as HTMLInputElement).value);
    onUpdateSettings({ ...settings, shadow_intensity: val });
  }
</script>

<div class="visuals-wrap">
  <div class="section-intro">
    <div>
      <h2>Visuals &amp; Timing</h2>
      <p>Fine-tune opacity, shader layout, lyric sync offset, and karaoke effects in real time.</p>
    </div>
    <div class="header-actions">
      <button type="button" class="btn btn-sm" onclick={onToggleUnlock}>
        {snapshot.unlocked ? 'Lock Overlay' : 'Unlock & Drag'}
      </button>
      <button type="button" class="btn btn-sm" onclick={onTogglePause}>
        {snapshot.paused_by_user ? 'Resume Overlay' : 'Pause Overlay'}
      </button>
    </div>
  </div>

  <div class="layout-cards">
    <button
      type="button"
      class="layout-card glass-card glass-card-interactive {settings.layout_mode === 'frosted_mesh_card' ? 'selected' : ''}"
      onclick={() => setLayout('frosted_mesh_card')}
    >
      <div class="preview-box frosted">
        <div class="orb orb-1"></div>
        <div class="orb orb-2"></div>
        <div class="preview-lines">
          <span class="p-active">Frosted Mesh Card</span>
          <span class="p-next">1px specular rim · 5 drifting orbs</span>
        </div>
      </div>
      <div class="layout-meta">
        <strong>Layout A · Frosted Mesh Card</strong>
        <span>22px rounded SDF glass card with album-adaptive liquid mesh</span>
      </div>
    </button>

    <button
      type="button"
      class="layout-card glass-card glass-card-interactive {settings.layout_mode === 'borderless_hud' ? 'selected' : ''}"
      onclick={() => setLayout('borderless_hud')}
    >
      <div class="preview-box borderless">
        <div class="preview-lines">
          <span class="p-active">Borderless HUD</span>
          <span class="p-next">Soft ambient shadow · No card border</span>
        </div>
      </div>
      <div class="layout-meta">
        <strong>Layout B · Borderless HUD</strong>
        <span>Transparent target with multi-layered luminance shadows</span>
      </div>
    </button>
  </div>

  <section class="glass-card sliders-card">
    <div class="slider-row">
      <div class="slider-head">
        <div>
          <strong>Overall Opacity</strong>
          <span>Controls compositor card and lyric stack alpha</span>
        </div>
        <span class="mono-pill">{Math.round(settings.overall_opacity * 100)}%</span>
      </div>
      <input
        type="range"
        min="0.25"
        max="1"
        step="0.01"
        value={settings.overall_opacity}
        oninput={handleOpacityInput}
        class="vellum-slider"
      />
    </div>

    <div class="slider-row">
      <div class="slider-head">
        <div>
          <strong>Lyric Sync Offset</strong>
          <span>Negative shifts lyrics earlier; positive delays them</span>
        </div>
        <div class="offset-actions">
          <span class="mono-pill">
            {settings.lyric_offset_ms >= 0 ? `+${settings.lyric_offset_ms}` : settings.lyric_offset_ms} ms
          </span>
          <button type="button" class="btn btn-sm" onclick={() => onSetOffset(0)}>
            Reset
          </button>
        </div>
      </div>
      <input
        type="range"
        min="-2000"
        max="2000"
        step="25"
        value={settings.lyric_offset_ms}
        oninput={handleOffsetInput}
        class="vellum-slider"
      />
    </div>
  </section>

  <section class="glass-card sliders-card">
    <div class="slider-head">
      <div>
        <strong>Overlay Size &amp; Typography Scale</strong>
        <span>Typography scales proportionally; drag corners or edges while unlocked</span>
      </div>
      <div class="offset-actions">
        <button
          type="button"
          class="btn btn-sm"
          onclick={() => setOverlaySize(460, 210)}
        >
          Compact
        </button>
        <button
          type="button"
          class="btn btn-sm"
          onclick={() => setOverlaySize(560, 260)}
        >
          Balanced
        </button>
        <button
          type="button"
          class="btn btn-sm"
          onclick={() => setOverlaySize(720, 340)}
        >
          Theater
        </button>
      </div>
    </div>

    <div class="slider-row">
      <div class="slider-head">
        <div>
          <strong>Width</strong>
          <span>Horizontal card span</span>
        </div>
        <span class="mono-pill">{primaryBounds.width} px</span>
      </div>
      <input
        type="range"
        min="340"
        max="1100"
        step="10"
        value={primaryBounds.width}
        oninput={handleWidthInput}
        class="vellum-slider"
      />
    </div>

    <div class="slider-row">
      <div class="slider-head">
        <div>
          <strong>Height</strong>
          <span>Vertical card height &amp; lyric scale</span>
        </div>
        <span class="mono-pill">{primaryBounds.height} px</span>
      </div>
      <input
        type="range"
        min="160"
        max="560"
        step="10"
        value={primaryBounds.height}
        oninput={handleHeightInput}
        class="vellum-slider"
      />
    </div>
    <div class="slider-row">
      <div class="slider-head">
        <div>
          <strong>Current Word Scale Pop</strong>
          <span>Enlarges the currently sung word smoothly ({settings.word_scale_factor.toFixed(2)}×)</span>
        </div>
        <span class="mono-pill">{settings.word_scale_factor.toFixed(2)}×</span>
      </div>
      <input
        type="range"
        min="1.0"
        max="1.45"
        step="0.05"
        value={settings.word_scale_factor}
        oninput={handleWordScaleInput}
        disabled={!settings.enable_word_scale}
        class="vellum-slider"
      />
    </div>

    <div class="slider-row">
      <div class="slider-head">
        <div>
          <strong>Shadow &amp; Glow Intensity</strong>
          <span>Keep low for crisp text without heavy blur haze</span>
        </div>
        <span class="mono-pill">{Math.round(settings.shadow_intensity * 100)}%</span>
      </div>
      <input
        type="range"
        min="0"
        max="1"
        step="0.05"
        value={settings.shadow_intensity}
        oninput={handleShadowInput}
        class="vellum-slider"
      />
    </div>
  </section>

  <section class="glass-card switches-card">
    <label class="switch-row">
      <div>
        <strong>True Word-Sync Providers (NetEase YRC)</strong>
        <span>Fetch real per-word timestamps when LRCLIB only has line-level LRC</span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={settings.enable_word_sync_providers}
        aria-label="True Word-Sync Providers"
        class="switch {settings.enable_word_sync_providers ? 'checked' : ''}"
        onclick={() =>
          onUpdateSettings({
            ...settings,
            enable_word_sync_providers: !settings.enable_word_sync_providers,
          })}
      >
        <span class="switch-thumb"></span>
      </button>
    </label>

    <label class="switch-row">
      <div>
        <strong>Album-Adaptive Colors</strong>
        <span>Shift overlay colors dynamically from album art (off = clean neutral)</span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={settings.enable_adaptive_colors}
        aria-label="Album-Adaptive Colors"
        class="switch {settings.enable_adaptive_colors ? 'checked' : ''}"
        onclick={() =>
          onUpdateSettings({
            ...settings,
            enable_adaptive_colors: !settings.enable_adaptive_colors,
          })}
      >
        <span class="switch-thumb"></span>
      </button>
    </label>
    <label class="switch-row">
      <div>
        <strong>Current Word Scale Pop</strong>
        <span>Scale up the active word to {settings.word_scale_factor.toFixed(2)}× as it is sung</span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={settings.enable_word_scale}
        aria-label="Current Word Scale Pop"
        class="switch {settings.enable_word_scale ? 'checked' : ''}"
        onclick={() =>
          onUpdateSettings({ ...settings, enable_word_scale: !settings.enable_word_scale })}
      >
        <span class="switch-thumb"></span>
      </button>
    </label>

    <label class="switch-row">
      <div>
        <strong>Word Contrast Borders</strong>
        <span>Crisp dark outline around active words for maximum readability</span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={settings.enable_word_borders}
        aria-label="Word Contrast Borders"
        class="switch {settings.enable_word_borders ? 'checked' : ''}"
        onclick={() =>
          onUpdateSettings({ ...settings, enable_word_borders: !settings.enable_word_borders })}
      >
        <span class="switch-thumb"></span>
      </button>
    </label>

    <label class="switch-row">
      <div>
        <strong>Invert Backdrop Colors (Mode B)</strong>
        <span>Minecraft-style 1 - background color inversion in OpenGL hooks (high-contrast monochrome in DirectX)</span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={settings.invert_backdrop}
        aria-label="Invert Backdrop Colors (Mode B)"
        class="switch {settings.invert_backdrop ? 'checked' : ''}"
        onclick={() =>
          onUpdateSettings({ ...settings, invert_backdrop: !settings.invert_backdrop })}
      >
        <span class="switch-thumb"></span>
      </button>
    </label>

    <label class="switch-row">
      <div>
        <strong>Kinetic Inter-Line Glide</strong>
        <span>30 ms staggered upward spring cascade &amp; active-line bloom</span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={settings.enable_line_animations}
        aria-label="Kinetic Inter-Line Glide"
        class="switch {settings.enable_line_animations ? 'checked' : ''}"
        onclick={() =>
          onUpdateSettings({
            ...settings,
            enable_line_animations: !settings.enable_line_animations,
          })}
      >
        <span class="switch-thumb"></span>
      </button>
    </label>

    <label class="switch-row">
      <div>
        <strong>Depth-of-Field Blur</strong>
        <span>Soft Gaussian blur on past and upcoming lyric lines</span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={settings.enable_depth_blur}
        aria-label="Depth-of-Field Blur"
        class="switch {settings.enable_depth_blur ? 'checked' : ''}"
        onclick={() =>
          onUpdateSettings({ ...settings, enable_depth_blur: !settings.enable_depth_blur })}
      >
        <span class="switch-thumb"></span>
      </button>
    </label>

    <label class="switch-row">
      <div>
        <strong>Card Specular Border</strong>
        <span>Subtle album-tinted 1.25 px glass rim around Layout A</span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={settings.enable_card_border}
        aria-label="Card Specular Border"
        class="switch {settings.enable_card_border ? 'checked' : ''}"
        onclick={() =>
          onUpdateSettings({ ...settings, enable_card_border: !settings.enable_card_border })}
      >
        <span class="switch-thumb"></span>
      </button>
    </label>

    <label class="switch-row">
      <div>
        <strong>Auto-Fade When Paused</strong>
        <span>Smoothly fade the overlay out after 3 s of pause or silence</span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={settings.enable_auto_fade}
        aria-label="Auto-Fade When Paused"
        class="switch {settings.enable_auto_fade ? 'checked' : ''}"
        onclick={() =>
          onUpdateSettings({ ...settings, enable_auto_fade: !settings.enable_auto_fade })}
      >
        <span class="switch-thumb"></span>
      </button>
    </label>

    <label class="switch-row">
      <div>
        <strong>Romanization</strong>
        <span>Display phonetic romanized reading beneath non-Latin lyrics</span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={settings.enable_romanization}
        aria-label="Romanization"
        class="switch {settings.enable_romanization ? 'checked' : ''}"
        onclick={() =>
          onUpdateSettings({ ...settings, enable_romanization: !settings.enable_romanization })}
      >
        <span class="switch-thumb"></span>
      </button>
    </label>

    <label class="switch-row">
      <div>
        <strong>Word-Level Karaoke Sweep</strong>
        <span>Feathered gradient sweep and micro-lift per word when timed</span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={settings.enable_word_karaoke}
        aria-label="Word-Level Karaoke Sweep"
        class="switch {settings.enable_word_karaoke ? 'checked' : ''}"
        onclick={() =>
          onUpdateSettings({ ...settings, enable_word_karaoke: !settings.enable_word_karaoke })}
      >
        <span class="switch-thumb"></span>
      </button>
    </label>

    <label class="switch-row">
      <div>
        <strong>Interlude Breathing Dots</strong>
        <span>Animated • • • progress indicator during &gt;4s instrumental breaks</span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={settings.show_interlude_dots}
        aria-label="Interlude Breathing Dots"
        class="switch {settings.show_interlude_dots ? 'checked' : ''}"
        onclick={() =>
          onUpdateSettings({ ...settings, show_interlude_dots: !settings.show_interlude_dots })}
      >
        <span class="switch-thumb"></span>
      </button>
    </label>
  </section>
</div>

<style>
  .visuals-wrap {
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

  .header-actions {
    display: flex;
    gap: 8px;
  }

  .layout-cards {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 14px;
  }

  .layout-card {
    padding: 14px;
    text-align: left;
    cursor: pointer;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .layout-card.selected {
    border-color: rgba(29, 185, 84, 0.55);
    box-shadow: 0 0 26px rgba(29, 185, 84, 0.14);
  }

  .preview-box {
    position: relative;
    height: 92px;
    border-radius: 14px;
    overflow: hidden;
    display: grid;
    place-items: center;
    padding: 12px;
  }

  .preview-box.frosted {
    background: rgba(20, 25, 38, 0.9);
    border: 1px solid rgba(255, 255, 255, 0.18);
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.22);
  }

  .preview-box.borderless {
    background: radial-gradient(circle at center, rgba(255, 255, 255, 0.06), rgba(8, 10, 15, 0.9));
    border: 1px dashed rgba(255, 255, 255, 0.12);
  }

  .orb {
    position: absolute;
    border-radius: 50%;
    filter: blur(18px);
    opacity: 0.65;
  }

  .orb-1 {
    width: 90px;
    height: 90px;
    background: #1db954;
    top: -22px;
    left: -10px;
  }

  .orb-2 {
    width: 90px;
    height: 90px;
    background: #3b82f6;
    bottom: -24px;
    right: -10px;
  }

  .preview-lines {
    position: relative;
    z-index: 1;
    text-align: center;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .p-active {
    font-size: 14px;
    font-weight: 700;
    text-shadow: 0 2px 12px rgba(0, 0, 0, 0.8);
  }

  .p-next {
    font-size: 11.5px;
    color: var(--text-secondary);
  }

  .layout-meta {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .layout-meta strong {
    font-size: 13.5px;
  }

  .layout-meta span {
    font-size: 12px;
    color: var(--text-secondary);
  }

  .sliders-card,
  .switches-card {
    padding: 18px;
    display: flex;
    flex-direction: column;
    gap: 18px;
  }

  .slider-row {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .slider-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  .slider-head strong {
    display: block;
    font-size: 13.5px;
  }

  .slider-head span {
    font-size: 12px;
    color: var(--text-secondary);
  }

  .offset-actions {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .mono-pill {
    font-family: var(--font-mono);
    font-size: 12px;
    font-weight: 600;
    padding: 4px 10px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.07);
    border: 1px solid var(--border-subtle);
    color: var(--text-primary) !important;
  }

  .switch-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    cursor: pointer;
  }

  .switch-row strong {
    display: block;
    font-size: 13.5px;
  }

  .switch-row span {
    font-size: 12px;
    color: var(--text-secondary);
  }
</style>
