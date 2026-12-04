import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import {
  defaultSettings,
  type ControlCommand,
  type LaunchContext,
  type UiInitialState,
} from './types';

function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export async function getLaunchContext(): Promise<LaunchContext> {
  if (!isTauriRuntime()) {
    return { route: null, reason: null };
  }
  return invoke<LaunchContext>('get_launch_context');
}

export async function getInitialState(): Promise<UiInitialState> {
  if (!isTauriRuntime()) {
    return {
      snapshot: null,
      settings: defaultSettings(),
      connected: false,
    };
  }
  return invoke<UiInitialState>('get_state');
}

export async function sendCommand(command: ControlCommand): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke('send_command', { command });
}

export async function closeToOverlay(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke('close_to_overlay');
}

export async function quitVellumCompletely(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke('quit_vellum_completely');
}

export async function minimizeWindow(): Promise<void> {
  if (!isTauriRuntime()) return;
  await getCurrentWindow().minimize();
}

export async function toggleMaximizeWindow(): Promise<void> {
  if (!isTauriRuntime()) return;
  await getCurrentWindow().toggleMaximize();
}

export async function listenEvent<T>(
  event: string,
  handler: (payload: T) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<T>(event, (e) => handler(e.payload));
}
