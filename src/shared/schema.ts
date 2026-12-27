export const CURRENT_SCHEMA_VERSION = 1 as const;

export type ThemeId =
  | 'deep-space'
  | 'zen-paper'
  | 'biolum-canopy'
  | 'cyber-aurora';

export type AnchorMorphology = 'rope' | 'branch' | 'orbit';
export type HoverStyle = 'fisheye' | 'fan';
export type SystemBarStyleMode =
  | 'native'
  | 'auto-hide'
  | 'clear'
  | 'acrylic'
  | 'mica'
  | 'floating-capsule';
export type TargetFps = 'auto' | 60 | 90;
export type InteractionMode = 'live' | 'edit' | 'paused' | 'hibernated';

export type SnapEdge =
  | 'none'
  | 'top'
  | 'bottom'
  | 'left'
  | 'right'
  | 'top-left'
  | 'top-right'
  | 'bottom-left'
  | 'bottom-right';

export interface MonitorAnchorCoord {
  monitorId: string;
  xRatio: number;
  yRatio: number;
  offsetX: number;
  offsetY: number;
  snapEdge: SnapEdge;
}

export interface TrashedItemRecord {
  recycleId?: string | null;
  fileId?: string | null;
  id: string;
  originalPath: string;
  fileName: string;
  isDirectory: boolean;
  sizeBytes: number;
  trashedAt: string;
  iconCacheKey?: string | null;
}

export interface TrashStats {
  itemCount: number;
  totalBytes: number;
}

export interface TrashOutcome {
  path: string;
  fileName: string;
  success: boolean;
  blockedReason?: string | null;
  record?: TrashedItemRecord | null;
}

export interface BlackHoleConfig {
  enabled: boolean;
  position: MonitorAnchorCoord;
  radius: number;
  gravityStrength: number;
  showDropHud: boolean;
  recentTrashedHistory: TrashedItemRecord[];
}

export interface PhysicsParams {
  stiffness: number;
  damping: number;
  gravity: number;
  swayAmplitude: number;
}

export interface MorphologyConfig {
  ropeSag?: number;
  branchAngleDeg?: number;
  branchSpreadDeg?: number;
  branchLengthPx?: number;
  orbitRadiusPx?: number;
  orbitAutoRotateSpeed?: number;
}

export interface AnchorItem {
  id: string;
  label: string;
  /** OS-normalized absolute path to real file/shortcut (read-only projection, never moved!) */
  targetPath: string;
  args?: string | null;
  iconCacheKey: string;
  badgeColor?: string | null;
  sourceType: 'app' | 'shortcut' | 'file' | 'folder' | 'url';
  /** True when projected from system native Desktop directory */
  syncedFromDesktop: boolean;
  /** Pinned items stay prioritized at the front/crown of the anchor */
  pinned?: boolean;
  /** Smart classification bucket ('dev' | 'apps' | 'docs' | 'folders' | 'creative' | 'other') */
  category?: string | null;
  addedAt: string;
}

export interface PhysicsAnchor {
  id: string;
  name: string;
  enabled: boolean;
  monitorId: string;
  morphology: AnchorMorphology;
  anchorPoints: MonitorAnchorCoord[];
  morphologyConfig: MorphologyConfig;
  physicsParams: PhysicsParams;
  hoverStyle: HoverStyle;
  hoverScale: number;
  /** Rests in compact micro-cluster state and expands smoothly on zero-click hover */
  compactMode?: boolean;
  maxVisibleItems?: number;
  items: AnchorItem[];
}

export interface SystemBarConfig {
  enabled: boolean;
  mode: SystemBarStyleMode;
  tintColor: string;
  opacity: number;
  /** Tier 1: dynamically adapt system bar when any window is maximized vs desktop idle */
  dynamicOnMaximized?: boolean;
  maximizedMode?: SystemBarStyleMode;
  /** Tier 2 opt-in experimental visual-tree module; always false by default */
  experimentalVisualTreeMod: boolean;
  floatingCapsule?: boolean;
}

export interface DesktopProjectionConfig {
  /** Default FALSE on first launch until user explicitly opts in */
  nativeIconsHidden: boolean;
  /** Default TRUE: exiting or pausing always restores native desktop icons */
  restoreIconsOnExit: boolean;
  onboardingCompleted: boolean;
  lastSyncAt: string | null;
}

export interface PerformanceConfig {
  targetFps: TargetFps;
  pauseOnFullscreen: boolean;
  pauseOnBattery: boolean;
  reduceMotion: boolean;
  launchAtStartup?: boolean;
  /** Dynamically shrink canvas-primary HWND to compact union bounding box in Live mode */
  compactCanvasBounds?: boolean;
  /** Hint WebView2 to use Low memory target level */
  lowMemoryWebView?: boolean;
}

export interface ThemeConfig {
  activeThemeId: ThemeId;
  accentOverride: string | null;
  glassOpacity: number;
}

export interface OrbitDeskConfig {
  schemaVersion: number;
  updatedAt: string;
  theme: ThemeConfig;
  blackHole: BlackHoleConfig;
  anchors: PhysicsAnchor[];
  systemBar: SystemBarConfig;
  desktop: DesktopProjectionConfig;
  performance: PerformanceConfig;
}

export interface MonitorDescriptor {
  id: string;
  name: string;
  isPrimary: boolean;
  scaleFactor: number;
  /** Physical pixels */
  workX: number;
  workY: number;
  workWidth: number;
  workHeight: number;
}

export interface CanvasViewportOrigin {
  /** CSS-pixel offset of canvas-primary window relative to monitor work area top-left */
  x: number;
  y: number;
  /** Full monitor work area dimensions in CSS pixels */
  monitorWidth: number;
  monitorHeight: number;
  /** True when currently shrunk to compact bounding box */
  isCompacted: boolean;
}

export interface SystemBarCapabilities {
  osLabel: string;
  osBuild: number;
  supportsZeroInjectAcrylic: boolean;
  experimentalTapAvailable: boolean;
  experimentalTapActive: boolean;
  detectedConflicts: string[];
  degradedReason: string | null;
}

export interface AuditLogEntry {
  ts: string;
  opId: string;
  path: string;
  fileName: string;
  sizeBytes: number;
  action: string;
  detail?: string | null;
}

export interface DiagnosticsSnapshot {
  guardReady: boolean;
  appPrivateMb: number;
  webviewTotalPrivateMb: number;
  webviewTotalWorkingSetMb: number;
  processCount: number;
  canvasPhysicalWidth: number;
  canvasPhysicalHeight: number;
  isCompacted: boolean;
  lowMemoryApplied: boolean;
  isHibernated: boolean;
}

export interface RuntimeSnapshot {
  revision: number;
  platform: 'windows' | 'macos' | 'other';
  interactionMode: InteractionMode;
  editMode: boolean;
  pausedByUser: boolean;
  nativeIconsHiddenActual: boolean;
  launchAtStartupActual: boolean;
  trashStats: TrashStats;
  monitors: MonitorDescriptor[];
  canvasViewportOrigin: CanvasViewportOrigin;
  systemBarCapabilities: SystemBarCapabilities;
  syncSummary: {
    addedOffline: number;
    removedOffline: number;
    totalDesktopItems: number;
  };
}

export interface BootstrapPayload {
  config: OrbitDeskConfig;
  runtime: RuntimeSnapshot;
}

export type HitShape =
  | { kind: 'rect'; x: number; y: number; width: number; height: number }
  | { kind: 'circle'; x: number; y: number; radius: number };
