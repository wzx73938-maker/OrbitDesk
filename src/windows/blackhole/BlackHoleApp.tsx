import React, { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { getCurrentWindow } from '@tauri-apps/api/window';
import {
  AlertTriangle,
  CheckCircle2,
  FolderOpen,
  GripHorizontal,
  Move,
  Pause,
  Play,
  Settings,
  Sparkles,
  Trash2,
} from 'lucide-react';
import { useOrbitStore } from '@/store/useOrbitStore';
import { THEMES, type ThemePalette } from '@/shared/themes';
import {
  BlackHoleRenderer,
  type BlackHoleVisualState,
} from '@/engine/shaders/blackHoleRenderer';
import type { PowerTier } from '@/engine/powerGovernor';

interface ContextMenuPos {
  x: number;
  y: number;
}

interface StatusPill {
  kind: 'info' | 'warn';
  text: string;
}

interface PendingWebGLAction {
  visualState?: BlackHoleVisualState;
  dragPointer?: { nx: number; ny: number; proximity: number };
  swallow?: { nx: number; ny: number };
  spitOut?: boolean;
}

const WINDOW_SIZE = 320;
const MENU_WIDTH = 224;
const MENU_EST_HEIGHT = 286;
const WEBGL_IDLE_TEARDOWN_MS = 3000;
const SWALLOW_DURATION_MS = 680;
const SPIT_OUT_DURATION_MS = 560;

function rgbCss([r, g, b]: [number, number, number], alpha = 1): string {
  const cr = Math.round(Math.max(0, Math.min(1, r)) * 255);
  const cg = Math.round(Math.max(0, Math.min(1, g)) * 255);
  const cb = Math.round(Math.max(0, Math.min(1, b)) * 255);
  return alpha >= 0.999 ? `rgb(${cr}, ${cg}, ${cb})` : `rgba(${cr}, ${cg}, ${cb}, ${alpha})`;
}

/**
 * Zero-VRAM, Zero-WebGL, Zero-FPS static Black Hole artwork shown when idle.
 * Geometrically and chromatically matched to the relativistic WebGL2 shader
 * (rH = 0.242 * 160 ≈ 38.7px, Gargantua -13.2° tilt, Einstein arches, photon ring).
 */
const StaticBlackHoleSvg: React.FC<{
  palette: ThemePalette;
  visible: boolean;
}> = React.memo(({ palette, visible }) => {
  const inner = palette.bhInner;
  const outer = palette.bhOuter;
  const photon = palette.bhPhoton;

  return (
    <svg
      viewBox="0 0 320 320"
      aria-hidden="true"
      style={{
        position: 'absolute',
        inset: 0,
        width: '100%',
        height: '100%',
        display: 'block',
        pointerEvents: 'none',
        opacity: visible ? 1 : 0,
        transition: visible ? 'none' : 'opacity 140ms ease',
      }}
    >
      <defs>
        {/* Adaptive subtle contrast veil for bright/light wallpapers */}
        <radialGradient id="bh-static-veil" cx="50%" cy="50%" r="50%">
          <stop
            offset="0%"
            stopColor="#05060a"
            stopOpacity={palette.isLight ? 0.52 : 0.22}
          />
          <stop
            offset="48%"
            stopColor="#05060a"
            stopOpacity={palette.isLight ? 0.28 : 0.1}
          />
          <stop offset="82%" stopColor="#05060a" stopOpacity="0" />
        </radialGradient>

        {/* Soft outer relativistic corona & photon aura */}
        <radialGradient id="bh-static-corona" cx="50%" cy="50%" r="50%">
          <stop offset="22%" stopColor={rgbCss(photon, 0.72)} />
          <stop offset="30%" stopColor={rgbCss(inner, 0.56)} />
          <stop offset="48%" stopColor={rgbCss(outer, 0.24)} />
          <stop offset="74%" stopColor={rgbCss(outer, 0.04)} />
          <stop offset="90%" stopColor={rgbCss(outer, 0)} />
        </radialGradient>

        {/* Upper & lower Einstein lensed arch glow */}
        <radialGradient id="bh-static-arch" cx="46%" cy="46%" r="54%">
          <stop offset="68%" stopColor={rgbCss(inner, 0)} />
          <stop offset="76%" stopColor={rgbCss(photon, 0.85)} />
          <stop offset="84%" stopColor={rgbCss(inner, 0.58)} />
          <stop offset="94%" stopColor={rgbCss(outer, 0.14)} />
          <stop offset="100%" stopColor={rgbCss(outer, 0)} />
        </radialGradient>

        {/* Doppler-beamed accretion disk gradient (left approaching hotter, right receding deeper) */}
        <linearGradient id="bh-static-disk" x1="8%" y1="50%" x2="92%" y2="50%">
          <stop offset="0%" stopColor={rgbCss(outer, 0)} />
          <stop offset="16%" stopColor={rgbCss(inner, 0.86)} />
          <stop offset="32%" stopColor={rgbCss(photon, 0.98)} />
          <stop offset="52%" stopColor={rgbCss(inner, 0.9)} />
          <stop offset="76%" stopColor={rgbCss(outer, 0.64)} />
          <stop offset="100%" stopColor={rgbCss(outer, 0)} />
        </linearGradient>

        {/* Front hot plasma ribbon crossing over the Schwarzschild shadow */}
        <linearGradient id="bh-static-front" x1="12%" y1="50%" x2="88%" y2="50%">
          <stop offset="0%" stopColor={rgbCss(outer, 0)} />
          <stop offset="24%" stopColor={rgbCss(photon, 0.96)} />
          <stop offset="50%" stopColor={rgbCss(inner, 0.94)} />
          <stop offset="78%" stopColor={rgbCss(outer, 0.58)} />
          <stop offset="100%" stopColor={rgbCss(outer, 0)} />
        </linearGradient>

        {/* Pure event horizon void with ultra-subtle specular rim */}
        <radialGradient id="bh-static-void" cx="38%" cy="38%" r="62%">
          <stop offset="0%" stopColor="#05060a" />
          <stop offset="78%" stopColor="#020306" />
          <stop offset="94%" stopColor="#000000" />
          <stop offset="100%" stopColor={rgbCss(photon, 0.34)} />
        </radialGradient>

        <filter id="bh-static-blur-lg" x="-30%" y="-30%" width="160%" height="160%">
          <feGaussianBlur stdDeviation="8" />
        </filter>
        <filter id="bh-static-blur-sm" x="-25%" y="-25%" width="150%" height="150%">
          <feGaussianBlur stdDeviation="2.6" />
        </filter>

        {/* Clip for front half of the tilted equatorial accretion disk */}
        <clipPath id="bh-static-front-clip">
          <rect x="0" y="158" width="320" height="162" />
        </clipPath>
      </defs>

      {/* Adaptive contrast veil */}
      <circle cx="160" cy="160" r="144" fill="url(#bh-static-veil)" />

      {/* Soft outer photon ring glow */}
      <circle cx="160" cy="160" r="134" fill="url(#bh-static-corona)" />

      {/* Tilted Gargantua composition (-13.2 deg matches rot2(-0.23)) */}
      <g transform="rotate(-13.2 160 160)">
        {/* Lensed upper & lower Einstein arches behind horizon */}
        <circle
          cx="160"
          cy="158"
          r="53"
          fill="none"
          stroke="url(#bh-static-arch)"
          strokeWidth="12"
          opacity="0.78"
          filter="url(#bh-static-blur-sm)"
        />
        <ellipse
          cx="160"
          cy="158"
          rx="45"
          ry="49"
          fill="none"
          stroke={rgbCss(inner, 0.55)}
          strokeWidth="2.8"
          filter="url(#bh-static-blur-sm)"
        />

        {/* Broad soft outer accretion halo ellipse */}
        <ellipse
          cx="160"
          cy="160"
          rx="124"
          ry="25"
          fill="none"
          stroke="url(#bh-static-disk)"
          strokeWidth="15"
          opacity="0.52"
          filter="url(#bh-static-blur-lg)"
        />

        {/* Crisp back equatorial accretion ring */}
        <ellipse
          cx="160"
          cy="160"
          rx="112"
          ry="21.5"
          fill="none"
          stroke="url(#bh-static-disk)"
          strokeWidth="5.5"
          opacity="0.88"
          filter="url(#bh-static-blur-sm)"
        />

        {/* Pure black Schwarzschild event horizon sphere */}
        <circle cx="160" cy="160" r="38.7" fill="url(#bh-static-void)" />

        {/* Razor-sharp photon ring + subtle inner highlight */}
        <circle
          cx="160"
          cy="160"
          r="39.3"
          fill="none"
          stroke={rgbCss(photon, 0.92)}
          strokeWidth="1.5"
        />
        <circle
          cx="160"
          cy="160"
          r="41.4"
          fill="none"
          stroke={rgbCss(inner, 0.52)}
          strokeWidth="2.4"
          filter="url(#bh-static-blur-sm)"
        />
        <path
          d="M 129 144 A 36 36 0 0 1 168 124"
          fill="none"
          stroke={rgbCss(photon, 0.42)}
          strokeWidth="1.2"
          strokeLinecap="round"
        />

        {/* Front-crossing accretion stream (passes in front of the event horizon) */}
        <g clipPath="url(#bh-static-front-clip)">
          <ellipse
            cx="160"
            cy="160"
            rx="116"
            ry="22"
            fill="none"
            stroke="url(#bh-static-front)"
            strokeWidth="8.5"
            opacity="0.72"
            filter="url(#bh-static-blur-sm)"
          />
          <ellipse
            cx="160"
            cy="160"
            rx="112"
            ry="20.5"
            fill="none"
            stroke="url(#bh-static-front)"
            strokeWidth="2.8"
            opacity="0.96"
          />
        </g>
      </g>
    </svg>
  );
});
StaticBlackHoleSvg.displayName = 'StaticBlackHoleSvg';

function formatBytesCompact(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB'];
  const i = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  const v = bytes / Math.pow(1024, i);
  return `${v >= 100 || i === 0 ? v.toFixed(0) : v.toFixed(1)} ${units[i]}`;
}

export const BlackHoleApp: React.FC = () => {
  const {
    config,
    runtime,
    powerState,
    initialized,
    bootstrap,
    trashFiles,
    restoreLastTrashed,
    openTrashFolder,
    emptyTrash,
    setPausedTakeover,
    setEditMode,
    openSettingsWindow,
  } = useOrbitStore();

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const rendererRef = useRef<BlackHoleRenderer | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const statusTimerRef = useRef<number | null>(null);
  const teardownTimerRef = useRef<number | null>(null);
  const transientBusyUntilRef = useRef<number>(0);
  const pendingActionRef = useRef<PendingWebGLAction>({});
  const dragCountRef = useRef<number>(0);

  const [webglActive, setWebglActive] = useState<boolean>(false);
  const [webglReady, setWebglReady] = useState<boolean>(false);
  const [teardownRevision, setTeardownRevision] = useState<number>(0);
  const [dragCount, setDragCount] = useState<number>(0);
  const [isDragActive, setIsDragActive] = useState<boolean>(false);
  const [isHovered, setIsHovered] = useState<boolean>(false);
  const [menuPos, setMenuPos] = useState<ContextMenuPos | null>(null);
  const [confirmEmpty, setConfirmEmpty] = useState<boolean>(false);
  const [statusPill, setStatusPill] = useState<StatusPill | null>(null);

  const isSuspendedOrDisabled =
    Boolean(powerState.hibernated) ||
    Boolean(runtime?.pausedByUser) ||
    Boolean(config && !config.blackHole.enabled);

  const clearTeardownTimer = useCallback(() => {
    if (teardownTimerRef.current !== null) {
      window.clearTimeout(teardownTimerRef.current);
      teardownTimerRef.current = null;
    }
  }, []);

  const teardownWebGLNow = useCallback(() => {
    clearTeardownTimer();
    pendingActionRef.current = {};
    if (rendererRef.current) {
      rendererRef.current.dispose();
      rendererRef.current = null;
    }
    setWebglReady(false);
    setWebglActive(false);
  }, [clearTeardownTimer]);

  const activateWebGL = useCallback(() => {
    if (isSuspendedOrDisabled) return;
    clearTeardownTimer();
    setWebglActive(true);
  }, [isSuspendedOrDisabled, clearTeardownTimer]);

  const showTransientPill = useCallback((pill: StatusPill, durationMs = 3400) => {
    setStatusPill(pill);
    if (statusTimerRef.current !== null) {
      window.clearTimeout(statusTimerRef.current);
    }
    statusTimerRef.current = window.setTimeout(() => {
      statusTimerRef.current = null;
      setStatusPill(null);
    }, durationMs);
  }, []);

  useEffect(() => {
    void bootstrap();
    return () => {
      if (statusTimerRef.current !== null) {
        window.clearTimeout(statusTimerRef.current);
      }
      clearTeardownTimer();
    };
  }, [bootstrap, clearTeardownTimer]);

  // Immediately tear down WebGL2 (0ms) whenever hibernated, paused, or disabled
  useEffect(() => {
    if (isSuspendedOrDisabled && (webglActive || rendererRef.current)) {
      teardownWebGLNow();
    }
  }, [isSuspendedOrDisabled, webglActive, teardownWebGLNow]);

  // On-demand WebGL2 BlackHoleRenderer creation (ONLY when webglActive === true)
  useEffect(() => {
    if (!webglActive) {
      setWebglReady(false);
      return;
    }

    const canvas = canvasRef.current;
    if (!canvas) return;

    const initialTheme = config
      ? THEMES[config.theme.activeThemeId] ?? THEMES['deep-space']
      : THEMES['deep-space'];

    const pending = pendingActionRef.current;
    const initialTier: PowerTier =
      pending.swallow || pending.spitOut || isDragActive
        ? 'BURST_ABSORB'
        : 'INTERACTIVE_HOVER';

    const renderer = new BlackHoleRenderer(canvas, {
      theme: initialTheme,
      initialPowerTier: initialTier,
      reduceMotion: config?.performance.reduceMotion ?? false,
      interactiveFps: config?.performance.targetFps === 90 ? 90 : 60,
    });
    rendererRef.current = renderer;

    // Replay any queued visual state / drag / swallow / spit-out captured before mount
    if (pending.visualState) {
      renderer.setState(pending.visualState);
    } else if (isHovered && !isDragActive) {
      renderer.setState('HOVER_PEEK');
    }
    if (pending.dragPointer) {
      renderer.setDragPointer(
        pending.dragPointer.nx,
        pending.dragPointer.ny,
        pending.dragPointer.proximity,
      );
    }
    if (pending.swallow) {
      renderer.triggerSwallow(pending.swallow.nx, pending.swallow.ny);
    } else if (pending.spitOut) {
      renderer.triggerSpitOut();
    }
    pendingActionRef.current = {};

    renderer.renderNow();

    // Cross-fade smoothly (140ms) from static SVG to live WebGL2 canvas
    const rafId = window.requestAnimationFrame(() => {
      setWebglReady(true);
    });

    return () => {
      window.cancelAnimationFrame(rafId);
      setWebglReady(false);
      renderer.dispose();
      if (rendererRef.current === renderer) {
        rendererRef.current = null;
      }
    };
    // Mounted strictly on webglActive transition; dynamic settings synced via effects below
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [webglActive]);

  // Strict 3-second auto-teardown timer after all interaction + swallow/spit-out finish
  useEffect(() => {
    if (!webglActive) {
      clearTeardownTimer();
      return;
    }
    if (isSuspendedOrDisabled) {
      teardownWebGLNow();
      return;
    }

    const interacting = isHovered || isDragActive || menuPos !== null;
    if (interacting) {
      clearTeardownTimer();
      return;
    }

    clearTeardownTimer();
    const remainingTransientMs = Math.max(
      0,
      transientBusyUntilRef.current - performance.now(),
    );
    const delayMs = Math.ceil(remainingTransientMs) + WEBGL_IDLE_TEARDOWN_MS;

    teardownTimerRef.current = window.setTimeout(() => {
      teardownTimerRef.current = null;
      teardownWebGLNow();
    }, delayMs);

    return () => {
      clearTeardownTimer();
    };
  }, [
    webglActive,
    isSuspendedOrDisabled,
    isHovered,
    isDragActive,
    menuPos,
    teardownRevision,
    clearTeardownTimer,
    teardownWebGLNow,
  ]);

  // Sync theme palette & reduce-motion into live renderer (if mounted)
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer || !config) return;
    const palette = THEMES[config.theme.activeThemeId] ?? THEMES['deep-space'];
    renderer.setTheme(palette);
    renderer.setReduceMotion(config.performance.reduceMotion);
  }, [webglActive, config?.theme.activeThemeId, config?.performance.reduceMotion]);

  // Sync 5-tier PowerGovernor state cleanly while WebGL2 is mounted
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;

    let tier: PowerTier = 'AMBIENT_IDLE';
    if (isSuspendedOrDisabled) {
      tier = 'SUSPENDED';
    } else if (isDragActive) {
      tier = 'BURST_ABSORB';
    } else if (isHovered || menuPos !== null) {
      tier = 'INTERACTIVE_HOVER';
    }
    renderer.setPowerTier(tier);
  }, [
    webglActive,
    isSuspendedOrDisabled,
    isDragActive,
    isHovered,
    menuPos,
  ]);

  // Subscribe to Tauri v2 native drag-and-drop events
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let disposed = false;

    const setupDragDrop = async () => {
      try {
        const webview = getCurrentWebview();
        const fn = await webview.onDragDropEvent((event) => {
          const payload = event.payload;
          const renderer = rendererRef.current;

          const toNormalizedDrag = (physX: number, physY: number) => {
            const dpr = window.devicePixelRatio || 1;
            const vw = window.innerWidth || WINDOW_SIZE;
            const vh = window.innerHeight || WINDOW_SIZE;
            const lx = physX / dpr;
            const ly = physY / dpr;
            const nx = (lx - vw * 0.5) / (vw * 0.5);
            const ny = (ly - vh * 0.5) / (vh * 0.5);
            const dist = Math.hypot(nx, ny);
            const proximity = Math.max(0.25, Math.min(1, 1.18 - dist * 0.72));
            return { nx, ny, dist, proximity };
          };

          if (payload.type === 'enter') {
            const count = payload.paths.length;
            dragCountRef.current = count;
            setDragCount(count);
            setIsDragActive(true);
            setMenuPos(null);
            const { nx, ny, dist, proximity } = toNormalizedDrag(
              payload.position.x,
              payload.position.y,
            );
            const nextState: BlackHoleVisualState =
              dist < 0.72 ? 'GRAVITY_CAPTURE' : 'DRAG_APPROACH';
            if (renderer) {
              renderer.setState(nextState);
              renderer.setDragPointer(nx, ny, proximity);
            } else {
              pendingActionRef.current = {
                ...pendingActionRef.current,
                visualState: nextState,
                dragPointer: { nx, ny, proximity },
              };
            }
            activateWebGL();
          } else if (payload.type === 'over') {
            setIsDragActive(true);
            const { nx, ny, dist, proximity } = toNormalizedDrag(
              payload.position.x,
              payload.position.y,
            );
            const nextState: BlackHoleVisualState =
              dist < 0.72 ? 'GRAVITY_CAPTURE' : 'DRAG_APPROACH';
            if (renderer) {
              renderer.setState(nextState);
              renderer.setDragPointer(nx, ny, proximity);
            } else {
              pendingActionRef.current = {
                ...pendingActionRef.current,
                visualState: nextState,
                dragPointer: { nx, ny, proximity },
              };
            }
            activateWebGL();
          } else if (payload.type === 'leave') {
            dragCountRef.current = 0;
            setDragCount(0);
            setIsDragActive(false);
            renderer?.setState('IDLE');
            setTeardownRevision((v) => v + 1);
          } else if (payload.type === 'drop') {
            const paths = payload.paths;
            dragCountRef.current = 0;
            setDragCount(0);
            setIsDragActive(false);

            if (paths.length === 0) {
              renderer?.setState('IDLE');
              setTeardownRevision((v) => v + 1);
              return;
            }

            const { nx, ny } = toNormalizedDrag(
              payload.position.x,
              payload.position.y,
            );
            transientBusyUntilRef.current = Math.max(
              transientBusyUntilRef.current,
              performance.now() + SWALLOW_DURATION_MS,
            );
            if (renderer) {
              renderer.setState('IDLE');
              renderer.triggerSwallow(nx, ny);
            } else {
              pendingActionRef.current = {
                visualState: 'IDLE',
                swallow: { nx, ny },
              };
            }
            activateWebGL();
            setTeardownRevision((v) => v + 1);
            void trashFiles(paths).then((outcomes) => {
              const blocked = outcomes.filter((o) => !o.success);
              const succeeded = outcomes.filter((o) => o.success);

              if (blocked.length > 0) {
                const reason = blocked[0].blockedReason || '受安全策略保护';
                showTransientPill(
                  {
                    kind: 'warn',
                    text:
                      blocked.length === 1
                        ? `已安全拦截 · ${reason}`
                        : `已安全拦截 ${blocked.length} 项 · ${reason}`,
                  },
                  4200,
                );
              } else if (succeeded.length > 0) {
                showTransientPill(
                  {
                    kind: 'info',
                    text: `已安全移入回收站 · ${succeeded.length} 项`,
                  },
                  2200,
                );
              }
            });
          }
        });
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      } catch (err) {
        console.error('[OrbitDesk][BlackHole] onDragDropEvent setup failed:', err);
      }
    };

    void setupDragDrop();
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [trashFiles, showTransientPill, activateWebGL]);

  // Re-clamp context menu to exact rendered bounds inside the 320x320 viewport
  useLayoutEffect(() => {
    if (!menuPos || !menuRef.current) return;
    const rect = menuRef.current.getBoundingClientRect();
    const vw = window.innerWidth || WINDOW_SIZE;
    const vh = window.innerHeight || WINDOW_SIZE;
    const nextX = Math.max(8, Math.min(menuPos.x, vw - Math.ceil(rect.width) - 8));
    const nextY = Math.max(8, Math.min(menuPos.y, vh - Math.ceil(rect.height) - 8));
    if (nextX !== menuPos.x || nextY !== menuPos.y) {
      setMenuPos({ x: nextX, y: nextY });
    }
  }, [menuPos, confirmEmpty]);

  // Close context menu on Escape or window blur
  useEffect(() => {
    if (!menuPos) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setMenuPos(null);
        setConfirmEmpty(false);
      }
    };
    const onBlur = () => {
      setMenuPos(null);
      setConfirmEmpty(false);
    };
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('blur', onBlur);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('blur', onBlur);
    };
  }, [menuPos]);

  const startWindowDrag = () => {
    setMenuPos(null);
    setConfirmEmpty(false);
    void getCurrentWindow().startDragging();
  };

  const handleRootMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    if (menuPos && menuRef.current && !menuRef.current.contains(e.target as Node)) {
      setMenuPos(null);
      setConfirmEmpty(false);
    }
    if (e.button === 0 && e.altKey) {
      e.preventDefault();
      startWindowDrag();
    }
  };

  const handleContextMenu = (e: React.MouseEvent<HTMLDivElement>) => {
    e.preventDefault();
    setConfirmEmpty(false);
    const vw = window.innerWidth || WINDOW_SIZE;
    const vh = window.innerHeight || WINDOW_SIZE;
    const clampedX = Math.max(8, Math.min(e.clientX, vw - MENU_WIDTH - 8));
    const clampedY = Math.max(8, Math.min(e.clientY, vh - MENU_EST_HEIGHT - 8));
    setMenuPos({ x: clampedX, y: clampedY });
    activateWebGL();
  };

  const handleRestoreLatest = async () => {
    setMenuPos(null);
    setConfirmEmpty(false);
    transientBusyUntilRef.current = Math.max(
      transientBusyUntilRef.current,
      performance.now() + SPIT_OUT_DURATION_MS,
    );
    if (rendererRef.current) {
      rendererRef.current.triggerSpitOut();
    } else {
      pendingActionRef.current = {
        ...pendingActionRef.current,
        spitOut: true,
      };
    }
    activateWebGL();
    setTeardownRevision((v) => v + 1);
    const res = await restoreLastTrashed();
    if (res.restored) {
      showTransientPill(
        {
          kind: 'info',
          text: res.fileName ? `白洞已还原 · ${res.fileName}` : '白洞已还原最近文件',
        },
        2800,
      );
    } else if (res.message) {
      showTransientPill({ kind: 'warn', text: res.message }, 3200);
    }
  };

  const handleEmptyTrash = async () => {
    if (!confirmEmpty) {
      setConfirmEmpty(true);
      return;
    }
    setMenuPos(null);
    setConfirmEmpty(false);
    await emptyTrash();
    showTransientPill({ kind: 'info', text: '系统回收站已清空' }, 2400);
  };

  const handleTogglePause = async () => {
    setMenuPos(null);
    setConfirmEmpty(false);
    await setPausedTakeover(!runtime?.pausedByUser);
  };

  const handleToggleEditMode = async () => {
    setMenuPos(null);
    setConfirmEmpty(false);
    await setEditMode(!runtime?.editMode);
  };

  const handleOpenSettings = async () => {
    setMenuPos(null);
    setConfirmEmpty(false);
    await openSettingsWindow();
  };

  const trashCount = runtime?.trashStats.itemCount ?? 0;
  const trashBytes = runtime?.trashStats.totalBytes ?? 0;
  const latestRecord = config?.blackHole.recentTrashedHistory[0] ?? null;
  const showDropHud = config?.blackHole.showDropHud ?? true;
  const isPaused = Boolean(runtime?.pausedByUser);
  const activePalette = config
    ? THEMES[config.theme.activeThemeId] ?? THEMES['deep-space']
    : THEMES['deep-space'];

  return (
    <div
      onMouseDown={handleRootMouseDown}
      onContextMenu={handleContextMenu}
      onPointerEnter={() => {
        setIsHovered(true);
        if (!isDragActive) {
          if (rendererRef.current) {
            rendererRef.current.setState('HOVER_PEEK');
          } else {
            pendingActionRef.current = {
              ...pendingActionRef.current,
              visualState: 'HOVER_PEEK',
            };
          }
        }
        activateWebGL();
      }}
      onPointerLeave={() => {
        setIsHovered(false);
        if (!isDragActive) {
          rendererRef.current?.setState('IDLE');
        }
      }}
      onPointerMove={(e) => {
        if (isDragActive) return;
        const vw = window.innerWidth || WINDOW_SIZE;
        const vh = window.innerHeight || WINDOW_SIZE;
        const nx = (e.clientX - vw * 0.5) / (vw * 0.5);
        const ny = (e.clientY - vh * 0.5) / (vh * 0.5);
        rendererRef.current?.setDragPointer(nx, ny, 0.18);
      }}
      style={{
        position: 'relative',
        width: '100%',
        height: '100%',
        overflow: 'hidden',
        background: 'transparent',
        opacity: isPaused ? 0 : 1,
        transition: 'opacity 200ms ease',
      }}
    >
      {/* Zero-VRAM Static Black Hole SVG Artwork (0 WebGL, 0 FPS when resting) */}
      <StaticBlackHoleSvg palette={activePalette} visible={!webglReady} />

      {/* On-Demand Full-Window WebGL2 Black Hole Canvas (created on interaction, destroyed after 3s idle) */}
      {webglActive && (
        <canvas
          ref={canvasRef}
          style={{
            position: 'absolute',
            inset: 0,
            width: '100%',
            height: '100%',
            display: 'block',
            cursor: 'default',
            opacity: webglReady ? 1 : 0,
            transition: 'opacity 140ms ease',
          }}
        />
      )}

      {/* Drag-and-drop Gravity Capture HUD Pill */}
      {isDragActive && showDropHud && (
        <div
          className="orbit-pill orbit-animate-in"
          style={{
            position: 'absolute',
            top: 16,
            left: '50%',
            transform: 'translateX(-50%)',
            padding: '6px 13px',
            display: 'inline-flex',
            alignItems: 'center',
            gap: 7,
            fontSize: 12,
            fontWeight: 500,
            whiteSpace: 'nowrap',
            borderColor: 'var(--border-active)',
            pointerEvents: 'none',
            zIndex: 15,
            backdropFilter: 'blur(14px)',
            WebkitBackdropFilter: 'blur(14px)',
          }}
        >
          <span
            style={{
              width: 7,
              height: 7,
              borderRadius: 999,
              background: 'var(--accent-primary)',
              boxShadow: '0 0 10px var(--accent-primary)',
            }}
          />
          <span>释放以吸入回收站</span>
          <span
            className="font-mono-tabular"
            style={{ color: 'var(--accent-primary)', fontWeight: 600 }}
          >
            · {Math.max(1, dragCount)} 项
          </span>
        </div>
      )}

      {/* Safety Block / Swallow Confirmation Floating Pill */}
      {!isDragActive && statusPill && (
        <div
          className="orbit-pill orbit-animate-in"
          style={{
            position: 'absolute',
            top: 16,
            left: '50%',
            transform: 'translateX(-50%)',
            maxWidth: 296,
            padding: '6px 12px',
            display: 'inline-flex',
            alignItems: 'center',
            gap: 6,
            fontSize: 11.5,
            fontWeight: 500,
            borderColor:
              statusPill.kind === 'warn'
                ? 'rgba(239, 68, 68, 0.55)'
                : 'var(--border-active)',
            color:
              statusPill.kind === 'warn'
                ? 'var(--danger)'
                : 'var(--text-primary)',
            pointerEvents: 'none',
            zIndex: 16,
            backdropFilter: 'blur(14px)',
            WebkitBackdropFilter: 'blur(14px)',
          }}
        >
          {statusPill.kind === 'warn' ? (
            <AlertTriangle size={13} style={{ flexShrink: 0 }} />
          ) : (
            <CheckCircle2
              size={13}
              style={{ color: 'var(--success)', flexShrink: 0 }}
            />
          )}
          <span
            style={{
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
            }}
          >
            {statusPill.text}
          </span>
        </div>
      )}

      {/* Subtle Hover Move Grip (drag to reposition Black Hole; Alt+Drag also works anywhere) */}
      {isHovered && !isDragActive && !menuPos && initialized && (
        <button
          type="button"
          title="拖动移动黑洞位置（或按住 Alt + 左键拖动）"
          onMouseDown={(e) => {
            if (e.button === 0) {
              e.stopPropagation();
              e.preventDefault();
              startWindowDrag();
            }
          }}
          className="orbit-pill orbit-animate-in"
          style={{
            position: 'absolute',
            bottom: 14,
            left: '50%',
            transform: 'translateX(-50%)',
            padding: '3px 10px',
            display: 'inline-flex',
            alignItems: 'center',
            gap: 5,
            fontSize: 10.5,
            color: 'var(--text-secondary)',
            cursor: 'grab',
            zIndex: 12,
            backdropFilter: 'blur(12px)',
            WebkitBackdropFilter: 'blur(12px)',
          }}
        >
          <GripHorizontal size={12} style={{ color: 'var(--accent-primary)' }} />
          <span className="font-mono-tabular">
            回收站 · {trashCount} 项
          </span>
        </button>
      )}

      {/* Right-Click Glass Context Menu (auto-clamped inside 320x320 viewport) */}
      {menuPos && (
        <div
          ref={menuRef}
          className="orbit-glass orbit-animate-in"
          style={{
            position: 'absolute',
            left: menuPos.x,
            top: menuPos.y,
            width: MENU_WIDTH,
            borderRadius: 13,
            padding: 6,
            zIndex: 30,
            backdropFilter: 'blur(18px)',
            WebkitBackdropFilter: 'blur(18px)',
          }}
        >
          {/* Header Badge */}
          <div
            style={{
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'space-between',
              padding: '5px 9px 7px',
              borderBottom: '1px solid var(--border-subtle)',
              marginBottom: 4,
            }}
          >
            <span
              className="font-mono-tabular"
              style={{
                fontSize: 11.5,
                fontWeight: 600,
                color: 'var(--accent-primary)',
              }}
            >
              回收站 · {trashCount} 项
            </span>
            <span
              className="font-mono-tabular"
              style={{ fontSize: 10.5, color: 'var(--text-muted)' }}
            >
              {formatBytesCompact(trashBytes)}
            </span>
          </div>

          {/* White Hole Restore Latest */}
          <button
            type="button"
            className="orbit-menu-item"
            disabled={!latestRecord && trashCount === 0}
            onClick={() => void handleRestoreLatest()}
            style={{
              opacity: !latestRecord && trashCount === 0 ? 0.45 : 1,
              cursor: !latestRecord && trashCount === 0 ? 'not-allowed' : 'pointer',
              alignItems: 'flex-start',
            }}
          >
            <div style={{ display: 'flex', alignItems: 'flex-start', gap: 8, minWidth: 0 }}>
              <Sparkles
                size={13.5}
                style={{ color: 'var(--accent-primary)', marginTop: 2, flexShrink: 0 }}
              />
              <div style={{ minWidth: 0 }}>
                <div style={{ fontSize: 12.5, fontWeight: 500 }}>白洞还原最近文件</div>
                {latestRecord && (
                  <div
                    style={{
                      fontSize: 10.5,
                      color: 'var(--text-muted)',
                      marginTop: 1,
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      whiteSpace: 'nowrap',
                      maxWidth: 158,
                    }}
                  >
                    {latestRecord.fileName}
                  </div>
                )}
              </div>
            </div>
          </button>

          {/* Open System Recycle Bin */}
          <button
            type="button"
            className="orbit-menu-item"
            onClick={() => {
              setMenuPos(null);
              setConfirmEmpty(false);
              void openTrashFolder();
            }}
          >
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
              <FolderOpen size={13.5} style={{ color: 'var(--text-secondary)' }} />
              <span>打开系统回收站</span>
            </span>
          </button>

          {/* Empty Trash (inline 2-step safe confirmation) */}
          <button
            type="button"
            className="orbit-menu-item danger"
            onClick={() => void handleEmptyTrash()}
            style={{
              background: confirmEmpty ? 'rgba(239, 68, 68, 0.16)' : undefined,
              fontWeight: confirmEmpty ? 600 : 400,
            }}
          >
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
              <Trash2 size={13.5} />
              <span>{confirmEmpty ? '再次点击确认清空' : '清空回收站'}</span>
            </span>
          </button>

          <div className="orbit-menu-divider" />

          {/* Pause Takeover / Reveal Native Desktop */}
          <button
            type="button"
            className="orbit-menu-item"
            onClick={() => void handleTogglePause()}
          >
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
              {isPaused ? (
                <Play size={13.5} style={{ color: 'var(--success)' }} />
              ) : (
                <Pause size={13.5} style={{ color: 'var(--text-secondary)' }} />
              )}
              <span>{isPaused ? '恢复引力场接管' : '暂停接管 / 显露原生桌面'}</span>
            </span>
          </button>

          {/* Spatial Edit Mode (Alt+Shift+E) */}
          <button
            type="button"
            className="orbit-menu-item"
            onClick={() => void handleToggleEditMode()}
          >
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
              <Move
                size={13.5}
                style={{
                  color: runtime?.editMode ? 'var(--accent-primary)' : 'var(--text-secondary)',
                }}
              />
              <span>
                {runtime?.editMode ? '退出空间编辑模式' : '空间编辑模式 (Alt+Shift+E)'}
              </span>
            </span>
          </button>

          {/* Open Control Center */}
          <button
            type="button"
            className="orbit-menu-item"
            onClick={() => void handleOpenSettings()}
          >
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
              <Settings size={13.5} style={{ color: 'var(--text-secondary)' }} />
              <span>打开控制中心</span>
            </span>
          </button>
        </div>
      )}
    </div>
  );
};
