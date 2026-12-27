import React, { useCallback, useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { useOrbitStore } from '@/store/useOrbitStore';
import { orbitIpc } from '@/shared/ipc';
import type { AnchorItem, HitShape } from '@/shared/schema';
import { RopeWidget } from './RopeWidget';
import { BranchWidget } from './BranchWidget';
import { OrbitWidget } from './OrbitWidget';
import { SpatialEditOverlay } from './SpatialEditOverlay';
import { OnboardingCard } from './OnboardingCard';
import { AnchorItemContextMenu, type ItemMenuState } from './widgetShared';

function serializeShapes(shapes: HitShape[]): string {
  return JSON.stringify(shapes);
}

export const CanvasApp: React.FC = () => {
  const {
    config,
    runtime,
    toasts,
    powerState,
    initialized,
    bootstrap,
    completeOnboarding,
    launchItem,
    setEditMode,
    togglePinItem,
    moveItemToAnchor,
    pushToast,
    dismissToast,
  } = useOrbitStore();

  const [viewport, setViewport] = useState(() => ({
    width: window.innerWidth || 1280,
    height: window.innerHeight || 720,
  }));
  const [onboardingBusy, setOnboardingBusy] = useState(false);
  const [itemMenu, setItemMenu] = useState<ItemMenuState | null>(null);
  const [wakeVersion, setWakeVersion] = useState(0);

  const onboardingCardRef = useRef<HTMLDivElement | null>(null);
  const itemMenuRef = useRef<HTMLDivElement | null>(null);
  const toastStackRef = useRef<HTMLDivElement | null>(null);
  const anchorShapesRef = useRef<Map<string, HitShape[]>>(new Map());
  const lastSentShapesKeyRef = useRef<string>('');
  const syncToastShownRef = useRef<boolean>(false);

  useEffect(() => {
    void bootstrap();
  }, [bootstrap]);

  // Listen for Rust hit_test wake-canvas events so 0-FPS DEEP_SLEEP widgets wake smoothly
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let disposed = false;

    void listen('orbitdesk://wake-canvas', () => {
      setWakeVersion((v) => v + 1);
    })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch((err) => {
        console.error('[OrbitDesk][Canvas] listen orbitdesk://wake-canvas failed:', err);
      });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // Track window viewport changes (work area resize / compact canvas bounds / DPI scale)
  useEffect(() => {
    const onResize = () => {
      setViewport({
        width: window.innerWidth || 1280,
        height: window.innerHeight || 720,
      });
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  // Listen for Escape key to exit Spatial Edit Mode cleanly
  useEffect(() => {
    if (!runtime?.editMode) return;
    setItemMenu(null);
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        void setEditMode(false);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [runtime?.editMode, setEditMode]);

  // Show a subtle one-time startup offline sync summary toast
  useEffect(() => {
    if (!initialized || !runtime || syncToastShownRef.current) return;
    syncToastShownRef.current = true;

    const { totalDesktopItems, addedOffline, removedOffline } = runtime.syncSummary;
    if (totalDesktopItems > 0) {
      const diffParts: string[] = [];
      if (addedOffline > 0) diffParts.push(`新增 ${addedOffline}`);
      if (removedOffline > 0) diffParts.push(`移除 ${removedOffline}`);
      pushToast(
        {
          level: 'info',
          title: `已同步 ${totalDesktopItems} 项桌面快捷方式`,
          detail:
            diffParts.length > 0
              ? `离线对账：${diffParts.join(' · ')}（原文件零搬移）`
              : '只读实时映射已就绪 · 原文件零搬移',
        },
        3800,
      );
    }
  }, [initialized, runtime, pushToast]);

  const flushHitRegions = useCallback(() => {
    const dpr = window.devicePixelRatio || 1;
    const isPaused = Boolean(runtime?.pausedByUser);

    if (!initialized || !config || !runtime || isPaused) {
      const emptyKey = `empty@${dpr}`;
      if (lastSentShapesKeyRef.current !== emptyKey) {
        lastSentShapesKeyRef.current = emptyKey;
        void orbitIpc.updateCanvasHitRegions([], dpr);
      }
      return;
    }

    // Spatial Edit Mode owns full-viewport interaction for direct anchor manipulation
    if (runtime.editMode) {
      const fullShapes: HitShape[] = [
        {
          kind: 'rect',
          x: 0,
          y: 0,
          width: Math.ceil(viewport.width),
          height: Math.ceil(viewport.height),
        },
      ];
      const editKey = `edit:${viewport.width}x${viewport.height}@${dpr}`;
      if (lastSentShapesKeyRef.current !== editKey) {
        lastSentShapesKeyRef.current = editKey;
        void orbitIpc.updateCanvasHitRegions(fullShapes, dpr);
      }
      return;
    }

    const shapes: HitShape[] = [];
    for (const list of anchorShapesRef.current.values()) {
      for (const shape of list) {
        shapes.push(shape);
      }
    }

    if (!config.desktop.onboardingCompleted && onboardingCardRef.current) {
      const rect = onboardingCardRef.current.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        shapes.push({
          kind: 'rect',
          x: Math.floor(rect.left) - 4,
          y: Math.floor(rect.top) - 4,
          width: Math.ceil(rect.width) + 8,
          height: Math.ceil(rect.height) + 8,
        });
      }
    }

    if (itemMenu && itemMenuRef.current) {
      const rect = itemMenuRef.current.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        shapes.push({
          kind: 'rect',
          x: Math.floor(rect.left) - 6,
          y: Math.floor(rect.top) - 6,
          width: Math.ceil(rect.width) + 12,
          height: Math.ceil(rect.height) + 12,
        });
      }
    }

    if (toasts.length > 0 && toastStackRef.current) {
      const rect = toastStackRef.current.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        shapes.push({
          kind: 'rect',
          x: Math.floor(rect.left) - 4,
          y: Math.floor(rect.top) - 4,
          width: Math.ceil(rect.width) + 8,
          height: Math.ceil(rect.height) + 8,
        });
      }
    }

    const key = `${serializeShapes(shapes)}@${dpr}`;
    if (lastSentShapesKeyRef.current !== key) {
      lastSentShapesKeyRef.current = key;
      void orbitIpc.updateCanvasHitRegions(shapes, dpr);
    }
  }, [
    initialized,
    config,
    runtime,
    viewport.width,
    viewport.height,
    itemMenu,
    toasts.length,
  ]);

  const handleAnchorHitShapesChange = useCallback(
    (anchorId: string, shapes: HitShape[]) => {
      if (shapes.length === 0) {
        anchorShapesRef.current.delete(anchorId);
      } else {
        anchorShapesRef.current.set(anchorId, shapes);
      }
      flushHitRegions();
    },
    [flushHitRegions],
  );

  // Re-sync hit regions when pause/edit state, onboarding, context menu, toasts, or viewport change
  useEffect(() => {
    const raf = window.requestAnimationFrame(() => {
      flushHitRegions();
    });
    return () => window.cancelAnimationFrame(raf);
  }, [
    flushHitRegions,
    viewport.width,
    viewport.height,
    runtime?.pausedByUser,
    runtime?.editMode,
    runtime?.canvasViewportOrigin.x,
    runtime?.canvasViewportOrigin.y,
    config?.desktop.onboardingCompleted,
    itemMenu,
    toasts.length,
  ]);

  const handleChooseOnboarding = async (hideNativeIcons: boolean) => {
    setOnboardingBusy(true);
    try {
      await completeOnboarding(hideNativeIcons);
    } finally {
      setOnboardingBusy(false);
    }
  };

  const handleLaunchItem = useCallback(
    (item: AnchorItem) => {
      void launchItem(item.targetPath, item.args);
    },
    [launchItem],
  );

  const handleOpenItemMenu = useCallback(
    (anchorId: string, item: AnchorItem, x: number, y: number) => {
      if (runtime?.editMode) return;
      setItemMenu({ anchorId, item, x, y });
    },
    [runtime?.editMode],
  );

  if (!initialized || !config || !runtime) {
    return null;
  }

  // When paused by user (Boss Key or menu): hide all widgets cleanly so 100% of clicks pass through
  if (runtime.pausedByUser) {
    return null;
  }

  const renderPaused = powerState.hibernated;
  const interactiveFps: 60 | 90 = config.performance.targetFps === 90 ? 90 : 60;
  const enabledAnchors = config.anchors.filter((a) => a.enabled);

  return (
    <div
      style={{
        position: 'fixed',
        inset: 0,
        overflow: 'hidden',
        background: 'transparent',
        pointerEvents: 'none',
      }}
    >
      {/* Multi-Anchor Physics Widgets (Rope / Branch / Orbit) */}
      {enabledAnchors.map((anchor) => {
        if (anchor.morphology === 'branch') {
          return (
            <BranchWidget
              key={anchor.id}
              anchor={anchor}
              themeId={config.theme.activeThemeId}
              viewportWidth={viewport.width}
              viewportHeight={viewport.height}
              viewportOrigin={runtime.canvasViewportOrigin}
              paused={renderPaused}
              reduceMotion={config.performance.reduceMotion}
              interactiveFps={interactiveFps}
              wakeVersion={wakeVersion}
              onLaunchItem={handleLaunchItem}
              onOpenItemMenu={handleOpenItemMenu}
              onHitShapesChange={handleAnchorHitShapesChange}
            />
          );
        }

        if (anchor.morphology === 'orbit') {
          return (
            <OrbitWidget
              key={anchor.id}
              anchor={anchor}
              themeId={config.theme.activeThemeId}
              viewportWidth={viewport.width}
              viewportHeight={viewport.height}
              viewportOrigin={runtime.canvasViewportOrigin}
              paused={renderPaused}
              reduceMotion={config.performance.reduceMotion}
              interactiveFps={interactiveFps}
              wakeVersion={wakeVersion}
              onLaunchItem={handleLaunchItem}
              onOpenItemMenu={handleOpenItemMenu}
              onHitShapesChange={handleAnchorHitShapesChange}
            />
          );
        }

        return (
          <RopeWidget
            key={anchor.id}
            anchor={anchor}
            themeId={config.theme.activeThemeId}
            viewportWidth={viewport.width}
            viewportHeight={viewport.height}
            viewportOrigin={runtime.canvasViewportOrigin}
            paused={renderPaused}
            reduceMotion={config.performance.reduceMotion}
            interactiveFps={interactiveFps}
            wakeVersion={wakeVersion}
            onLaunchItem={handleLaunchItem}
            onOpenItemMenu={handleOpenItemMenu}
            onHitShapesChange={handleAnchorHitShapesChange}
          />
        );
      })}

      {/* Spatial Edit Mode HUD & Direct Manipulation Handles */}
      {runtime.editMode && (
        <SpatialEditOverlay
          config={config}
          themeId={config.theme.activeThemeId}
          viewportWidth={viewport.width}
          viewportHeight={viewport.height}
          viewportOrigin={runtime.canvasViewportOrigin}
        />
      )}

      {/* Right-Click Minimal Glass Shortcut Item Menu */}
      {itemMenu && !runtime.editMode && (
        <AnchorItemContextMenu
          menu={itemMenu}
          anchors={config.anchors}
          viewportWidth={viewport.width}
          viewportHeight={viewport.height}
          menuRef={itemMenuRef}
          onClose={() => setItemMenu(null)}
          onLaunch={handleLaunchItem}
          onTogglePin={(anchorId, itemId) => void togglePinItem(anchorId, itemId)}
          onMoveToAnchor={(fromId, toId, itemId) =>
            void moveItemToAnchor(fromId, toId, itemId)
          }
          onEnterEditMode={() => void setEditMode(true)}
        />
      )}

      {/* First-Run Non-Invasive Consumer Safety Guide */}
      {!config.desktop.onboardingCompleted && !runtime.editMode && (
        <OnboardingCard
          cardRef={onboardingCardRef}
          busy={onboardingBusy}
          onChoose={(hide) => void handleChooseOnboarding(hide)}
        />
      )}

      {/* Subtle Bottom-Center Toast Notification Stack */}
      {toasts.length > 0 && (
        <div
          ref={toastStackRef}
          style={{
            position: 'fixed',
            left: '50%',
            bottom: 24,
            transform: 'translateX(-50%)',
            display: 'flex',
            flexDirection: 'column',
            alignItems: 'center',
            gap: 8,
            zIndex: 95,
            pointerEvents: 'auto',
          }}
        >
          {toasts.map((toast) => (
            <button
              key={toast.id}
              type="button"
              onClick={() => dismissToast(toast.id)}
              className="orbit-pill orbit-animate-in"
              style={{
                padding: '8px 16px',
                display: 'inline-flex',
                alignItems: 'center',
                gap: 9,
                cursor: 'pointer',
                textAlign: 'left',
                borderColor:
                  toast.level === 'error'
                    ? 'rgba(239, 68, 68, 0.55)'
                    : toast.level === 'warn'
                      ? 'var(--border-active)'
                      : 'var(--border-subtle)',
                backdropFilter: 'blur(16px)',
                WebkitBackdropFilter: 'blur(16px)',
              }}
            >
              <span
                style={{
                  width: 7,
                  height: 7,
                  borderRadius: 999,
                  flexShrink: 0,
                  background:
                    toast.level === 'error'
                      ? 'var(--danger)'
                      : toast.level === 'warn'
                        ? 'var(--accent-primary)'
                        : 'var(--success)',
                  boxShadow:
                    toast.level === 'error'
                      ? '0 0 8px var(--danger)'
                      : toast.level === 'warn'
                        ? '0 0 8px var(--accent-primary)'
                        : '0 0 8px var(--success)',
                }}
              />
              <span style={{ fontSize: 12, fontWeight: 600, color: 'var(--text-primary)' }}>
                {toast.title}
              </span>
              {toast.detail && (
                <span style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                  · {toast.detail}
                </span>
              )}
            </button>
          ))}
        </div>
      )}
    </div>
  );
};
