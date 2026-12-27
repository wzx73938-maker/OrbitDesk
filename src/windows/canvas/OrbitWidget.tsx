import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ChevronLeft, ChevronRight, Orbit } from 'lucide-react';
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
  OrbitSimulation,
  PowerGovernor,
  resolveMonitorAnchorCoord,
  type OrbitIconState,
  type PowerTier,
} from '@/engine';
import {
  FallbackGlyph,
  PinnedDot,
  sortPinnedFirst,
  sourceTypeLabel,
  toEngineViewportOrigin,
} from './widgetShared';

interface OrbitWidgetProps {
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

function rgbCss([r, g, b]: [number, number, number], a: number): string {
  return `rgba(${Math.round(r * 255)}, ${Math.round(g * 255)}, ${Math.round(b * 255)}, ${a})`;
}

export const OrbitWidget: React.FC<OrbitWidgetProps> = ({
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
  const simRef = useRef<OrbitSimulation | null>(null);
  const governorRef = useRef<PowerGovernor | null>(null);
  const burstUntilRef = useRef<number>(0);
  const itemNodeRefs = useRef<Map<string, HTMLButtonElement>>(new Map());
  const labelRef = useRef<HTMLDivElement | null>(null);
  const pointerInsideRef = useRef<boolean>(false);
  const focalIdRef = useRef<string | null>(null);
  const collapsedRef = useRef<boolean>(Boolean(anchor.compactMode));
  const iconsMountedRef = useRef<boolean>(!anchor.compactMode);

  const [pageIndex, setPageIndex] = useState<number>(0);
  const [focusedItemId, setFocusedItemId] = useState<string | null>(null);
  const [failedIcons, setFailedIcons] = useState<Record<string, boolean>>({});
  const [launchingId, setLaunchingId] = useState<string | null>(null);
  const [isNucleusCollapsed, setIsNucleusCollapsed] = useState<boolean>(Boolean(anchor.compactMode));
  const [iconsMounted, setIconsMounted] = useState<boolean>(!anchor.compactMode);

  const engineOrigin = useMemo(
    () => toEngineViewportOrigin(viewportOrigin),
    [viewportOrigin],
  );

  const palette = THEMES[themeId] ?? THEMES['deep-space'];
  const maxVisible = Math.max(4, anchor.maxVisibleItems ?? 12);
  const sortedItems = useMemo(() => sortPinnedFirst(anchor.items), [anchor.items]);
  const totalPages = Math.max(1, Math.ceil(sortedItems.length / maxVisible));
  const safePageIndex = Math.min(pageIndex, totalPages - 1);

  useEffect(() => {
    if (pageIndex !== safePageIndex) setPageIndex(safePageIndex);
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

  const centerPos = useMemo(() => {
    const pt = anchor.anchorPoints[0];
    if (!pt) return { x: viewportWidth * 0.72, y: viewportHeight * 0.48 };
    return resolveMonitorAnchorCoord(pt, viewportWidth, viewportHeight, engineOrigin);
  }, [anchor.anchorPoints, viewportWidth, viewportHeight, engineOrigin]);

  const pagerPos = useMemo(() => {
    const r = anchor.morphologyConfig.orbitRadiusPx ?? 148;
    const outerMult = items.length > 8 ? 1.48 : 1.0;
    const approxRy = r * outerMult * 0.62;
    return {
      x: Math.max(64, Math.min(viewportWidth - 64, centerPos.x)),
      y: Math.max(24, Math.min(viewportHeight - 24, centerPos.y + approxRy + 32)),
    };
  }, [centerPos, anchor.morphologyConfig.orbitRadiusPx, items.length, viewportWidth, viewportHeight]);

  const emitHitShapes = useCallback(() => {
    if (paused || !anchor.enabled) {
      onHitShapesChange(anchor.id, []);
      return;
    }
    const sim = simRef.current;
    if (!sim) return;

    const hoverPad = Math.ceil(BASE_ICON_SIZE * Math.max(0, anchor.hoverScale - 1) * 0.4 + 14);
    const shapes = sim.computeHitShapes(hoverPad);
    if (!collapsedRef.current && totalPages > 1) {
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
    totalPages,
    pagerPos,
    onHitShapesChange,
  ]);

  useEffect(() => {
    if (!simRef.current) {
      simRef.current = OrbitSimulation.fromPhysicsAnchor(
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
    const snap = simRef.current.step(1 / 60, performance.now());
    const nextCollapsed = Boolean(anchor.compactMode && snap.bloomProgress < 0.25);
    const nextIconsMounted = !anchor.compactMode || snap.bloomProgress >= 0.05;
    collapsedRef.current = nextCollapsed;
    setIsNucleusCollapsed(nextCollapsed);
    iconsMountedRef.current = nextIconsMounted;
    setIconsMounted(nextIconsMounted);
    emitHitShapes();
    governorRef.current?.requestSingleFrame();
  }, [
    visibleAnchor,
    anchor.compactMode,
    viewportWidth,
    viewportHeight,
    reduceMotion,
    engineOrigin,
    emitHitShapes,
  ]);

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

  useEffect(() => {
    return () => {
      onHitShapesChange(anchor.id, []);
    };
  }, [anchor.id, onHitShapesChange]);

  useEffect(() => {
    if (paused || hibernated || !anchor.enabled) return;

    const handlePointerMove = (e: PointerEvent) => {
      pointerInsideRef.current = true;
      simRef.current?.setPointer(e.clientX, e.clientY, performance.now());
      governorRef.current?.setTier('INTERACTIVE_HOVER');
    };

    const handlePointerLeave = () => {
      pointerInsideRef.current = false;
      simRef.current?.clearPointer();
      burstUntilRef.current = Math.max(burstUntilRef.current, performance.now() + 900);
    };

    const handleWheel = (e: WheelEvent) => {
      if (totalPages <= 1 || !pointerInsideRef.current || collapsedRef.current) return;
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
  }, [paused, hibernated, anchor.enabled, totalPages]);

  useEffect(() => {
    if (paused || !anchor.enabled) return;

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
      const { center, rings, icons, hoverActive, timeDilation, bloomProgress, sleeping } = snapshot;

      const nextCollapsed = Boolean(anchor.compactMode && bloomProgress < 0.25);
      if (collapsedRef.current !== nextCollapsed) {
        collapsedRef.current = nextCollapsed;
        setIsNucleusCollapsed(nextCollapsed);
        emitHitShapes();
      }

      const nextIconsMounted = !anchor.compactMode || bloomProgress >= 0.05;
      if (iconsMountedRef.current !== nextIconsMounted) {
        iconsMountedRef.current = nextIconsMounted;
        setIconsMounted(nextIconsMounted);
      }

      ctx.clearRect(0, 0, cssWidth, cssHeight);

      ctx.save();
      ctx.translate(center.x, center.y);

      // 1. Subtle hover relativistic time-dilation halo ring
      const dilationIntensity = Math.max(0, Math.min(1, 1 - timeDilation));
      if (dilationIntensity > 0.04 && rings.length > 0) {
        const outer = rings[rings.length - 1];
        ctx.save();
        ctx.rotate(outer.rollRad);
        ctx.beginPath();
        ctx.ellipse(0, 0, outer.rx + 14, outer.ry + 10, 0, 0, Math.PI * 2);
        ctx.strokeStyle = rgbCss(palette.bhInner, 0.24 * dilationIntensity);
        ctx.lineWidth = 1.5 + dilationIntensity * 1.5;
        ctx.setLineDash([6, 8]);
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.restore();
      }

      // 2. Inclined elliptical orbital tracks
      for (let r = 0; r < rings.length; r++) {
        const ring = rings[r];
        ctx.save();
        ctx.rotate(ring.rollRad);

        // Soft luminous track aura
        ctx.beginPath();
        ctx.ellipse(0, 0, ring.rx, ring.ry, 0, 0, Math.PI * 2);
        ctx.strokeStyle = palette.ropeGlow;
        ctx.globalAlpha = 0.45 + ring.highlight * 0.45;
        ctx.lineWidth = 4.2 + ring.highlight * 2.4;
        ctx.stroke();

        // Crisp hairline orbital path
        ctx.beginPath();
        ctx.ellipse(0, 0, ring.rx, ring.ry, 0, 0, Math.PI * 2);
        ctx.strokeStyle =
          ring.highlight > 0.35 ? palette.ropeHighlight : palette.ropeStroke;
        ctx.globalAlpha = 0.72 + ring.highlight * 0.28;
        ctx.lineWidth = 1.35 + ring.highlight * 0.7;
        ctx.stroke();

        ctx.restore();
      }

      // 3. Central glowing mini-singularity core (echoing the Black Hole!)
      const coreScale = 0.72 + bloomProgress * 0.28;
      const haloR = (30 + dilationIntensity * 9) * coreScale;
      const coreGrad = ctx.createRadialGradient(0, 0, 3 * coreScale, 0, 0, haloR);
      coreGrad.addColorStop(0, palette.isLight ? 'rgba(24,24,27,0.92)' : 'rgba(4,5,10,0.96)');
      coreGrad.addColorStop(0.32, rgbCss(palette.bhPhoton, 0.92));
      coreGrad.addColorStop(0.54, rgbCss(palette.bhInner, 0.56 + dilationIntensity * 0.22));
      coreGrad.addColorStop(0.8, rgbCss(palette.bhOuter, 0.2));
      coreGrad.addColorStop(1, 'rgba(0, 0, 0, 0)');

      ctx.globalAlpha = 1;
      ctx.beginPath();
      ctx.arc(0, 0, haloR, 0, Math.PI * 2);
      ctx.fillStyle = coreGrad;
      ctx.fill();

      // Inner event-horizon void + crisp photon ring
      ctx.beginPath();
      ctx.arc(0, 0, 7.5 * coreScale, 0, Math.PI * 2);
      ctx.fillStyle = palette.isLight ? '#1c1917' : '#030408';
      ctx.fill();

      ctx.beginPath();
      ctx.arc(0, 0, 9.2 * coreScale, 0, Math.PI * 2);
      ctx.strokeStyle = rgbCss(palette.bhPhoton, 0.78);
      ctx.lineWidth = 1.1;
      ctx.stroke();

      ctx.restore();

      // 4. GPU-composited depth-sorted orbiting DOM shortcut nodes
      let focusedIcon: OrbitIconState | null = null;
      for (let i = 0; i < icons.length; i++) {
        const icon = icons[i];
        const el = itemNodeRefs.current.get(icon.id);
        if (!el) continue;

        const hideForCompact = anchor.compactMode && bloomProgress < 0.2;
        const effectiveOpacity = hideForCompact ? 0 : icon.opacity;
        el.style.transform = `translate3d(${icon.x.toFixed(2)}px, ${icon.y.toFixed(2)}px, 0) translate(-50%, -50%) scale(${icon.scale.toFixed(3)})`;
        el.style.opacity = effectiveOpacity.toFixed(3);
        el.style.zIndex = String(icon.zIndex);
        el.style.pointerEvents = effectiveOpacity > 0.25 ? 'auto' : 'none';

        if (icon.isFocused && effectiveOpacity > 0.3) {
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
    anchor.compactMode,
    viewportWidth,
    viewportHeight,
    interactiveFps,
    reduceMotion,
    palette,
    emitHitShapes,
  ]);

  const handleIconClick = useCallback(
    (item: AnchorItem) => {
      burstUntilRef.current = performance.now() + 1400;
      if (!hibernated) {
        governorRef.current?.setTier('INTERACTIVE_HOVER');
      }
      simRef.current?.pulse(1.25);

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

      {iconsMounted &&
        items.map((item, idx) => {
          const iconSrc = item.iconCacheKey ? iconUrlForKey(item.iconCacheKey) : '';
          const showFallback = !iconSrc || failedIcons[item.id];
          const isFocused = focusedItemId === item.id;
          const isLaunching = launchingId === item.id;
          const liveIcon = simRef.current?.getSnapshot().icons[idx];
          const initialTransform = liveIcon
            ? `translate3d(${liveIcon.x.toFixed(2)}px, ${liveIcon.y.toFixed(2)}px, 0) translate(-50%, -50%) scale(${liveIcon.scale.toFixed(3)})`
            : `translate3d(${centerPos.x.toFixed(2)}px, ${centerPos.y.toFixed(2)}px, 0) translate(-50%, -50%) scale(0.46)`;
          const initialOpacity =
            liveIcon && !(anchor.compactMode && (simRef.current?.getSnapshot().bloomProgress ?? 0) < 0.2)
              ? liveIcon.opacity
              : 0;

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
              onClick={() => handleIconClick(item)}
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
                transform: initialTransform,
                opacity: initialOpacity,
                zIndex: liveIcon ? liveIcon.zIndex : 20,
                borderRadius: '50%',
                border: '1px solid',
                borderColor: isFocused
                  ? 'var(--border-active)'
                  : palette.isLight
                    ? 'rgba(24, 24, 27, 0.16)'
                    : 'rgba(255, 255, 255, 0.16)',
                background: isFocused
                  ? 'var(--bg-glass-elevated)'
                  : palette.isLight
                    ? 'rgba(252, 250, 247, 0.8)'
                    : 'rgba(13, 17, 29, 0.66)',
                boxShadow: isFocused
                  ? `inset 0 1px 0 0 var(--border-rim-top), 0 10px 26px -4px rgba(0, 0, 0, 0.56), 0 0 20px ${palette.ropeGlow}`
                  : 'inset 0 1px 0 0 var(--border-rim-top), 0 6px 16px -4px rgba(0, 0, 0, 0.44)',
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'center',
                padding: 7,
                cursor: 'pointer',
                pointerEvents: initialOpacity > 0.25 ? 'auto' : 'none',
                willChange: 'transform, opacity',
                filter: isLaunching ? 'brightness(1.22)' : 'none',
                transition: 'border-color 140ms ease, background 140ms ease, box-shadow 140ms ease',
              }}
            >
              {item.pinned && <PinnedDot />}
              {showFallback ? (
                <FallbackGlyph sourceType={item.sourceType} size={20} />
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
                    width: 28,
                    height: 28,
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

      {/* Compact-Mode Nucleus Badge when collapsed */}
      {isNucleusCollapsed && (
        <div
          className="orbit-pill orbit-animate-in"
          onPointerEnter={(e) => {
            pointerInsideRef.current = true;
            simRef.current?.setPointer(e.clientX, e.clientY, performance.now());
            governorRef.current?.setTier('INTERACTIVE_HOVER');
          }}
          style={{
            position: 'fixed',
            left: centerPos.x,
            top: centerPos.y + 34,
            transform: 'translate(-50%, -50%)',
            padding: '4px 10px',
            display: 'inline-flex',
            alignItems: 'center',
            gap: 5,
            pointerEvents: 'auto',
            cursor: 'pointer',
            zIndex: 25,
            borderColor: 'var(--border-active)',
            backdropFilter: 'blur(16px)',
            WebkitBackdropFilter: 'blur(16px)',
          }}
        >
          <Orbit size={12} style={{ color: 'var(--accent-primary)' }} />
          <span style={{ fontSize: 11, fontWeight: 600 }}>{anchor.name}</span>
          <span
            className="font-mono-tabular"
            style={{ fontSize: 10.5, color: 'var(--accent-primary)' }}
          >
            {anchor.items.length}
          </span>
        </div>
      )}

      {/* Pagination Pill */}
      {!isNucleusCollapsed && totalPages > 1 && (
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
            aria-label="上一组星轨快捷方式"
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
            aria-label="下一组星轨快捷方式"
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
          zIndex: 65,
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
