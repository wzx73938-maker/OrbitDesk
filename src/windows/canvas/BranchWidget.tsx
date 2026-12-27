import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ChevronLeft, ChevronRight, GitBranch } from 'lucide-react';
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
  BranchSimulation,
  observePhysicalCanvasSize,
  PowerGovernor,
  resolveMonitorAnchorCoord,
  type BranchIconState,
  type PowerTier,
} from '@/engine';
import {
  FallbackGlyph,
  PinnedDot,
  sortPinnedFirst,
  sourceTypeLabel,
  toEngineViewportOrigin,
} from './widgetShared';

interface BranchWidgetProps {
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

function branchColorsForTheme(themeId: ThemeId) {
  switch (themeId) {
    case 'zen-paper':
      return {
        bark: 'rgba(36, 36, 40, 0.78)',
        vein: 'rgba(185, 74, 62, 0.85)',
        glow: 'rgba(185, 74, 62, 0.24)',
        node: '#b94a3e',
      };
    case 'biolum-canopy':
      return {
        bark: 'rgba(20, 184, 166, 0.65)',
        vein: 'rgba(163, 230, 53, 0.94)',
        glow: 'rgba(45, 212, 191, 0.36)',
        node: '#a3e635',
      };
    case 'cyber-aurora':
      return {
        bark: 'rgba(167, 139, 250, 0.64)',
        vein: 'rgba(56, 189, 248, 0.94)',
        glow: 'rgba(232, 121, 249, 0.38)',
        node: '#38bdf8',
      };
    case 'deep-space':
    default:
      return {
        bark: 'rgba(218, 178, 114, 0.56)',
        vein: 'rgba(245, 166, 35, 0.92)',
        glow: 'rgba(245, 166, 35, 0.34)',
        node: '#f5a623',
      };
  }
}

export const BranchWidget: React.FC<BranchWidgetProps> = ({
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
  const simRef = useRef<BranchSimulation | null>(null);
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
  const [isBudCollapsed, setIsBudCollapsed] = useState<boolean>(Boolean(anchor.compactMode));
  const [iconsMounted, setIconsMounted] = useState<boolean>(!anchor.compactMode);

  const engineOrigin = useMemo(
    () => toEngineViewportOrigin(viewportOrigin),
    [viewportOrigin],
  );

  const palette = THEMES[themeId] ?? THEMES['deep-space'];
  const branchColors = useMemo(() => branchColorsForTheme(themeId), [themeId]);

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

  const rootPos = useMemo(() => {
    const pt = anchor.anchorPoints[0];
    if (!pt) return { x: 24, y: viewportHeight * 0.35 };
    return resolveMonitorAnchorCoord(pt, viewportWidth, viewportHeight, engineOrigin);
  }, [anchor.anchorPoints, viewportWidth, viewportHeight, engineOrigin]);

  const budBadgePos = useMemo(() => {
    const onRight = rootPos.x > viewportWidth * 0.5;
    return {
      x: Math.max(66, Math.min(viewportWidth - 66, rootPos.x + (onRight ? -46 : 46))),
      y: Math.max(24, Math.min(viewportHeight - 24, rootPos.y)),
    };
  }, [rootPos, viewportWidth, viewportHeight]);

  const pagerPos = useMemo(() => {
    const onRight = rootPos.x > viewportWidth * 0.5;
    return {
      x: Math.max(60, Math.min(viewportWidth - 60, rootPos.x + (onRight ? -62 : 62))),
      y: Math.max(22, Math.min(viewportHeight - 22, rootPos.y + 38)),
    };
  }, [rootPos, viewportWidth, viewportHeight]);

  const emitHitShapes = useCallback(() => {
    if (paused || !anchor.enabled) {
      onHitShapesChange(anchor.id, []);
      return;
    }
    const sim = simRef.current;
    if (!sim) return;

    const hoverPad = Math.ceil(BASE_ICON_SIZE * Math.max(0, anchor.hoverScale - 1) * 0.4 + 14);
    const shapes = sim.computeHitShapes(hoverPad);
    if (anchor.compactMode && collapsedRef.current) {
      shapes.push({
        kind: 'rect',
        x: Math.round(budBadgePos.x - 64),
        y: Math.round(budBadgePos.y - 22),
        width: 128,
        height: 44,
      });
    } else if (totalPages > 1) {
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
    anchor.compactMode,
    paused,
    budBadgePos,
    totalPages,
    pagerPos,
    onHitShapesChange,
  ]);

  useEffect(() => {
    if (!simRef.current) {
      simRef.current = BranchSimulation.fromPhysicsAnchor(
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
    setIsBudCollapsed(nextCollapsed);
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
      burstUntilRef.current = Math.max(burstUntilRef.current, performance.now() + 950);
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
      const { root, segments, icons, hoverActive, bloomProgress, sleeping } = snapshot;

      const nextCollapsed = Boolean(anchor.compactMode && bloomProgress < 0.25);
      if (collapsedRef.current !== nextCollapsed) {
        collapsedRef.current = nextCollapsed;
        setIsBudCollapsed(nextCollapsed);
        emitHitShapes();
      }

      const nextIconsMounted = !anchor.compactMode || bloomProgress >= 0.05;
      if (iconsMountedRef.current !== nextIconsMounted) {
        iconsMountedRef.current = nextIconsMounted;
        setIconsMounted(nextIconsMounted);
      }

      ctx.clearRect(0, 0, cssWidth, cssHeight);

      // 1. Render organic tapered Bézier trunk & sub-twigs with glowing vein highlight
      ctx.save();
      ctx.lineCap = 'round';
      ctx.lineJoin = 'round';

      for (let i = 0; i < segments.length; i++) {
        const seg = segments[i];
        const avgThick = (seg.thicknessStart + seg.thicknessEnd) * 0.5;
        const cp1x = seg.x0 + (seg.cx - seg.x0) * 0.72;
        const cp1y = seg.y0 + (seg.cy - seg.y0) * 0.72;
        const cp2x = seg.x1 + (seg.cx - seg.x1) * 0.72;
        const cp2y = seg.y1 + (seg.cy - seg.y1) * 0.72;

        // Outer ambient bioluminescent/golden glow
        ctx.beginPath();
        ctx.moveTo(seg.x0, seg.y0);
        ctx.bezierCurveTo(cp1x, cp1y, cp2x, cp2y, seg.x1, seg.y1);
        ctx.strokeStyle = branchColors.glow;
        ctx.lineWidth = avgThick + 4.5 + seg.highlight * 3.5;
        ctx.stroke();

        // Tapered bark stroke (split into 2 tapered passes for smooth root->tip attenuation)
        const midX = 0.25 * seg.x0 + 0.5 * seg.cx + 0.25 * seg.x1;
        const midY = 0.25 * seg.y0 + 0.5 * seg.cy + 0.25 * seg.y1;

        ctx.beginPath();
        ctx.moveTo(seg.x0, seg.y0);
        ctx.quadraticCurveTo(
          (seg.x0 + seg.cx) * 0.5,
          (seg.y0 + seg.cy) * 0.5,
          midX,
          midY,
        );
        ctx.strokeStyle = branchColors.bark;
        ctx.lineWidth = seg.thicknessStart;
        ctx.stroke();

        ctx.beginPath();
        ctx.moveTo(midX, midY);
        ctx.quadraticCurveTo(
          (seg.cx + seg.x1) * 0.5,
          (seg.cy + seg.y1) * 0.5,
          seg.x1,
          seg.y1,
        );
        ctx.strokeStyle = branchColors.bark;
        ctx.lineWidth = Math.max(1.2, seg.thicknessEnd);
        ctx.stroke();

        // Glowing inner vascular vein
        ctx.beginPath();
        ctx.moveTo(seg.x0, seg.y0);
        ctx.bezierCurveTo(cp1x, cp1y, cp2x, cp2y, seg.x1, seg.y1);
        ctx.strokeStyle = branchColors.vein;
        ctx.globalAlpha = seg.depth === 0 ? 0.55 + seg.highlight * 0.4 : 0.35 + seg.highlight * 0.6;
        ctx.lineWidth = Math.max(0.9, avgThick * 0.32 + seg.highlight * 0.6);
        ctx.stroke();
        ctx.globalAlpha = 1;
      }

      // Delicate leaf petiole tethers connecting twig tips to icon nodes
      if (bloomProgress > 0.12) {
        for (let i = 0; i < icons.length; i++) {
          const ic = icons[i];
          if (ic.opacity <= 0.04) continue;
          ctx.beginPath();
          ctx.moveTo(ic.attachX, ic.attachY);
          ctx.lineTo(ic.x, ic.y);
          ctx.strokeStyle = ic.hoverWeight > 0.3 ? branchColors.vein : branchColors.bark;
          ctx.globalAlpha = ic.opacity * 0.85;
          ctx.lineWidth = 1.25 + ic.hoverWeight * 0.45;
          ctx.stroke();

          ctx.beginPath();
          ctx.arc(ic.attachX, ic.attachY, 2.2 + ic.hoverWeight * 1.1, 0, Math.PI * 2);
          ctx.fillStyle = branchColors.vein;
          ctx.fill();
          ctx.globalAlpha = 1;
        }
      }

      // Root glowing anchor node
      const rootGlow = ctx.createRadialGradient(root.x, root.y, 1, root.x, root.y, 16);
      rootGlow.addColorStop(0, branchColors.vein);
      rootGlow.addColorStop(1, 'rgba(0, 0, 0, 0)');
      ctx.beginPath();
      ctx.arc(root.x, root.y, 16, 0, Math.PI * 2);
      ctx.fillStyle = rootGlow;
      ctx.fill();

      ctx.beginPath();
      ctx.arc(root.x, root.y, 4.5, 0, Math.PI * 2);
      ctx.fillStyle = branchColors.node;
      ctx.fill();
      ctx.restore();

      // 2. Apply GPU-composited DOM transforms to leaf/lantern shortcut nodes
      let focusedIcon: BranchIconState | null = null;
      for (let i = 0; i < icons.length; i++) {
        const icon = icons[i];
        const el = itemNodeRefs.current.get(icon.id);
        if (!el) continue;

        el.style.transform = `translate3d(${icon.x.toFixed(2)}px, ${icon.y.toFixed(2)}px, 0) translate(-50%, -50%) scale(${icon.scale.toFixed(3)}) rotate(${icon.rotationRad.toFixed(4)}rad)`;
        el.style.opacity = icon.opacity.toFixed(3);
        el.style.pointerEvents = icon.opacity > 0.25 ? 'auto' : 'none';
        el.style.zIndex = icon.isFocused ? '22' : '11';

        if (icon.isFocused && icon.opacity > 0.3) {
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
    branchColors,
    emitHitShapes,
  ]);

  const handleIconClick = useCallback(
    (item: AnchorItem, index: number) => {
      burstUntilRef.current = performance.now() + 1400;
      if (!hibernated) {
        governorRef.current?.setTier('INTERACTIVE_HOVER');
      }
      const snap = simRef.current?.getSnapshot();
      const ic = snap?.icons[index];
      if (ic) {
        simRef.current?.brush(ic.x, ic.y, 180, 560);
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
            ? `translate3d(${liveIcon.x.toFixed(2)}px, ${liveIcon.y.toFixed(2)}px, 0) translate(-50%, -50%) scale(${liveIcon.scale.toFixed(3)}) rotate(${liveIcon.rotationRad.toFixed(4)}rad)`
            : `translate3d(${rootPos.x.toFixed(2)}px, ${rootPos.y.toFixed(2)}px, 0) translate(-50%, -50%) scale(0.4)`;
          const initialOpacity = liveIcon ? liveIcon.opacity : 0;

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
                transform: initialTransform,
                opacity: initialOpacity,
                borderRadius: '14px 14px 14px 6px',
                border: '1px solid',
                borderColor: isFocused
                  ? 'var(--border-active)'
                  : palette.isLight
                    ? 'rgba(24, 24, 27, 0.14)'
                    : 'rgba(255, 255, 255, 0.14)',
                background: isFocused
                  ? 'var(--bg-glass-elevated)'
                  : palette.isLight
                    ? 'rgba(252, 250, 247, 0.78)'
                    : 'rgba(13, 17, 29, 0.62)',
                boxShadow: isFocused
                  ? `inset 0 1px 0 0 var(--border-rim-top), 0 10px 26px -4px rgba(0, 0, 0, 0.56), 0 0 18px ${branchColors.glow}`
                  : 'inset 0 1px 0 0 var(--border-rim-top), 0 6px 16px -4px rgba(0, 0, 0, 0.44)',
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'center',
                padding: 7,
                cursor: 'pointer',
                pointerEvents: initialOpacity > 0.25 ? 'auto' : 'none',
                willChange: 'transform, opacity',
                filter: isLaunching ? 'brightness(1.2)' : 'none',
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
                    width: 31,
                    height: 31,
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

      {/* Compact-Mode Canopy Bud Badge when collapsed */}
      {isBudCollapsed && (
        <div
          className="orbit-pill orbit-animate-in"
          onPointerEnter={(e) => {
            pointerInsideRef.current = true;
            simRef.current?.setPointer(e.clientX, e.clientY, performance.now());
            governorRef.current?.setTier('INTERACTIVE_HOVER');
          }}
          style={{
            position: 'fixed',
            left: budBadgePos.x,
            top: budBadgePos.y,
            transform: 'translate(-50%, -50%)',
            padding: '5px 11px',
            display: 'inline-flex',
            alignItems: 'center',
            gap: 6,
            pointerEvents: 'auto',
            cursor: 'pointer',
            zIndex: 25,
            borderColor: 'var(--border-active)',
            backdropFilter: 'blur(16px)',
            WebkitBackdropFilter: 'blur(16px)',
          }}
        >
          <GitBranch size={12.5} style={{ color: 'var(--accent-primary)' }} />
          <span style={{ fontSize: 11.5, fontWeight: 600 }}>{anchor.name}</span>
          <span
            className="font-mono-tabular"
            style={{ fontSize: 10.5, color: 'var(--accent-primary)' }}
          >
            {anchor.items.length}
          </span>
        </div>
      )}

      {/* Pagination Pill when expanded and items > maxVisibleItems */}
      {!isBudCollapsed && totalPages > 1 && (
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
            aria-label="上一组树枝快捷方式"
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
            aria-label="下一组树枝快捷方式"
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
