export type PlaybackSource = 'gsmtc' | 'spotify_pkce';
export type RenderMode = 'compositor' | 'dll_hook';
export type LayoutMode = 'frosted_mesh_card' | 'borderless_hud';

export type SourceStatus =
  | { status: 'disconnected' }
  | { status: 'connecting' }
  | { status: 'connected' }
  | { status: 'rate_limited'; retry_after_secs: number }
  | { status: 'error'; message: string };

export type AttentionReason =
  | { reason: 'spotify_auth_required' }
  | { reason: 'spotify_token_expired' }
  | { reason: 'lyrics_not_found' }
  | { reason: 'hook_injection_failed'; process_name: string; message: string }
  | { reason: 'game_allowlist_prompt'; pid: number; process_name: string };

export interface TrackMetadata {
  title: string;
  artist: string;
  album: string | null;
  duration_ms: number;
  track_id: string | null;
  artwork_url: string | null;
}

export interface PaletteColors {
  stops: [number, number, number, number][];
}

export interface OverlaySnapshot {
  playing: boolean;
  paused_by_user: boolean;
  overlay_visible: boolean;
  unlocked: boolean;
  position_ms: number;
  lyric_offset_ms: number;
  overall_opacity: number;
  source: PlaybackSource;
  source_status: SourceStatus;
  render_mode: RenderMode;
  layout_mode: LayoutMode;
  track: TrackMetadata | null;
  palette: PaletteColors;
  prev_line: string | null;
  active_line: string | null;
  romanized_line: string | null;
  next_line_1: string | null;
  next_line_2: string | null;
  interlude_active: boolean;
  interlude_progress: number;
  attention: AttentionReason | null;
}

export interface MonitorBounds {
  monitor_id: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface HotkeyConfig {
  toggle_visibility: string;
  toggle_unlock: string;
  offset_earlier: string;
  offset_later: string;
}

export interface AllowlistEntry {
  process_name: string;
  auto_inject: boolean;
  notes: string | null;
}

export interface VellumSettings {
  onboarding_complete: boolean;
  playback_source: PlaybackSource;
  render_mode: RenderMode;
  layout_mode: LayoutMode;
  overall_opacity: number;
  lyric_offset_ms: number;
  enable_romanization: boolean;
  enable_word_karaoke: boolean;
  enable_word_scale: boolean;
  word_scale_factor: number;
  enable_word_borders: boolean;
  enable_card_border: boolean;
  enable_adaptive_colors: boolean;
  shadow_intensity: number;
  enable_line_animations: boolean;
  enable_depth_blur: boolean;
  enable_auto_fade: boolean;
  invert_backdrop: boolean;
  enable_word_sync_providers: boolean;
  show_interlude_dots: boolean;
  spotify_client_id: string | null;
  hotkeys: HotkeyConfig;
  monitor_bounds: Record<string, MonitorBounds>;
  allowlist: AllowlistEntry[];
  auto_inject_focused_game: boolean;
}

export type ControlCommand =
  | { cmd: 'apply_settings'; payload: VellumSettings }
  | { cmd: 'adjust_offset'; payload: { delta_ms: number } }
  | { cmd: 'set_offset'; payload: { offset_ms: number } }
  | { cmd: 'switch_source'; payload: PlaybackSource }
  | { cmd: 'start_spotify_pkce' }
  | { cmd: 'disconnect_spotify' }
  | { cmd: 'save_spotify_sp_dc'; payload: { sp_dc: string } }
  | { cmd: 'clear_spotify_sp_dc' }
  | { cmd: 'toggle_unlock' }
  | { cmd: 'set_unlocked'; payload: boolean }
  | { cmd: 'toggle_pause' }
  | { cmd: 'add_allowlist_entry'; payload: AllowlistEntry }
  | { cmd: 'remove_allowlist_entry'; payload: { process_name: string } }
  | { cmd: 'inject_hook'; payload: { pid: number; process_name: string } }
  | { cmd: 'eject_hook'; payload: { pid: number } }
  | { cmd: 'complete_onboarding' }
  | { cmd: 'request_state' }
  | { cmd: 'shutdown_daemon' };

export interface LaunchContext {
  route: string | null;
  reason: string | null;
}

export interface UiInitialState {
  snapshot: OverlaySnapshot | null;
  settings: VellumSettings;
  connected: boolean;
}

export interface HookStatusPayload {
  active: boolean;
  pid: number | null;
  process_name: string | null;
  message: string | null;
}

export type NavTab = 'home' | 'onboarding' | 'visuals' | 'shortcuts' | 'allowlist';

export function defaultSettings(): VellumSettings {
  return {
    onboarding_complete: false,
    playback_source: 'gsmtc',
    render_mode: 'compositor',
    layout_mode: 'frosted_mesh_card',
    overall_opacity: 0.92,
    lyric_offset_ms: 0,
    enable_romanization: true,
    enable_word_karaoke: true,
    enable_word_scale: true,
    word_scale_factor: 1.25,
    enable_word_borders: true,
    enable_card_border: true,
    enable_adaptive_colors: false,
    shadow_intensity: 0.25,
    enable_line_animations: true,
    enable_depth_blur: true,
    enable_auto_fade: true,
    invert_backdrop: false,
    enable_word_sync_providers: true,
    show_interlude_dots: true,
    spotify_client_id: null,
    hotkeys: {
      toggle_visibility: 'Ctrl+Shift+L',
      toggle_unlock: 'Ctrl+Shift+U',
      offset_earlier: 'Ctrl+Shift+Left',
      offset_later: 'Ctrl+Shift+Right',
    },
    monitor_bounds: {},
    allowlist: [],
    auto_inject_focused_game: false,
  };
}

export function defaultSnapshot(): OverlaySnapshot {
  return {
    playing: false,
    paused_by_user: false,
    overlay_visible: true,
    unlocked: false,
    position_ms: 0,
    lyric_offset_ms: 0,
    overall_opacity: 0.92,
    source: 'gsmtc',
    source_status: { status: 'disconnected' },
    render_mode: 'compositor',
    layout_mode: 'frosted_mesh_card',
    track: null,
    palette: {
      stops: [
        [0.12, 0.14, 0.22, 0.92],
        [0.24, 0.18, 0.36, 0.92],
        [0.95, 0.95, 0.98, 1.0],
        [0.72, 0.76, 0.88, 0.85],
        [0.45, 0.78, 0.98, 1.0],
      ],
    },
    prev_line: null,
    active_line: null,
    romanized_line: null,
    next_line_1: null,
    next_line_2: null,
    interlude_active: false,
    interlude_progress: 0,
    attention: null,
  };
}
