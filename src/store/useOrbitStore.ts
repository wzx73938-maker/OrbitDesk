import { create } from 'zustand';
import { orbitIpc } from '@/shared/ipc';
import type {
  AnchorItem,
  AnchorMorphology,
  AuditLogEntry,
  BootstrapPayload,
  DiagnosticsSnapshot,
  OrbitDeskConfig,
  PhysicsAnchor,
  RuntimeSnapshot,
  SystemBarConfig,
  ThemeId,
  TrashOutcome,
} from '@/shared/schema';
import { applyThemeToDocument } from '@/shared/themes';
import type { UnlistenFn } from '@tauri-apps/api/event';

export interface ToastItem {
  id: string;
  level: 'info' | 'warn' | 'error';
  title: string;
  detail?: string;
  createdAt: number;
}

export interface PowerState {
  hibernated: boolean;
  reason: string;
  onBattery: boolean;
}

interface OrbitStoreState {
  config: OrbitDeskConfig | null;
  runtime: RuntimeSnapshot | null;
  toasts: ToastItem[];
  powerState: PowerState;
  initialized: boolean;
  bootstrapping: boolean;
  syncing: boolean;
  classifying: boolean;

  bootstrap: () => Promise<void>;
  pushToast: (toast: Omit<ToastItem, 'id' | 'createdAt'>, durationMs?: number) => void;
  dismissToast: (id: string) => void;

  setTheme: (themeId: ThemeId) => Promise<void>;
  setNativeIconsHidden: (hidden: boolean) => Promise<void>;
  setPausedTakeover: (paused: boolean) => Promise<void>;
  setEditMode: (enabled: boolean) => Promise<void>;
  completeOnboarding: (hideNativeIcons: boolean) => Promise<void>;
  syncDesktopNow: () => Promise<BootstrapPayload | null>;
  autoClassifyDesktop: () => Promise<BootstrapPayload | null>;
  launchItem: (targetPath: string, args?: string | null) => Promise<void>;
  trashFiles: (paths: string[]) => Promise<TrashOutcome[]>;
  restoreLastTrashed: (
    recordId?: string,
  ) => Promise<{ restored: boolean; fileName?: string | null; message: string }>;
  openTrashFolder: () => Promise<void>;
  emptyTrash: () => Promise<void>;

  setLaunchAtStartup: (enabled: boolean) => Promise<void>;
  applySystemBarConfig: (barConfig: SystemBarConfig) => Promise<void>;
  restoreSystemBar: () => Promise<void>;
  getSecurityAuditLog: (limit?: number) => Promise<AuditLogEntry[]>;
  exportConfigJson: () => Promise<string | null>;
  importConfigJson: (json: string) => Promise<boolean>;
  resetConfigToDefaults: () => Promise<void>;
  getDiagnostics: () => Promise<DiagnosticsSnapshot | null>;

  updateConfigLocal: (config: OrbitDeskConfig) => void;
  updateConfig: (config: OrbitDeskConfig) => Promise<void>;

  addAnchor: (morphology: AnchorMorphology) => Promise<string | null>;
  removeAnchor: (anchorId: string) => Promise<void>;
  duplicateAnchor: (anchorId: string) => Promise<string | null>;
  togglePinItem: (anchorId: string, itemId: string) => Promise<void>;
  moveItemToAnchor: (
    fromAnchorId: string,
    toAnchorId: string,
    itemId: string,
  ) => Promise<void>;

  openSettingsWindow: () => Promise<void>;
  requestGracefulExit: () => Promise<void>;
}

let listenersRegistered = false;
let bootstrapPromise: Promise<void> | null = null;
const unlistenHandles: UnlistenFn[] = [];
const toastTimers = new Map<string, number>();

function makeId(prefix: string): string {
  return `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
}

function clampRatio(v: number, min = 0.04, max = 0.96): number {
  return Math.max(min, Math.min(max, v));
}

function sortPinnedFirst(items: AnchorItem[]): AnchorItem[] {
  const pinned: AnchorItem[] = [];
  const normal: AnchorItem[] = [];
  for (const item of items) {
    if (item.pinned) pinned.push(item);
    else normal.push(item);
  }
  return [...pinned, ...normal];
}

function createDefaultAnchor(
  morphology: AnchorMorphology,
  existingAnchors: PhysicsAnchor[],
  primaryMonitorId: string,
): PhysicsAnchor {
  const sameKindCount = existingAnchors.filter((a) => a.morphology === morphology).length;
  const id = makeId(`anchor-${morphology}`);

  if (morphology === 'rope') {
    const yRatio = clampRatio(0.06 + sameKindCount * 0.14, 0.04, 0.52);
    return {
      id,
      name: sameKindCount === 0 ? '顶部吊绳' : `吊绳 #${sameKindCount + 1}`,
      enabled: true,
      monitorId: primaryMonitorId,
      morphology: 'rope',
      anchorPoints: [
        {
          monitorId: primaryMonitorId,
          xRatio: 0.12,
          yRatio,
          offsetX: 0,
          offsetY: 0,
          snapEdge: sameKindCount === 0 ? 'top' : 'none',
        },
        {
          monitorId: primaryMonitorId,
          xRatio: 0.88,
          yRatio,
          offsetX: 0,
          offsetY: 0,
          snapEdge: sameKindCount === 0 ? 'top' : 'none',
        },
      ],
      morphologyConfig: {
        ropeSag: 0.22,
      },
      physicsParams: {
        stiffness: 0.9,
        damping: 0.93,
        gravity: 980,
        swayAmplitude: 0.85,
      },
      hoverStyle: 'fisheye',
      hoverScale: 1.62,
      compactMode: false,
      maxVisibleItems: 14,
      items: [],
    };
  }

  if (morphology === 'branch') {
    const onLeft = sameKindCount % 2 === 0;
    const yRatio = clampRatio(0.32 + Math.floor(sameKindCount / 2) * 0.22, 0.18, 0.78);
    return {
      id,
      name: sameKindCount === 0 ? '侧翼树枝' : `树枝 #${sameKindCount + 1}`,
      enabled: true,
      monitorId: primaryMonitorId,
      morphology: 'branch',
      anchorPoints: [
        {
          monitorId: primaryMonitorId,
          xRatio: onLeft ? 0.0 : 1.0,
          yRatio,
          offsetX: 0,
          offsetY: 0,
          snapEdge: onLeft ? 'left' : 'right',
        },
      ],
      morphologyConfig: {
        branchAngleDeg: onLeft ? -14 : -166,
        branchSpreadDeg: 58,
        branchLengthPx: 300,
      },
      physicsParams: {
        stiffness: 0.88,
        damping: 0.92,
        gravity: 780,
        swayAmplitude: 1.0,
      },
      hoverStyle: 'fan',
      hoverScale: 1.5,
      compactMode: false,
      maxVisibleItems: 12,
      items: [],
    };
  }

  // Orbit morphology
  const xRatio = clampRatio(0.76 - sameKindCount * 0.22, 0.22, 0.84);
  const yRatio = clampRatio(0.46 + (sameKindCount % 2) * 0.16, 0.24, 0.74);
  return {
    id,
    name: sameKindCount === 0 ? '引力星轨' : `星轨 #${sameKindCount + 1}`,
    enabled: true,
    monitorId: primaryMonitorId,
    morphology: 'orbit',
    anchorPoints: [
      {
        monitorId: primaryMonitorId,
        xRatio,
        yRatio,
        offsetX: 0,
        offsetY: 0,
        snapEdge: 'none',
      },
    ],
    morphologyConfig: {
      orbitRadiusPx: 148,
      orbitAutoRotateSpeed: 0.28,
    },
    physicsParams: {
      stiffness: 0.9,
      damping: 0.94,
      gravity: 640,
      swayAmplitude: 0.65,
    },
    hoverStyle: 'fisheye',
    hoverScale: 1.55,
    compactMode: false,
    maxVisibleItems: 12,
    items: [],
  };
}

export const useOrbitStore = create<OrbitStoreState>((set, get) => ({
  config: null,
  runtime: null,
  toasts: [],
  powerState: {
    hibernated: false,
    reason: 'active',
    onBattery: false,
  },
  initialized: false,
  bootstrapping: false,
  syncing: false,
  classifying: false,

  pushToast: (toast, durationMs = 4200) => {
    const id = makeId('toast');
    const item: ToastItem = {
      ...toast,
      id,
      createdAt: Date.now(),
    };
    set((state) => ({
      toasts: [...state.toasts.slice(-2), item],
    }));
    const timer = window.setTimeout(() => {
      toastTimers.delete(id);
      get().dismissToast(id);
    }, durationMs);
    toastTimers.set(id, timer);
  },

  dismissToast: (id) => {
    const existing = toastTimers.get(id);
    if (existing !== undefined) {
      window.clearTimeout(existing);
      toastTimers.delete(id);
    }
    set((state) => ({
      toasts: state.toasts.filter((t) => t.id !== id),
    }));
  },

  bootstrap: async () => {
    if (get().initialized) return;
    if (bootstrapPromise) return bootstrapPromise;

    bootstrapPromise = (async () => {
      set({ bootstrapping: true });
      try {
        // Register IPC event listeners FIRST to never miss early backend broadcasts
        if (!listenersRegistered) {
          listenersRegistered = true;
          const [unState, unPower, unToast] = await Promise.all([
            orbitIpc.onStateUpdated((payload) => {
              applyThemeToDocument(payload.config.theme.activeThemeId);
              set({
                config: payload.config,
                runtime: payload.runtime,
                initialized: true,
              });
            }),
            orbitIpc.onPowerState((powerState) => {
              set({ powerState });
            }),
            orbitIpc.onToast((toast) => {
              get().pushToast(toast);
            }),
          ]);
          unlistenHandles.push(unState, unPower, unToast);
        }

        const payload = await orbitIpc.getBootstrapState();
        applyThemeToDocument(payload.config.theme.activeThemeId);
        set({
          config: payload.config,
          runtime: payload.runtime,
          initialized: true,
          bootstrapping: false,
        });
      } catch (err) {
        console.error('[OrbitDesk] bootstrap failed:', err);
        set({ bootstrapping: false });
      } finally {
        bootstrapPromise = null;
      }
    })();

    return bootstrapPromise;
  },

  setTheme: async (themeId) => {
    const prev = get().config;
    applyThemeToDocument(themeId);
    if (prev) {
      set({
        config: {
          ...prev,
          theme: { ...prev.theme, activeThemeId: themeId },
        },
      });
    }
    try {
      const updated = await orbitIpc.setTheme(themeId);
      applyThemeToDocument(updated.theme.activeThemeId);
      set({ config: updated });
    } catch (err) {
      console.error('[OrbitDesk] setTheme failed:', err);
      if (prev) {
        applyThemeToDocument(prev.theme.activeThemeId);
        set({ config: prev });
      }
    }
  },

  setNativeIconsHidden: async (hidden) => {
    try {
      const runtime = await orbitIpc.setNativeIconsHidden(hidden);
      const prevConfig = get().config;
      set({
        runtime,
        config: prevConfig
          ? {
              ...prevConfig,
              desktop: {
                ...prevConfig.desktop,
                nativeIconsHidden: runtime.nativeIconsHiddenActual,
              },
            }
          : prevConfig,
      });
    } catch (err) {
      console.error('[OrbitDesk] setNativeIconsHidden failed:', err);
      get().pushToast({
        level: 'error',
        title: '原生桌面图标切换失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  },

  setPausedTakeover: async (paused) => {
    try {
      const runtime = await orbitIpc.setPausedTakeover(paused);
      set({ runtime });
    } catch (err) {
      console.error('[OrbitDesk] setPausedTakeover failed:', err);
      get().pushToast({
        level: 'error',
        title: '暂停/恢复接管失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  },

  setEditMode: async (enabled) => {
    try {
      const payload = await orbitIpc.setEditMode(enabled);
      applyThemeToDocument(payload.config.theme.activeThemeId);
      set({
        config: payload.config,
        runtime: payload.runtime,
      });
    } catch (err) {
      console.error('[OrbitDesk] setEditMode failed:', err);
      get().pushToast({
        level: 'error',
        title: enabled ? '进入空间编辑模式失败' : '退出空间编辑模式失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  },

  completeOnboarding: async (hideNativeIcons) => {
    try {
      const payload = await orbitIpc.completeOnboarding(hideNativeIcons);
      applyThemeToDocument(payload.config.theme.activeThemeId);
      set({
        config: payload.config,
        runtime: payload.runtime,
      });
      get().pushToast({
        level: 'info',
        title: hideNativeIcons ? '已开启纯净引力场' : '已启用共存模式',
        detail: hideNativeIcons
          ? '按 Ctrl+Alt+Shift+D 可随时一键还原原生桌面'
          : '原生桌面图标保持显示，可随时在控制中心切换',
      });
    } catch (err) {
      console.error('[OrbitDesk] completeOnboarding failed:', err);
      get().pushToast({
        level: 'error',
        title: '引导配置保存失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  },

  syncDesktopNow: async () => {
    set({ syncing: true });
    try {
      const payload = await orbitIpc.syncDesktopNow();
      applyThemeToDocument(payload.config.theme.activeThemeId);
      set({
        config: payload.config,
        runtime: payload.runtime,
        syncing: false,
      });
      return payload;
    } catch (err) {
      console.error('[OrbitDesk] syncDesktopNow failed:', err);
      set({ syncing: false });
      get().pushToast({
        level: 'error',
        title: '同步桌面失败',
        detail: err instanceof Error ? err.message : String(err),
      });
      return null;
    }
  },

  autoClassifyDesktop: async () => {
    set({ classifying: true });
    try {
      const payload = await orbitIpc.autoClassifyDesktop();
      applyThemeToDocument(payload.config.theme.activeThemeId);
      set({
        config: payload.config,
        runtime: payload.runtime,
        classifying: false,
      });
      get().pushToast({
        level: 'info',
        title: '已完成智能空间分流',
        detail: `已投影至 ${payload.config.anchors.length} 个挂件（原桌面文件零搬移）`,
      });
      return payload;
    } catch (err) {
      console.error('[OrbitDesk] autoClassifyDesktop failed:', err);
      set({ classifying: false });
      get().pushToast({
        level: 'error',
        title: '智能分类失败',
        detail: err instanceof Error ? err.message : String(err),
      });
      return null;
    }
  },

  launchItem: async (targetPath, args) => {
    try {
      await orbitIpc.launchItem(targetPath, args);
    } catch (err) {
      console.error('[OrbitDesk] launchItem failed:', err);
      get().pushToast({
        level: 'error',
        title: '启动项目失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  },

  trashFiles: async (paths) => {
    try {
      return await orbitIpc.trashFiles(paths);
    } catch (err) {
      console.error('[OrbitDesk] trashFiles failed:', err);
      get().pushToast({
        level: 'error',
        title: '移入回收站失败',
        detail: err instanceof Error ? err.message : String(err),
      });
      return [];
    }
  },

  restoreLastTrashed: async (recordId) => {
    try {
      const res = await orbitIpc.restoreLastTrashed(recordId);
      if (res.restored) {
        get().pushToast({
          level: 'info',
          title: '白洞已还原文件',
          detail: res.fileName ? `${res.fileName} 已回到原位置` : res.message,
        });
      } else {
        get().pushToast({
          level: 'warn',
          title: '白洞还原提示',
          detail: res.message,
        });
      }
      return res;
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      get().pushToast({
        level: 'error',
        title: '还原文件失败',
        detail: message,
      });
      return { restored: false, fileName: null, message };
    }
  },

  openTrashFolder: async () => {
    try {
      await orbitIpc.openTrashFolder();
    } catch (err) {
      console.error('[OrbitDesk] openTrashFolder failed:', err);
    }
  },

  emptyTrash: async () => {
    try {
      await orbitIpc.emptyTrash();
      get().pushToast({
        level: 'info',
        title: '系统回收站已清空',
      });
    } catch (err) {
      console.error('[OrbitDesk] emptyTrash failed:', err);
      get().pushToast({
        level: 'error',
        title: '清空回收站失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  },

  setLaunchAtStartup: async (enabled) => {
    try {
      const payload = await orbitIpc.setLaunchAtStartup(enabled);
      set({
        config: payload.config,
        runtime: payload.runtime,
      });
      get().pushToast({
        level: 'info',
        title: payload.runtime.launchAtStartupActual
          ? '已开启开机自动启动'
          : '已关闭开机自动启动',
      });
    } catch (err) {
      console.error('[OrbitDesk] setLaunchAtStartup failed:', err);
      get().pushToast({
        level: 'error',
        title: '开机自启设置失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  },

  applySystemBarConfig: async (barConfig) => {
    const prev = get().config;
    if (prev) {
      set({ config: { ...prev, systemBar: barConfig } });
    }
    try {
      const payload = await orbitIpc.applySystemBarConfig(barConfig);
      applyThemeToDocument(payload.config.theme.activeThemeId);
      set({
        config: payload.config,
        runtime: payload.runtime,
      });
    } catch (err) {
      console.error('[OrbitDesk] applySystemBarConfig failed:', err);
      if (prev) set({ config: prev });
      get().pushToast({
        level: 'error',
        title: '任务栏设置应用失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  },

  restoreSystemBar: async () => {
    try {
      const payload = await orbitIpc.restoreSystemBar();
      applyThemeToDocument(payload.config.theme.activeThemeId);
      set({
        config: payload.config,
        runtime: payload.runtime,
      });
      get().pushToast({
        level: 'info',
        title: '已恢复系统默认任务栏',
        detail: '已关闭实验性视觉树模块并切回原生外观',
      });
    } catch (err) {
      console.error('[OrbitDesk] restoreSystemBar failed:', err);
      get().pushToast({
        level: 'error',
        title: '恢复系统默认任务栏失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  },

  getSecurityAuditLog: async (limit = 50) => {
    try {
      return await orbitIpc.getSecurityAuditLog(limit);
    } catch (err) {
      console.error('[OrbitDesk] getSecurityAuditLog failed:', err);
      get().pushToast({
        level: 'error',
        title: '读取安全审计日志失败',
        detail: err instanceof Error ? err.message : String(err),
      });
      return [];
    }
  },

  exportConfigJson: async () => {
    try {
      return await orbitIpc.exportConfigJson();
    } catch (err) {
      console.error('[OrbitDesk] exportConfigJson failed:', err);
      get().pushToast({
        level: 'error',
        title: '导出配置失败',
        detail: err instanceof Error ? err.message : String(err),
      });
      return null;
    }
  },

  importConfigJson: async (json) => {
    try {
      const payload = await orbitIpc.importConfigJson(json);
      applyThemeToDocument(payload.config.theme.activeThemeId);
      set({
        config: payload.config,
        runtime: payload.runtime,
      });
      get().pushToast({
        level: 'info',
        title: '配置导入成功',
        detail: '已应用全部挂件与主题配置',
      });
      return true;
    } catch (err) {
      console.error('[OrbitDesk] importConfigJson failed:', err);
      get().pushToast({
        level: 'error',
        title: '导入配置失败',
        detail: err instanceof Error ? err.message : String(err),
      });
      return false;
    }
  },

  resetConfigToDefaults: async () => {
    try {
      const payload = await orbitIpc.resetConfigToDefaults();
      applyThemeToDocument(payload.config.theme.activeThemeId);
      set({
        config: payload.config,
        runtime: payload.runtime,
      });
      get().pushToast({
        level: 'info',
        title: '已恢复默认配置',
        detail: '全部物理挂件与外观已重置为出厂推荐状态',
      });
    } catch (err) {
      console.error('[OrbitDesk] resetConfigToDefaults failed:', err);
      get().pushToast({
        level: 'error',
        title: '恢复默认配置失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  },

  getDiagnostics: async () => {
    try {
      return await orbitIpc.getDiagnostics();
    } catch (err) {
      console.error('[OrbitDesk] getDiagnostics failed:', err);
      get().pushToast({
        level: 'error',
        title: '采集实时诊断数据失败',
        detail: err instanceof Error ? err.message : String(err),
      });
      return null;
    }
  },

  updateConfigLocal: (config) => {
    set({ config });
  },

  updateConfig: async (config) => {
    set({ config });
    try {
      const saved = await orbitIpc.updateConfig(config);
      applyThemeToDocument(saved.theme.activeThemeId);
      set({ config: saved });
    } catch (err) {
      console.error('[OrbitDesk] updateConfig failed:', err);
      const current = await orbitIpc.getBootstrapState().catch(() => null);
      if (current) {
        applyThemeToDocument(current.config.theme.activeThemeId);
        set({ config: current.config, runtime: current.runtime });
      }
      get().pushToast({
        level: 'error',
        title: '保存配置失败',
        detail: err instanceof Error ? err.message : String(err),
      });
    }
  },

  addAnchor: async (morphology) => {
    const { config, runtime, updateConfig } = get();
    if (!config) return null;
    const primaryMonitorId =
      runtime?.monitors.find((m) => m.isPrimary)?.id ??
      runtime?.monitors[0]?.id ??
      config.anchors[0]?.monitorId ??
      'primary';
    const nextAnchor = createDefaultAnchor(morphology, config.anchors, primaryMonitorId);
    await updateConfig({
      ...config,
      anchors: [...config.anchors, nextAnchor],
    });
    return nextAnchor.id;
  },

  removeAnchor: async (anchorId) => {
    const { config, updateConfig, pushToast } = get();
    if (!config) return;
    const target = config.anchors.find((a) => a.id === anchorId);
    if (!target) return;

    const remaining = config.anchors.filter((a) => a.id !== anchorId);
    const syncedItems = target.items.filter((i) => i.syncedFromDesktop);

    let nextAnchors = remaining;
    if (syncedItems.length > 0 && remaining.length > 0) {
      const receiverIdx = Math.max(
        0,
        remaining.findIndex((a) => a.enabled),
      );
      const receiver = remaining[receiverIdx];
      const existingPaths = new Set(receiver.items.map((i) => i.targetPath.toLowerCase()));
      const reassigned = syncedItems.filter(
        (i) => !existingPaths.has(i.targetPath.toLowerCase()),
      );
      nextAnchors = remaining.map((a, idx) =>
        idx === receiverIdx
          ? { ...a, items: sortPinnedFirst([...a.items, ...reassigned]) }
          : a,
      );
    }

    await updateConfig({
      ...config,
      anchors: nextAnchors,
    });

    pushToast({
      level: 'info',
      title: `已移除挂件「${target.name}」`,
      detail:
        syncedItems.length > 0 && nextAnchors.length > 0
          ? `${syncedItems.length} 项桌面投影已安全转移，真实文件零改动`
          : '仅移除可视化挂件，桌面真实文件 100% 保持原样',
    });
  },

  duplicateAnchor: async (anchorId) => {
    const { config, updateConfig } = get();
    if (!config) return null;
    const src = config.anchors.find((a) => a.id === anchorId);
    if (!src) return null;

    const clonedId = makeId(`anchor-${src.morphology}`);
    const shiftedPoints = src.anchorPoints.map((pt) => ({
      ...pt,
      xRatio: clampRatio(pt.xRatio + (pt.snapEdge === 'right' ? -0.04 : 0.04)),
      yRatio: clampRatio(pt.yRatio + 0.06),
      snapEdge: 'none' as const,
    }));

    const cloned: PhysicsAnchor = {
      ...src,
      id: clonedId,
      name: `${src.name} 副本`,
      anchorPoints: shiftedPoints,
      morphologyConfig: { ...src.morphologyConfig },
      physicsParams: { ...src.physicsParams },
      // Keep real desktop projections unique; clone only custom non-synced entries
      items: src.items
        .filter((item) => !item.syncedFromDesktop)
        .map((item) => ({ ...item, id: makeId('item') })),
    };

    await updateConfig({
      ...config,
      anchors: [...config.anchors, cloned],
    });
    return clonedId;
  },

  togglePinItem: async (anchorId, itemId) => {
    const { config, updateConfig } = get();
    if (!config) return;
    const nextAnchors = config.anchors.map((anchor) => {
      if (anchor.id !== anchorId) return anchor;
      const updated = anchor.items.map((item) =>
        item.id === itemId ? { ...item, pinned: !item.pinned } : item,
      );
      return {
        ...anchor,
        items: sortPinnedFirst(updated),
      };
    });
    await updateConfig({
      ...config,
      anchors: nextAnchors,
    });
  },

  moveItemToAnchor: async (fromAnchorId, toAnchorId, itemId) => {
    const { config, updateConfig } = get();
    if (!config || fromAnchorId === toAnchorId) return;
    const src = config.anchors.find((a) => a.id === fromAnchorId);
    const dst = config.anchors.find((a) => a.id === toAnchorId);
    if (!src || !dst) return;

    const moving = src.items.find((i) => i.id === itemId);
    if (!moving) return;

    const nextAnchors = config.anchors.map((anchor) => {
      if (anchor.id === fromAnchorId) {
        return {
          ...anchor,
          items: anchor.items.filter((i) => i.id !== itemId),
        };
      }
      if (anchor.id === toAnchorId) {
        const exists = anchor.items.some((i) => i.id === itemId);
        const nextItems = exists ? anchor.items : [...anchor.items, moving];
        return {
          ...anchor,
          items: sortPinnedFirst(nextItems),
        };
      }
      return anchor;
    });

    await updateConfig({
      ...config,
      anchors: nextAnchors,
    });
  },

  openSettingsWindow: async () => {
    try {
      await orbitIpc.openSettingsWindow();
    } catch (err) {
      console.error('[OrbitDesk] openSettingsWindow failed:', err);
    }
  },

  requestGracefulExit: async () => {
    try {
      await orbitIpc.requestGracefulExit();
    } catch (err) {
      console.error('[OrbitDesk] requestGracefulExit failed:', err);
      get().pushToast({ level: 'error', title: '退出与恢复未完成', detail: String(err) });
    }
  },
}));

export function disposeOrbitStoreListeners(): void {
  while (unlistenHandles.length > 0) {
    const fn = unlistenHandles.pop();
    fn?.();
  }
  listenersRegistered = false;
}
