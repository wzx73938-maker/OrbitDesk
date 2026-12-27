import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type {
  AuditLogEntry,
  BootstrapPayload,
  DiagnosticsSnapshot,
  HitShape,
  OrbitDeskConfig,
  RuntimeSnapshot,
  SystemBarConfig,
  TrashOutcome,
  TrashStats,
} from './schema';

export function iconUrlForKey(cacheKey: string): string {
  if (!cacheKey) return '';
  return `http://orbiticon.localhost/${encodeURIComponent(cacheKey)}.png`;
}

export const orbitIpc = {
  getBootstrapState: () => invoke<BootstrapPayload>('get_bootstrap_state'),

  syncDesktopNow: () => invoke<BootstrapPayload>('sync_desktop_now'),

  autoClassifyDesktop: () => invoke<BootstrapPayload>('auto_classify_desktop'),

  launchItem: (targetPath: string, args?: string | null) =>
    invoke<void>('launch_item', { targetPath, args: args ?? null }),

  trashFiles: (paths: string[]) =>
    invoke<TrashOutcome[]>('trash_files', { paths }),

  restoreLastTrashed: (recordId?: string) =>
    invoke<{ restored: boolean; fileName?: string | null; message: string }>(
      'restore_last_trashed',
      { recordId: recordId ?? null },
    ),

  openTrashFolder: () => invoke<void>('open_trash_folder'),

  emptyTrash: () => invoke<void>('empty_trash'),

  queryTrashStats: () => invoke<TrashStats>('query_trash_stats'),

  setNativeIconsHidden: (hidden: boolean) =>
    invoke<RuntimeSnapshot>('set_native_icons_hidden', { hidden }),

  setPausedTakeover: (paused: boolean) =>
    invoke<RuntimeSnapshot>('set_paused_takeover', { paused }),

  setEditMode: (enabled: boolean) =>
    invoke<BootstrapPayload>('set_edit_mode', { enabled }),

  completeOnboarding: (hideNativeIcons: boolean) =>
    invoke<BootstrapPayload>('complete_onboarding', { hideNativeIcons }),

  setTheme: (themeId: string) =>
    invoke<OrbitDeskConfig>('set_theme', { themeId }),

  updateConfig: (config: OrbitDeskConfig) =>
    invoke<OrbitDeskConfig>('update_config', { config }),

  updateCanvasHitRegions: (shapes: HitShape[], dpr: number) =>
    invoke<void>('update_canvas_hit_regions', { shapes, dpr }),

  setLaunchAtStartup: (enabled: boolean) =>
    invoke<BootstrapPayload>('set_launch_at_startup', { enabled }),

  applySystemBarConfig: (barConfig: SystemBarConfig) =>
    invoke<BootstrapPayload>('apply_system_bar_config', { barConfig }),

  restoreSystemBar: () => invoke<BootstrapPayload>('restore_system_bar'),

  getSecurityAuditLog: (limit = 50) =>
    invoke<AuditLogEntry[]>('get_security_audit_log', { limit }),

  exportConfigJson: () => invoke<string>('export_config_json'),

  importConfigJson: (json: string) =>
    invoke<BootstrapPayload>('import_config_json', { json }),

  resetConfigToDefaults: () => invoke<BootstrapPayload>('reset_config_to_defaults'),

  getDiagnostics: () => invoke<DiagnosticsSnapshot>('get_diagnostics'),

  openSettingsWindow: () => invoke<void>('open_settings_window'),

  requestGracefulExit: () => invoke<void>('request_graceful_exit'),

  onStateUpdated: (cb: (payload: BootstrapPayload) => void): Promise<UnlistenFn> =>
    listen<BootstrapPayload>('orbitdesk://state-updated', (e) => cb(e.payload)),

  onPowerState: (
    cb: (payload: { hibernated: boolean; reason: string; onBattery: boolean }) => void,
  ): Promise<UnlistenFn> =>
    listen('orbitdesk://power-state', (e) =>
      cb(e.payload as { hibernated: boolean; reason: string; onBattery: boolean }),
    ),

  onToast: (
    cb: (payload: { level: 'info' | 'warn' | 'error'; title: string; detail?: string }) => void,
  ): Promise<UnlistenFn> =>
    listen('orbitdesk://toast', (e) =>
      cb(e.payload as { level: 'info' | 'warn' | 'error'; title: string; detail?: string }),
    ),
};
