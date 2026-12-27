import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ChevronLeft, ChevronRight, Waves } from 'lucide-react';
import type {
  AnchorItem,
  CanvasViewportOrigin,
  HitShape,
  PhysicsAnchor,
  ThemeId,
} from '@/shared/schema';
import { THEMES } from '@/shared/themes';
import { iconUrlForKey } from '@/shared/ipc';
import { useOrbitStore } from '@/store/useOrbitStore';
import {
  observePhysicalCanvasSize,
  PowerGovernor,
  resolveMonitorAnchorCoord,
  RopeSimulation,
  type PowerTier,
  type RopeIconState,
} from '@/engine';
import {
  FallbackGlyph,
  PinnedDot,
  sortPinnedFirst,
  sourceTypeLabel,
  toEngineViewportOrigin,
} from './widgetShared';

interface RopeWidgetProps {
  anchor: PhysicsAnchor;
  themeId: ThemeId;
  viewportWidth: number;
  viewportHeight: number;
  viewportOrigin?: CanvasViewportOrigin;
  paused: boolean;
  reduceMotion: boolean;
  interactiveFps: 60 | 90;
  wakeVersion?: number;
  onLaunchItem: (item: AnchorItem) => void;
  onOpenItemMenu?: (anchorId: string, item: AnchorItem, x: number, y: number) => void;
  onHitShapesChange: (anchorId: string, shapes: HitShape[]) => void;
}

const BASE_ICON_SIZE = 44;

export const RopeWidget: React.FC<RopeWidgetProps> = ({
  anchor,
  themeId,
  viewportWidth,
  viewportHeight,
  viewportOrigin,
  paused,
  reduceMotion,
  interactiveFps,
  wakeVersion = 0,
  onLaunchItem,
  onOpenItemMenu,
  onHitShapesChange,
}) => {
  const hibernated = useOrbitStore((s) => s.powerState.hibernated);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const simRef = useRef<RopeSimulation | null>(null);
  const governorRef = useRef<PowerGovernor | null>(null);
  const burstUntilRef = useRef<number>(0);
  const itemNodeRefs = useRef<Map<string, HTMLButtonElement>>(new Map());
  const labelRef = useRef<HTMLDivElement | null>(null);
  const pointerInsideRef = useRef<boolean>(false);
  const focalIdRef = useRef<string | null>(null);
  const collapseTimerRef = useRef<number | null>(null);

  const [pageIndex, setPageIndex] = useState<number>(0);
  const [focusedItemId, setFocusedItemId] = useState<string | null>(null);
  const [failedIcons, setFailedIcons] = useState<Record<string, boolean>>({});
  const [launchingId, setLaunchingId] = useState<string | null>(null);
  const [compactExpanded, setCompactExpanded] = useState<boolean>(!anchor.compactMode);

  const engineOrigin = useMemo(
    () => toEngineViewportOrigin(viewportOrigin),
    [viewportOrigin],
  );

  // Sync compactExpanded when anchor.compactMode toggles
  useEffect(() => {
    if (!anchor.compactMode) {
      if (collapseTimerRef.current !== null) {
        window.clearTimeout(collapseTimerRef.current);
        collapseTimerRef.current = null;
      }
      setCompactExpanded(true);
    } else if (!pointerInsideRef.current) {
      setCompactExpanded(false);
    }
  }, [anchor.compactMode]);

  useEffect(() => {
    return () => {
      if (collapseTimerRef.current !== null) {
        window.clearTimeout(collapseTimerRef.current);
      }
    };
  }, []);

  const palette = THEMES[themeId] ?? THEMES['deep-space'];
  const maxVisible = Math.max(4, anchor.maxVisibleItems ?? 14);
  const sortedItems = useMemo(() => sortPinnedFirst(anchor.items), [anchor.items]);
  const totalPages = Math.max(1, Math.ceil(sortedItems.length / maxVisible));
  const safePageIndex = Math.min(pageIndex, totalPages - 1);

  useEffect(() => {
    if (pageIndex !== safePageIndex) {
      setPageIndex(safePageIndex);
    }
  }, [pageIndex, safePageIndex]);

  const visibleAnchor = useMemo<PhysicsAnchor>(() => {
    if (sortedItems.length <= maxVisible) {
      return { ...anchor, items: sortedItems };
    }
    const start = safePageIndex * maxVisible;
    return {
      ...anchor,
      items: sortedItems.slice(start, start + maxVisible),
    };
  }, [anchor, sortedItems, maxVisible, safePageIndex]);

  const items = visibleAnchor.items;
  const itemsRef = useRef<AnchorItem[]>(items);
  itemsRef.current = items;

  const isCollapsed = Boolean(anchor.compactMode && !compactExpanded);

  // Compute micro-pill position for compactMode (midpoint of rope pins, offset by viewportOrigin)
  const compactPillPos = useMemo(() => {
    const p0 = anchor.anchorPoints[0]
      ? resolveMonitorAnchorCoord(anchor.anchorPoints[0], viewportWidth, viewportHeight, engineOrigin)
      : { x: viewportWidth * 0.25, y: 20 };
    const p1 = anchor.anchorPoints[1]
      ? resolveMonitorAnchorCoord(anchor.anchorPoints[1], viewportWidth, viewportHeight, engineOrigin)
      : p0;
    const midX = (p0.x + p1.x) * 0.5;
    const midY = Math.max(22, Math.min(p0.y, p1.y) + 22);
    return {
      x: Math.max(84, Math.min(viewportWidth - 84, midX)),
      y: Math.max(22, Math.min(viewportHeight - 28, midY)),
    };
  }, [anchor.anchorPoints, viewportWidth, viewportHeight, engineOrigin]);

  // Offset pager pill by -viewportOrigin.x, -viewportOrigin.y via resolveMonitorAnchorCoord
  const pagerPos = useMemo(() => {
    const rightPin = anchor.anchorPoints[1] ?? anchor.anchorPoints[0];
    if (!rightPin) {
      return { x: viewportWidth * 0.88, y: 20 };
    }
    const pt = resolveMonitorAnchorCoord(rightPin, viewportWidth, viewportHeight, engineOrigin);
    return {
      x: Math.min(viewportWidth - 62, Math.max(76, pt.x + 18)),
      y: Math.min(viewportHeight - 24, Math.max(20, pt.y + 20)),
    };
  }, [anchor.anchorPoints, viewportWidth, viewportHeight, engineOrigin]);

  const emitHitShapes = useCallback(() => {
    if (paused || !anchor.enabled) {
      onHitShapesChange(anchor.id, []);
      return;
    }

    if (isCollapsed) {
      onHitShapesChange(anchor.id, [
        {
          kind: 'rect',
          x: Math.round(compactPillPos.x - 86),
          y: Math.round(compactPillPos.y - 20),
          width: 172,
          height: 40,
        },
      ]);
      return;
    }

    const sim = simRef.current;
    if (!sim) return;

    const hoverPad = Math.ceil(BASE_ICON_SIZE * Math.max(0, anchor.hoverScale - 1) * 0.45 + 16);
    const shapes = sim.computeHitShapes(hoverPad);
    if (totalPages > 1) {
      shapes.push({
        kind: 'rect',
        x: Math.round(pagerPos.x - 52),
        y: Math.round(pagerPos.y - 18),
        width: 104,
        height: 36,
      });
    }
    onHitShapesChange(anchor.id, shapes);
  }, [
    anchor.id,
    anchor.enabled,
    anchor.hoverScale,
    paused,
    isCollapsed,
    compactPillPos,
    totalPages,
    pagerPos,
    onHitShapesChange,
  ]);

  // Create once or smoothly sync RopeSimulation with viewportOrigin
  useEffect(() => {
    if (!simRef.current) {
      simRef.current = RopeSimulation.fromPhysicsAnchor(
        visibleAnchor,
        viewportWidth,
        viewportHeight,
        BASE_ICON_SIZE,
        reduceMotion,
        engineOrigin,
      );
    } else {
      simRef.current.syncFromPhysicsAnchor(
        visibleAnchor,
        viewportWidth,
        viewportHeight,
        reduceMotion,
        engineOrigin,
      );
    }
    simRef.current.step(1 / 60, performance.now());
    emitHitShapes();
    governorRef.current?.requestSingleFrame();
  }, [visibleAnchor, viewportWidth, viewportHeight, reduceMotion, engineOrigin, emitHitShapes]);

  // Re-emit hit shapes whenever collapse state changes
  useEffect(() => {
    emitHitShapes();
  }, [isCollapsed, emitHitShapes]);

  // Immediately suspend PowerGovernor (0 FPS) when powerState.hibernated becomes true
  useEffect(() => {
    const gov = governorRef.current;
    if (!gov) return;
    if (hibernated) {
      gov.setTier('SUSPENDED');
    } else if (gov.getTier() === 'SUSPENDED') {
      gov.setTier('DEEP_SLEEP');
      gov.requestSingleFrame();
    }
  }, [hibernated]);

  // Wake smoothly on Rust hit_test wake-canvas event
  useEffect(() => {
    if (!wakeVersion || paused || hibernated || !anchor.enabled) return;
    simRef.current?.wake();
    governorRef.current?.requestSingleFrame();
  }, [wakeVersion, paused, hibernated, anchor.enabled]);

  // Cleanup hit shapes on unmount
  useEffect(() => {
    return () => {
      onHitShapesChange(anchor.id, []);
    };
  }, [anchor.id, onHitShapesChange]);

  // Global pointer & wheel listeners
  useEffect(() => {
    if (paused || hibernated || !anchor.enabled) return;

    const handlePointerMove = (e: PointerEvent) => {
      const sim = simRef.current;
      if (isCollapsed) {
        const dx = Math.abs(e.clientX - compactPillPos.x);
        const dy = Math.abs(e.clientY - compactPillPos.y);
        if (dx <= 90 && dy <= 28) {
          pointerInsideRef.current = true;
          if (collapseTimerRef.current !== null) {
            window.clearTimeout(collapseTimerRef.current);
            collapseTimerRef.current = null;
          }
          setCompactExpanded(true);
          burstUntilRef.current = performance.now() + 900;
          sim?.setPointer(e.clientX, e.clientY, performance.now());
          governorRef.current?.setTier('INTERACTIVE_HOVER');
        }
        return;
      }

      pointerInsideRef.current = true;
      if (collapseTimerRef.current !== null) {
        window.clearTimeout(collapseTimerRef.current);
        collapseTimerRef.current = null;
      }
      sim?.setPointer(e.clientX, e.clientY, performance.now());
      governorRef.current?.setTier('INTERACTIVE_HOVER');

      // In compactMode, if cursor drifts far from this rope's envelope, start collapse timer
      if (anchor.compactMode && sim) {
        const snap = sim.getSnapshot();
        let minD2 = Infinity;
        for (let i = 0; i < snap.icons.length; i++) {
          const ic = snap.icons[i];
          const d2 = (e.clientX - ic.x) ** 2 + (e.clientY - ic.y) ** 2;
          if (d2 < minD2) minD2 = d2;
        }
        if (snap.icons.length === 0) {
          minD2 = (e.clientX - compactPillPos.x) ** 2 + (e.clientY - compactPillPos.y) ** 2;
        }
        if (minD2 > 140 * 140 && collapseTimerRef.current === null) {
          collapseTimerRef.current = window.setTimeout(() => {
            collapseTimerRef.current = null;
            pointerInsideRef.current = false;
            setCompactExpanded(false);
          }, 280);
        }
      }
    };

    const handlePointerLeave = () => {
      pointerInsideRef.current = false;
      simRef.current?.clearPointer();
      burstUntilRef.current = Math.max(burstUntilRef.current, performance.now() + 900);
      if (anchor.compactMode && collapseTimerRef.current === null) {
        collapseTimerRef.current = window.setTimeout(() => {
          collapseTimerRef.current = null;
          setCompactExpanded(false);
        }, 280);
      }
    };

    const handleWheel = (e: WheelEvent) => {
      if (totalPages <= 1 || !pointerInsideRef.current || isCollapsed) return;
      if (Math.abs(e.deltaY) < 8) return;
      setPageIndex((prev) =>
        e.deltaY > 0 ? (prev + 1) % totalPages : (prev - 1 + totalPages) % totalPages,
      );
    };

    window.addEventListener('pointermove', handlePointerMove, { passive: true });
    window.addEventListener('wheel', handleWheel, { passive: true });
    document.addEventListener('mouseleave', handlePointerLeave);
    window.addEventListener('blur', handlePointerLeave);

    return () => {
      window.removeEventListener('pointermove', handlePointerMove);
      window.removeEventListener('wheel', handleWheel);
      document.removeEventListener('mouseleave', handlePointerLeave);
      window.removeEventListener('blur', handlePointerLeave);
    };
  }, [paused, hibernated, anchor.enabled, anchor.compactMode, isCollapsed, compactPillPos, totalPages]);

  // Main Canvas2D + GPU-composited DOM transform loop
  useEffect(() => {
    if (paused || !anchor.enabled || isCollapsed) return;

    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    let cssWidth = viewportWidth;
    let cssHeight = viewportHeight;

    const stopResize = observePhysicalCanvasSize(canvas, (size) => {
      canvas.width = size.physicalWidth;
      canvas.height = size.physicalHeight;
      cssWidth = size.cssWidth;
      cssHeight = size.cssHeight;
      ctx.setTransform(size.dpr, 0, 0, size.dpr, 0, 0);
      governorRef.current?.requestSingleFrame();
    });

    const onTick = (dt: number, nowMs: number) => {
      const sim = simRef.current;
      if (!sim) return;

      const snapshot = sim.step(dt, nowMs);
      const { polyline, nodeCount, icons, focalIndex, hoverActive, sleeping } = snapshot;

      ctx.clearRect(0, 0, cssWidth, cssHeight);

      if (nodeCount >= 2) {
        ctx.save();
        ctx.lineCap = 'round';
        ctx.lineJoin = 'round';

        ctx.beginPath();
        ctx.moveTo(polyline[0], polyline[1]);
        for (let i = 1; i < nodeCount - 1; i++) {
          const x1 = polyline[i * 2];
          const y1 = polyline[i * 2 + 1];
          const x2 = polyline[(i + 1) * 2];
          const y2 = polyline[(i + 1) * 2 + 1];
          ctx.quadraticCurveTo(x1, y1, (x1 + x2) * 0.5, (y1 + y2) * 0.5);
        }
        const endX = polyline[(nodeCount - 1) * 2];
        const endY = polyline[(nodeCount - 1) * 2 + 1];
        ctx.lineTo(endX, endY);
        ctx.strokeStyle = palette.ropeGlow;
        ctx.lineWidth = hoverActive ? 6.5 : 5.0;
        ctx.stroke();

        for (let i = 0; i < nodeCount - 1; i++) {
          const t = i / Math.max(1, nodeCount - 2);
          const taper = 1.55 + Math.sin(t * Math.PI) * 1.15;
          ctx.beginPath();
          ctx.moveTo(polyline[i * 2], polyline[i * 2 + 1]);
          ctx.lineTo(polyline[(i + 1) * 2], polyline[(i + 1) * 2 + 1]);
          ctx.strokeStyle = palette.ropeStroke;
          ctx.lineWidth = taper;
          ctx.stroke();
        }

        for (let i = 0; i < icons.length; i++) {
          const ic = icons[i];
          ctx.beginPath();
          ctx.moveTo(ic.attachX, ic.attachY);
          ctx.lineTo(ic.x, ic.y);
          ctx.strokeStyle =
            ic.hoverWeight > 0.35 ? palette.ropeHighlight : palette.ropeStroke;
          ctx.lineWidth = 1.2 + ic.hoverWeight * 0.5;
          ctx.stroke();

          ctx.beginPath();
          ctx.arc(ic.attachX, ic.attachY, 2.2 + ic.hoverWeight * 1.1, 0, Math.PI * 2);
          ctx.fillStyle =
            ic.hoverWeight > 0.35 ? palette.ropeHighlight : palette.ropeStroke;
          ctx.fill();
        }

        if (focalIndex >= 0 && focalIndex < icons.length) {
          const focal = icons[focalIndex];
          const pulseRadius = 46 + focal.hoverWeight * 14;
          const grad = ctx.createRadialGradient(
            focal.x,
            focal.y,
            2,
            focal.x,
            focal.y,
            pulseRadius,
          );
          grad.addColorStop(0, palette.ropeHighlight);
          grad.addColorStop(1, 'rgba(0, 0, 0, 0)');
          ctx.beginPath();
          ctx.arc(focal.x, focal.y, pulseRadius, 0, Math.PI * 2);
          ctx.fillStyle = grad;
          ctx.globalAlpha = 0.22 * focal.hoverWeight;
          ctx.fill();
          ctx.globalAlpha = 1;
        }

        for (const pin of snapshot.anchors) {
          ctx.beginPath();
          ctx.arc(pin.x, pin.y, 7.0, 0, Math.PI * 2);
          ctx.fillStyle = palette.ropeGlow;
          ctx.fill();

          ctx.beginPath();
          ctx.arc(pin.x, pin.y, 3.2, 0, Math.PI * 2);
          ctx.fillStyle = palette.ropeHighlight;
          ctx.fill();
        }
        ctx.restore();
      }

      let focusedIcon: RopeIconState | null = null;
      for (let i = 0; i < icons.length; i++) {
        const icon = icons[i];
        const el = itemNodeRefs.current.get(icon.id);
        if (!el) continue;

        el.style.transform = `translate3d(${icon.x.toFixed(2)}px, ${icon.y.toFixed(2)}px, 0) translate(-50%, -50%) scale(${icon.scale.toFixed(3)}) rotate(${icon.rotationRad.toFixed(4)}rad)`;
        el.style.zIndex = icon.isFocused ? '20' : '10';

        if (icon.isFocused) {
          focusedIcon = icon;
        }
      }

      const nextFocalId = focusedIcon ? focusedIcon.id : null;
      if (focalIdRef.current !== nextFocalId) {
        focalIdRef.current = nextFocalId;
        setFocusedItemId(nextFocalId);
      }

      const labelEl = labelRef.current;
      if (labelEl && focusedIcon) {
        const halfPill = Math.max(76, labelEl.offsetWidth * 0.5);
        const clampedX = Math.max(
          halfPill + 14,
          Math.min(cssWidth - halfPill - 14, focusedIcon.x),
        );
        const yOffset = BASE_ICON_SIZE * focusedIcon.scale * 0.5 + 16;
        const clampedY = Math.min(cssHeight - 40, focusedIcon.y + yOffset);
        labelEl.style.transform = `translate3d(${clampedX.toFixed(1)}px, ${clampedY.toFixed(1)}px, 0) translate(-50%, 0)`;
      }

      const gov = governorRef.current;
      if (
        gov &&
        !pointerInsideRef.current &&
        !hoverActive &&
        nowMs > burstUntilRef.current &&
        (sleeping || reduceMotion || nowMs > burstUntilRef.current + 800)
      ) {
        if (gov.getTier() !== 'DEEP_SLEEP') {
          gov.setTier('DEEP_SLEEP');
        }
      }
    };

    const initialTier: PowerTier = hibernated ? 'SUSPENDED' : 'DEEP_SLEEP';

    const governor = new PowerGovernor(onTick, {
      initialTier,
      ambientFps: 20,
      interactiveFps,
      reduceMotion,
    });
    governorRef.current = governor;
    governor.start();
    if (!hibernated) {
      governor.requestSingleFrame();
      if (pointerInsideRef.current || performance.now() < burstUntilRef.current) {
        governor.setTier('INTERACTIVE_HOVER');
      }
    }

    return () => {
      stopResize();
      governor.dispose();
      governorRef.current = null;
    };
  }, [
    paused,
    hibernated,
    anchor.enabled,
    isCollapsed,
    viewportWidth,
    viewportHeight,
    interactiveFps,
    reduceMotion,
    palette.ropeStroke,
    palette.ropeHighlight,
    palette.ropeGlow,
  ]);

  const handleIconClick = useCallback(
    (item: AnchorItem, index: number) => {
      burstUntilRef.current = performance.now() + 1400;
      if (!hibernated) {
        governorRef.current?.setTier('INTERACTIVE_HOVER');
      }
      const snap = simRef.current?.getSnapshot();
      const iconState = snap?.icons[index];
      if (iconState) {
        simRef.current?.pluck(iconState.attachX, iconState.attachY, 0, 520);
      }

      setLaunchingId(item.id);
      window.setTimeout(() => {
        setLaunchingId((prev) => (prev === item.id ? null : prev));
      }, 240);
      onLaunchItem(item);
    },
    [onLaunchItem, hibernated],
  );

  const focusedItem = useMemo(
    () => (focusedItemId ? itemsRef.current.find((i) => i.id === focusedItemId) ?? null : null),
    [focusedItemId],
  );

  if (paused || !anchor.enabled) {
    return null;
  }

  // Compact Mode Collapsed Micro-Pill (expands immediately on zero-click hover)
  if (isCollapsed) {
    return (
      <div
        className="orbit-pill orbit-animate-in"
        onPointerEnter={() => {
          pointerInsideRef.current = true;
          if (collapseTimerRef.current !== null) {
            window.clearTimeout(collapseTimerRef.current);
            collapseTimerRef.current = null;
          }
          setCompactExpanded(true);
        }}
        style={{
          position: 'fixed',
          left: compactPillPos.x,
          top: compactPillPos.y,
          transform: 'translate(-50%, -50%)',
          padding: '5px 13px',
          display: 'inline-flex',
          alignItems: 'center',
          gap: 7,
          pointerEvents: 'auto',
          cursor: 'pointer',
          zIndex: 25,
          borderColor: 'var(--border-active)',
          backdropFilter: 'blur(16px)',
          WebkitBackdropFilter: 'blur(16px)',
        }}
      >
        <Waves size={13} style={{ color: 'var(--accent-primary)' }} />
        <span style={{ fontSize: 12, fontWeight: 600, color: 'var(--text-primary)' }}>
          {anchor.name}
        </span>
        <span
          className="font-mono-tabular"
          style={{ fontSize: 11, color: 'var(--accent-primary)' }}
        >
          · {anchor.items.length}
        </span>
      </div>
    );
  }

  return (
    <div style={{ position: 'fixed', inset: 0, pointerEvents: 'none' }}>
      <canvas
        ref={canvasRef}
        style={{
          position: 'fixed',
          inset: 0,
          width: '100%',
          height: '100%',
          pointerEvents: 'none',
        }}
      />

      {items.map((item, idx) => {
        const iconSrc = item.iconCacheKey ? iconUrlForKey(item.iconCacheKey) : '';
        const showFallback = !iconSrc || failedIcons[item.id];
        const isFocused = focusedItemId === item.id;
        const isLaunching = launchingId === item.id;

        return (
          <button
            key={item.id}
            ref={(el) => {
              if (el) {
                itemNodeRefs.current.set(item.id, el);
              } else {
                itemNodeRefs.current.delete(item.id);
              }
            }}
            type="button"
            aria-label={item.label}
            onClick={() => handleIconClick(item, idx)}
            onContextMenu={(e) => {
              e.preventDefault();
              e.stopPropagation();
              onOpenItemMenu?.(anchor.id, item, e.clientX, e.clientY);
            }}
            style={{
              position: 'fixed',
              left: 0,
              top: 0,
              width: BASE_ICON_SIZE,
              height: BASE_ICON_SIZE,
              borderRadius: 13,
              border: '1px solid',
              borderColor: isFocused
                ? 'var(--border-active)'
                : palette.isLight
                  ? 'rgba(24, 24, 27, 0.14)'
                  : 'rgba(255, 255, 255, 0.14)',
              background: isFocused
                ? 'var(--bg-glass-elevated)'
                : palette.isLight
                  ? 'rgba(252, 250, 247, 0.76)'
                  : 'rgba(13, 17, 29, 0.60)',
              boxShadow: isFocused
                ? `inset 0 1px 0 0 var(--border-rim-top), 0 10px 26px -4px rgba(0, 0, 0, 0.56), 0 0 18px ${palette.ropeGlow}`
                : 'inset 0 1px 0 0 var(--border-rim-top), 0 6px 16px -4px rgba(0, 0, 0, 0.44)',
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'center',
              padding: 7,
              cursor: 'pointer',
              pointerEvents: 'auto',
              willChange: 'transform',
              opacity: isLaunching ? 0.8 : 1,
              transition: 'border-color 140ms ease, background 140ms ease, box-shadow 140ms ease',
            }}
          >
            {item.pinned && <PinnedDot />}
            {showFallback ? (
              <FallbackGlyph sourceType={item.sourceType} />
            ) : (
              <img
                src={iconSrc}
                alt={item.label}
                loading="lazy"
                decoding="async"
                draggable={false}
                onError={() =>
                  setFailedIcons((prev) =>
                    prev[item.id] ? prev : { ...prev, [item.id]: true },
                  )
                }
                style={{
                  width: 32,
                  height: 32,
                  objectFit: 'contain',
                  pointerEvents: 'none',
                  filter: palette.isLight
                    ? 'drop-shadow(0 2px 4px rgba(0, 0, 0, 0.22))'
                    : 'drop-shadow(0 3px 6px rgba(0, 0, 0, 0.54))',
                }}
              />
            )}
          </button>
        );
      })}

      {totalPages > 1 && (
        <div
          className="orbit-pill"
          style={{
            position: 'fixed',
            left: pagerPos.x,
            top: pagerPos.y,
            transform: 'translate(-50%, -50%)',
            display: 'inline-flex',
            alignItems: 'center',
            gap: 4,
            padding: '3px 6px',
            pointerEvents: 'auto',
            zIndex: 30,
          }}
        >
          <button
            type="button"
            aria-label="上一组快捷方式"
            onClick={() => setPageIndex((p) => (p - 1 + totalPages) % totalPages)}
            style={{
              background: 'transparent',
              border: 'none',
              color: 'var(--text-secondary)',
              cursor: 'pointer',
              display: 'flex',
              padding: 2,
            }}
          >
            <ChevronLeft size={13} />
          </button>
          <span
            className="font-mono-tabular"
            style={{ fontSize: 10.5, color: 'var(--text-primary)', padding: '0 2px' }}
          >
            {safePageIndex + 1}/{totalPages}
          </span>
          <button
            type="button"
            aria-label="下一组快捷方式"
            onClick={() => setPageIndex((p) => (p + 1) % totalPages)}
            style={{
              background: 'transparent',
              border: 'none',
              color: 'var(--text-secondary)',
              cursor: 'pointer',
              display: 'flex',
              padding: 2,
            }}
          >
            <ChevronRight size={13} />
          </button>
        </div>
      )}

      <div
        ref={labelRef}
        className="orbit-pill"
        style={{
          position: 'fixed',
          left: 0,
          top: 0,
          padding: '5px 12px',
          display: 'inline-flex',
          alignItems: 'center',
          gap: 7,
          maxWidth: 280,
          pointerEvents: 'none',
          zIndex: 35,
          opacity: focusedItem ? 1 : 0,
          transition: 'opacity 120ms ease',
          backdropFilter: 'blur(16px)',
          WebkitBackdropFilter: 'blur(16px)',
          willChange: 'transform, opacity',
        }}
      >
        {focusedItem && (
          <>
            <span
              style={{
                fontSize: 12,
                fontWeight: 500,
                color: 'var(--text-primary)',
                whiteSpace: 'nowrap',
                overflow: 'hidden',
                textOverflow: 'ellipsis',
              }}
            >
              {focusedItem.label}
            </span>
            <span
              className="font-mono-tabular"
              style={{
                fontSize: 10,
                padding: '1px 6px',
                borderRadius: 999,
                background: 'var(--bg-glass-primary)',
                border: '1px solid var(--border-subtle)',
                color: 'var(--accent-primary)',
                flexShrink: 0,
              }}
            >
              {sourceTypeLabel(focusedItem.sourceType)}
            </span>
          </>
        )}
      </div>
    </div>
  );
};
