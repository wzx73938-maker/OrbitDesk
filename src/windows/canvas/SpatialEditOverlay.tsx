import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Check,
  Copy,
  GitBranch,
  Magnet,
  Minimize2,
  Orbit,
  Plus,
  Redo2,
  Sparkles,
  Trash2,
  Undo2,
  Waves,
} from 'lucide-react';
import { useOrbitStore } from '@/store/useOrbitStore';
import type {
  AnchorMorphology,
  CanvasViewportOrigin,
  OrbitDeskConfig,
  PhysicsAnchor,
  SnapEdge,
  ThemeId,
} from '@/shared/schema';
import { THEMES } from '@/shared/themes';
import { resolveMonitorAnchorCoord } from '@/engine';
import { toEngineViewportOrigin } from './widgetShared';

interface SpatialEditOverlayProps {
  config: OrbitDeskConfig;
  themeId: ThemeId;
  viewportWidth: number;
  viewportHeight: number;
  viewportOrigin?: CanvasViewportOrigin;
}

type DragTarget =
  | { kind: 'pin'; anchorId: string; pointIndex: number }
  | { kind: 'branch-tip'; anchorId: string }
  | { kind: 'orbit-radius'; anchorId: string };

interface ActiveSnapGuides {
  vertical: number[]; // CSS px X coordinates in current viewport
  horizontal: number[]; // CSS px Y coordinates in current viewport
}

const SNAP_THRESHOLD_PX = 16;
const SNAP_RATIOS = [0, 1 / 3, 0.5, 2 / 3, 1] as const;
const MAX_HISTORY = 20;

function cloneConfig(cfg: OrbitDeskConfig): OrbitDeskConfig {
  return JSON.parse(JSON.stringify(cfg)) as OrbitDeskConfig;
}

function clamp(v: number, min: number, max: number): number {
  return v < min ? min : v > max ? max : v;
}

function convertMorphologyQuick(
  anchor: PhysicsAnchor,
  nextMorph: AnchorMorphology,
): PhysicsAnchor {
  if (anchor.morphology === nextMorph) return anchor;
  const mon = anchor.monitorId || anchor.anchorPoints[0]?.monitorId || 'primary';
  const pt0 = anchor.anchorPoints[0] ?? {
    monitorId: mon,
    xRatio: 0.5,
    yRatio: 0.35,
    offsetX: 0,
    offsetY: 0,
    snapEdge: 'none' as SnapEdge,
  };

  if (nextMorph === 'rope') {
    const y = clamp(pt0.yRatio, 0.04, 0.55);
    return {
      ...anchor,
      morphology: 'rope',
      hoverStyle: 'fisheye',
      anchorPoints:
        anchor.anchorPoints.length >= 2
          ? anchor.anchorPoints
          : [
              { monitorId: mon, xRatio: 0.14, yRatio: y, offsetX: 0, offsetY: 0, snapEdge: 'none' },
              { monitorId: mon, xRatio: 0.86, yRatio: y, offsetX: 0, offsetY: 0, snapEdge: 'none' },
            ],
      morphologyConfig: { ...anchor.morphologyConfig, ropeSag: anchor.morphologyConfig.ropeSag ?? 0.22 },
    };
  }

  if (nextMorph === 'branch') {
    const onLeft = pt0.xRatio <= 0.5;
    return {
      ...anchor,
      morphology: 'branch',
      hoverStyle: 'fan',
      anchorPoints: [
        {
          monitorId: mon,
          xRatio: onLeft ? 0.0 : 1.0,
          yRatio: clamp(pt0.yRatio, 0.14, 0.82),
          offsetX: 0,
          offsetY: 0,
          snapEdge: onLeft ? 'left' : 'right',
        },
      ],
      morphologyConfig: {
        ...anchor.morphologyConfig,
        branchAngleDeg: onLeft ? -14 : -166,
        branchSpreadDeg: anchor.morphologyConfig.branchSpreadDeg ?? 58,
        branchLengthPx: anchor.morphologyConfig.branchLengthPx ?? 300,
      },
    };
  }

  return {
    ...anchor,
    morphology: 'orbit',
    hoverStyle: 'fisheye',
    anchorPoints: [
      {
        monitorId: mon,
        xRatio: clamp(pt0.xRatio || 0.72, 0.18, 0.82),
        yRatio: clamp(pt0.yRatio || 0.48, 0.2, 0.8),
        offsetX: 0,
        offsetY: 0,
        snapEdge: 'none',
      },
    ],
    morphologyConfig: {
      ...anchor.morphologyConfig,
      orbitRadiusPx: anchor.morphologyConfig.orbitRadiusPx ?? 148,
      orbitAutoRotateSpeed: anchor.morphologyConfig.orbitAutoRotateSpeed ?? 0.28,
    },
  };
}

export const SpatialEditOverlay: React.FC<SpatialEditOverlayProps> = ({
  config,
  themeId,
  viewportWidth,
  viewportHeight,
  viewportOrigin,
}) => {
  const {
    classifying,
    setEditMode,
    autoClassifyDesktop,
    updateConfigLocal,
    updateConfig,
    addAnchor,
    removeAnchor,
    duplicateAnchor,
  } = useOrbitStore();

  const [selectedAnchorId, setSelectedAnchorId] = useState<string | null>(
    () => config.anchors.find((a) => a.enabled)?.id ?? config.anchors[0]?.id ?? null,
  );
  const [snapEnabled, setSnapEnabled] = useState<boolean>(true);
  const [dragTarget, setDragTarget] = useState<DragTarget | null>(null);
  const [guides, setGuides] = useState<ActiveSnapGuides>({ vertical: [], horizontal: [] });
  const [undoStack, setUndoStack] = useState<OrbitDeskConfig[]>([]);
  const [redoStack, setRedoStack] = useState<OrbitDeskConfig[]>([]);

  const configRef = useRef<OrbitDeskConfig>(config);
  configRef.current = config;

  const dragSnapshotPushedRef = useRef<boolean>(false);
  const preDragConfigRef = useRef<OrbitDeskConfig | null>(null);

  const engineOrigin = useMemo(
    () => toEngineViewportOrigin(viewportOrigin),
    [viewportOrigin],
  );
  const refWidth = engineOrigin ? engineOrigin.monitorWidth : viewportWidth;
  const refHeight = engineOrigin ? engineOrigin.monitorHeight : viewportHeight;
  const originX = engineOrigin ? engineOrigin.x : 0;
  const originY = engineOrigin ? engineOrigin.y : 0;

  const palette = THEMES[themeId] ?? THEMES['deep-space'];

  // Keep selectedAnchorId valid
  useEffect(() => {
    if (selectedAnchorId && config.anchors.some((a) => a.id === selectedAnchorId)) return;
    setSelectedAnchorId(
      config.anchors.find((a) => a.enabled)?.id ?? config.anchors[0]?.id ?? null,
    );
  }, [config.anchors, selectedAnchorId]);

  const pushUndoSnapshot = useCallback((snapshot: OrbitDeskConfig) => {
    setUndoStack((prev) => [...prev.slice(-(MAX_HISTORY - 1)), cloneConfig(snapshot)]);
    setRedoStack([]);
  }, []);

  const handleUndo = useCallback(() => {
    setUndoStack((prev) => {
      if (prev.length === 0) return prev;
      const target = prev[prev.length - 1];
      setRedoStack((r) => [...r.slice(-(MAX_HISTORY - 1)), cloneConfig(configRef.current)]);
      void updateConfig(target);
      return prev.slice(0, -1);
    });
  }, [updateConfig]);

  const handleRedo = useCallback(() => {
    setRedoStack((prev) => {
      if (prev.length === 0) return prev;
      const target = prev[prev.length - 1];
      setUndoStack((u) => [...u.slice(-(MAX_HISTORY - 1)), cloneConfig(configRef.current)]);
      void updateConfig(target);
      return prev.slice(0, -1);
    });
  }, [updateConfig]);

  // Keyboard shortcuts: Ctrl+Z undo, Ctrl+Y / Ctrl+Shift+Z redo
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'z') {
        e.preventDefault();
        if (e.shiftKey) handleRedo();
        else handleUndo();
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'y') {
        e.preventDefault();
        handleRedo();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [handleUndo, handleRedo]);

  // Pointer drag loop for pins, branch direction/length handle, and orbit radius handle
  useEffect(() => {
    if (!dragTarget) return;

    const onPointerMove = (e: PointerEvent) => {
      const cfg = configRef.current;
      const anchor = cfg.anchors.find((a) => a.id === dragTarget.anchorId);
      if (!anchor) return;

      if (!dragSnapshotPushedRef.current && preDragConfigRef.current) {
        dragSnapshotPushedRef.current = true;
        pushUndoSnapshot(preDragConfigRef.current);
      }

      const useSnap = snapEnabled && !e.altKey;
      const monitorX = e.clientX + originX;
      const monitorY = e.clientY + originY;

      if (dragTarget.kind === 'pin') {
        const allowEdgeZero = anchor.morphology === 'branch' || anchor.morphology === 'rope';
        const minR = allowEdgeZero ? 0.0 : 0.02;
        const maxR = allowEdgeZero ? 1.0 : 0.98;

        let xRatio = clamp(monitorX / Math.max(1, refWidth), 0.02, 0.98);
        let yRatio = clamp(monitorY / Math.max(1, refHeight), 0.02, 0.98);
        let snapEdge: SnapEdge = 'none';
        const vGuides: number[] = [];
        const hGuides: number[] = [];

        if (useSnap) {
          let snappedXRatio: number | null = null;
          let snappedYRatio: number | null = null;

          for (const sr of SNAP_RATIOS) {
            const gx = sr * refWidth;
            if (Math.abs(monitorX - gx) <= SNAP_THRESHOLD_PX) {
              snappedXRatio = clamp(sr, minR, maxR);
              vGuides.push(gx - originX);
              break;
            }
          }
          for (const sr of SNAP_RATIOS) {
            const gy = sr * refHeight;
            if (Math.abs(monitorY - gy) <= SNAP_THRESHOLD_PX) {
              snappedYRatio = clamp(sr, minR, maxR);
              hGuides.push(gy - originY);
              break;
            }
          }

          if (snappedXRatio !== null) xRatio = snappedXRatio;
          if (snappedYRatio !== null) yRatio = snappedYRatio;

          if (allowEdgeZero) {
            const atLeft = xRatio <= 0.001;
            const atRight = xRatio >= 0.999;
            const atTop = yRatio <= 0.001;
            const atBottom = yRatio >= 0.999;
            if (atTop && atLeft) snapEdge = 'top-left';
            else if (atTop && atRight) snapEdge = 'top-right';
            else if (atBottom && atLeft) snapEdge = 'bottom-left';
            else if (atBottom && atRight) snapEdge = 'bottom-right';
            else if (atTop) snapEdge = 'top';
            else if (atBottom) snapEdge = 'bottom';
            else if (atLeft) snapEdge = 'left';
            else if (atRight) snapEdge = 'right';
          }
        }

        setGuides({ vertical: vGuides, horizontal: hGuides });

        const nextAnchors = cfg.anchors.map((a) => {
          if (a.id !== anchor.id) return a;
          const nextPts = a.anchorPoints.map((pt, idx) =>
            idx === dragTarget.pointIndex
              ? {
                  ...pt,
                  xRatio,
                  yRatio,
                  offsetX: 0,
                  offsetY: 0,
                  snapEdge,
                }
              : pt,
          );
          return { ...a, anchorPoints: nextPts };
        });

        updateConfigLocal({ ...cfg, anchors: nextAnchors });
      } else if (dragTarget.kind === 'branch-tip') {
        const rootCoord = anchor.anchorPoints[0];
        if (!rootCoord) return;
        const rootPx = resolveMonitorAnchorCoord(
          rootCoord,
          viewportWidth,
          viewportHeight,
          engineOrigin,
        );
        const dx = e.clientX - rootPx.x;
        const dy = e.clientY - rootPx.y;
        const rawLen = Math.hypot(dx, dy);
        let angleDeg = (Math.atan2(dy, dx) * 180) / Math.PI;
        if (useSnap) {
          // Snap angle cleanly to 15-degree increments
          angleDeg = Math.round(angleDeg / 15) * 15;
        }
        const branchLengthPx = Math.round(clamp(rawLen, 140, 520));
        setGuides({ vertical: [], horizontal: [] });

        const nextAnchors = cfg.anchors.map((a) =>
          a.id === anchor.id
            ? {
                ...a,
                morphologyConfig: {
                  ...a.morphologyConfig,
                  branchAngleDeg: Math.round(angleDeg),
                  branchLengthPx,
                },
              }
            : a,
        );
        updateConfigLocal({ ...cfg, anchors: nextAnchors });
      } else if (dragTarget.kind === 'orbit-radius') {
        const centerCoord = anchor.anchorPoints[0];
        if (!centerCoord) return;
        const centerPx = resolveMonitorAnchorCoord(
          centerCoord,
          viewportWidth,
          viewportHeight,
          engineOrigin,
        );
        let nextRadius = clamp(Math.hypot(e.clientX - centerPx.x, e.clientY - centerPx.y), 80, 260);
        if (useSnap) {
          nextRadius = Math.round(nextRadius / 10) * 10;
        }
        setGuides({ vertical: [], horizontal: [] });

        const nextAnchors = cfg.anchors.map((a) =>
          a.id === anchor.id
            ? {
                ...a,
                morphologyConfig: {
                  ...a.morphologyConfig,
                  orbitRadiusPx: Math.round(nextRadius),
                },
              }
            : a,
        );
        updateConfigLocal({ ...cfg, anchors: nextAnchors });
      }
    };

    const onPointerUp = () => {
      setDragTarget(null);
      setGuides({ vertical: [], horizontal: [] });
      if (dragSnapshotPushedRef.current) {
        void updateConfig(configRef.current);
      }
      dragSnapshotPushedRef.current = false;
      preDragConfigRef.current = null;
    };

    window.addEventListener('pointermove', onPointerMove);
    window.addEventListener('pointerup', onPointerUp);
    window.addEventListener('pointercancel', onPointerUp);
    return () => {
      window.removeEventListener('pointermove', onPointerMove);
      window.removeEventListener('pointerup', onPointerUp);
      window.removeEventListener('pointercancel', onPointerUp);
    };
  }, [
    dragTarget,
    snapEnabled,
    originX,
    originY,
    refWidth,
    refHeight,
    viewportWidth,
    viewportHeight,
    engineOrigin,
    pushUndoSnapshot,
    updateConfigLocal,
    updateConfig,
  ]);

  const beginDrag = (target: DragTarget, e: React.PointerEvent) => {
    e.preventDefault();
    e.stopPropagation();
    setSelectedAnchorId(target.anchorId);
    preDragConfigRef.current = cloneConfig(configRef.current);
    dragSnapshotPushedRef.current = false;
    setDragTarget(target);
  };

  const handleAddAnchorWithHistory = async (morphology: AnchorMorphology) => {
    pushUndoSnapshot(configRef.current);
    const id = await addAnchor(morphology);
    if (id) setSelectedAnchorId(id);
  };

  const handleAutoClassifyWithHistory = async () => {
    pushUndoSnapshot(configRef.current);
    await autoClassifyDesktop();
  };

  const handleSwitchMorphology = (anchorId: string, nextMorph: AnchorMorphology) => {
    pushUndoSnapshot(configRef.current);
    const nextConfig: OrbitDeskConfig = {
      ...configRef.current,
      anchors: configRef.current.anchors.map((a) =>
        a.id === anchorId ? convertMorphologyQuick(a, nextMorph) : a,
      ),
    };
    void updateConfig(nextConfig);
  };

  const handleToggleCompact = (anchorId: string) => {
    pushUndoSnapshot(configRef.current);
    const nextConfig: OrbitDeskConfig = {
      ...configRef.current,
      anchors: configRef.current.anchors.map((a) =>
        a.id === anchorId ? { ...a, compactMode: !a.compactMode } : a,
      ),
    };
    void updateConfig(nextConfig);
  };

  const handleDuplicate = async (anchorId: string) => {
    pushUndoSnapshot(configRef.current);
    const id = await duplicateAnchor(anchorId);
    if (id) setSelectedAnchorId(id);
  };

  const handleRemove = async (anchorId: string) => {
    pushUndoSnapshot(configRef.current);
    await removeAnchor(anchorId);
  };

  const selectedAnchor = useMemo(
    () => config.anchors.find((a) => a.id === selectedAnchorId) ?? null,
    [config.anchors, selectedAnchorId],
  );

  // Position floating selection pill neatly near the selected anchor
  const selectionPillPos = useMemo(() => {
    if (!selectedAnchor || selectedAnchor.anchorPoints.length === 0) return null;
    const pts = selectedAnchor.anchorPoints.map((pt) =>
      resolveMonitorAnchorCoord(pt, viewportWidth, viewportHeight, engineOrigin),
    );
    const avgX = pts.reduce((s, p) => s + p.x, 0) / pts.length;
    const minY = Math.min(...pts.map((p) => p.y));
    const maxY = Math.max(...pts.map((p) => p.y));

    const yCandidate = minY > 120 ? minY - 46 : maxY + 52;
    return {
      x: clamp(avgX, 210, Math.max(210, viewportWidth - 210)),
      y: clamp(yCandidate, 82, Math.max(82, viewportHeight - 48)),
    };
  }, [selectedAnchor, viewportWidth, viewportHeight, engineOrigin]);

  return (
    <div
      style={{
        position: 'fixed',
        inset: 0,
        zIndex: 70,
        pointerEvents: 'auto',
        background: 'rgba(6, 9, 16, 0.14)',
      }}
      onContextMenu={(e) => e.preventDefault()}
    >
      {/* Subtle 2px Themed Edge Glow Frame */}
      <div
        aria-hidden
        style={{
          position: 'fixed',
          inset: 0,
          pointerEvents: 'none',
          border: `2px solid ${palette.bhAccentHex}`,
          boxShadow: `inset 0 0 28px ${palette.ropeGlow}`,
          opacity: 0.82,
        }}
      />

      {/* SVG Layer: Magnetic Snap Guides + Anchor Vector Overlays */}
      <svg
        width={viewportWidth}
        height={viewportHeight}
        style={{ position: 'fixed', inset: 0, pointerEvents: 'none' }}
      >
        {/* Dynamic 1px Dashed Magnetic Snap Guides */}
        {guides.vertical.map((vx, i) => (
          <line
            key={`v-${i}`}
            x1={vx}
            y1={0}
            x2={vx}
            y2={viewportHeight}
            stroke={palette.bhAccentHex}
            strokeWidth={1}
            strokeDasharray="5 5"
            opacity={0.9}
          />
        ))}
        {guides.horizontal.map((hy, i) => (
          <line
            key={`h-${i}`}
            x1={0}
            y1={hy}
            x2={viewportWidth}
            y2={hy}
            stroke={palette.bhAccentHex}
            strokeWidth={1}
            strokeDasharray="5 5"
            opacity={0.9}
          />
        ))}

        {/* Per-Anchor Vector Guides */}
        {config.anchors
          .filter((a) => a.enabled)
          .map((anchor) => {
            const isSel = anchor.id === selectedAnchorId;
            const strokeColor = isSel ? palette.bhAccentHex : palette.ropeStroke;
            const pts = anchor.anchorPoints.map((pt) =>
              resolveMonitorAnchorCoord(pt, viewportWidth, viewportHeight, engineOrigin),
            );

            if (anchor.morphology === 'rope' && pts.length >= 2) {
              return (
                <line
                  key={`vec-${anchor.id}`}
                  x1={pts[0].x}
                  y1={pts[0].y}
                  x2={pts[1].x}
                  y2={pts[1].y}
                  stroke={strokeColor}
                  strokeWidth={isSel ? 1.8 : 1.1}
                  strokeDasharray="6 6"
                  opacity={isSel ? 0.9 : 0.55}
                />
              );
            }

            if (anchor.morphology === 'branch' && pts.length >= 1) {
              const angleRad = ((anchor.morphologyConfig.branchAngleDeg ?? -14) * Math.PI) / 180;
              const len = anchor.morphologyConfig.branchLengthPx ?? 300;
              const tipX = pts[0].x + Math.cos(angleRad) * len;
              const tipY = pts[0].y + Math.sin(angleRad) * len;
              return (
                <line
                  key={`vec-${anchor.id}`}
                  x1={pts[0].x}
                  y1={pts[0].y}
                  x2={tipX}
                  y2={tipY}
                  stroke={strokeColor}
                  strokeWidth={isSel ? 1.8 : 1.1}
                  strokeDasharray="6 5"
                  opacity={isSel ? 0.9 : 0.55}
                />
              );
            }

            if (anchor.morphology === 'orbit' && pts.length >= 1) {
              const r = anchor.morphologyConfig.orbitRadiusPx ?? 148;
              return (
                <circle
                  key={`vec-${anchor.id}`}
                  cx={pts[0].x}
                  cy={pts[0].y}
                  r={r}
                  fill="none"
                  stroke={strokeColor}
                  strokeWidth={isSel ? 1.6 : 1.0}
                  strokeDasharray="6 6"
                  opacity={isSel ? 0.85 : 0.45}
                />
              );
            }

            return null;
          })}
      </svg>

      {/* Top-Center Floating Glass Edit HUD */}
      <div
        className="orbit-glass orbit-animate-in"
        style={{
          position: 'fixed',
          top: 16,
          left: '50%',
          transform: 'translateX(-50%)',
          borderRadius: 14,
          padding: '7px 10px',
          display: 'inline-flex',
          alignItems: 'center',
          gap: 6,
          zIndex: 90,
          backdropFilter: 'blur(20px)',
          WebkitBackdropFilter: 'blur(20px)',
          whiteSpace: 'nowrap',
        }}
      >
        <span
          style={{
            fontSize: 11.5,
            fontWeight: 700,
            color: 'var(--accent-primary)',
            padding: '0 6px 0 4px',
          }}
        >
          空间编辑
        </span>

        <button
          type="button"
          className="orbit-btn"
          onClick={() => void handleAddAnchorWithHistory('rope')}
          style={{ padding: '5px 9px', fontSize: 11.5 }}
        >
          <Plus size={12} />
          <span>吊绳</span>
        </button>
        <button
          type="button"
          className="orbit-btn"
          onClick={() => void handleAddAnchorWithHistory('branch')}
          style={{ padding: '5px 9px', fontSize: 11.5 }}
        >
          <Plus size={12} />
          <span>树枝</span>
        </button>
        <button
          type="button"
          className="orbit-btn"
          onClick={() => void handleAddAnchorWithHistory('orbit')}
          style={{ padding: '5px 9px', fontSize: 11.5 }}
        >
          <Plus size={12} />
          <span>星轨</span>
        </button>

        <div style={{ width: 1, height: 18, background: 'var(--border-subtle)', margin: '0 2px' }} />

        <button
          type="button"
          className="orbit-btn"
          disabled={classifying}
          onClick={() => void handleAutoClassifyWithHistory()}
          style={{ padding: '5px 10px', fontSize: 11.5 }}
        >
          <Sparkles size={12} style={{ color: 'var(--accent-primary)' }} />
          <span>{classifying ? '分类中…' : '一键智能分类'}</span>
        </button>

        <button
          type="button"
          className="orbit-btn"
          title="拖动锚点时按住 Alt 可临时跳过磁吸"
          onClick={() => setSnapEnabled((s) => !s)}
          style={{
            padding: '5px 9px',
            fontSize: 11.5,
            borderColor: snapEnabled ? 'var(--border-active)' : 'var(--border-subtle)',
            color: snapEnabled ? 'var(--accent-primary)' : 'var(--text-secondary)',
          }}
        >
          <Magnet size={12} />
          <span>磁吸辅助: {snapEnabled ? '开' : '关'}</span>
        </button>

        <div style={{ width: 1, height: 18, background: 'var(--border-subtle)', margin: '0 2px' }} />

        <button
          type="button"
          className="orbit-btn"
          title="撤销 (Ctrl+Z)"
          disabled={undoStack.length === 0}
          onClick={handleUndo}
          style={{
            padding: '5px 8px',
            fontSize: 11.5,
            opacity: undoStack.length === 0 ? 0.45 : 1,
            cursor: undoStack.length === 0 ? 'not-allowed' : 'pointer',
          }}
        >
          <Undo2 size={12.5} />
          <span>撤销</span>
        </button>

        <button
          type="button"
          className="orbit-btn"
          title="重做 (Ctrl+Y)"
          disabled={redoStack.length === 0}
          onClick={handleRedo}
          style={{
            padding: '5px 8px',
            fontSize: 11.5,
            opacity: redoStack.length === 0 ? 0.45 : 1,
            cursor: redoStack.length === 0 ? 'not-allowed' : 'pointer',
          }}
        >
          <Redo2 size={12.5} />
          <span>重做</span>
        </button>

        <button
          type="button"
          className="orbit-btn orbit-btn-primary"
          onClick={() => void setEditMode(false)}
          style={{ padding: '5px 12px', fontSize: 11.5, marginLeft: 2 }}
        >
          <Check size={13} />
          <span>完成 (Esc)</span>
        </button>
      </div>

      {/* Direct Manipulation Anchor Handles for ALL enabled anchors */}
      {config.anchors
        .filter((a) => a.enabled)
        .map((anchor) => {
          const isSel = anchor.id === selectedAnchorId;
          const resolvedPts = anchor.anchorPoints.map((pt) =>
            resolveMonitorAnchorCoord(pt, viewportWidth, viewportHeight, engineOrigin),
          );

          const branchTip =
            anchor.morphology === 'branch' && resolvedPts[0]
              ? (() => {
                  const rad = ((anchor.morphologyConfig.branchAngleDeg ?? -14) * Math.PI) / 180;
                  const len = anchor.morphologyConfig.branchLengthPx ?? 300;
                  return {
                    x: clamp(resolvedPts[0].x + Math.cos(rad) * len, 18, viewportWidth - 18),
                    y: clamp(resolvedPts[0].y + Math.sin(rad) * len, 18, viewportHeight - 18),
                  };
                })()
              : null;

          const orbitRadiusHandle =
            anchor.morphology === 'orbit' && resolvedPts[0]
              ? {
                  x: clamp(
                    resolvedPts[0].x + (anchor.morphologyConfig.orbitRadiusPx ?? 148),
                    18,
                    viewportWidth - 18,
                  ),
                  y: clamp(resolvedPts[0].y, 18, viewportHeight - 18),
                }
              : null;

          return (
            <React.Fragment key={`handles-${anchor.id}`}>
              {/* Primary Pin Handles */}
              {resolvedPts.map((pt, idx) => (
                <button
                  key={`${anchor.id}-pin-${idx}`}
                  type="button"
                  title={`拖动移动「${anchor.name}」锚点 ${idx + 1}（按住 Alt 跳过磁吸）`}
                  onPointerDown={(e) => beginDrag({ kind: 'pin', anchorId: anchor.id, pointIndex: idx }, e)}
                  style={{
                    position: 'fixed',
                    left: clamp(pt.x, 12, viewportWidth - 12),
                    top: clamp(pt.y, 12, viewportHeight - 12),
                    transform: 'translate(-50%, -50%)',
                    width: isSel ? 22 : 18,
                    height: isSel ? 22 : 18,
                    borderRadius: '50%',
                    border: `2px solid ${isSel ? '#ffffff' : palette.bhAccentHex}`,
                    background: isSel ? palette.bhAccentHex : 'var(--bg-glass-elevated)',
                    boxShadow: isSel
                      ? `0 0 18px ${palette.bhAccentHex}, 0 2px 10px rgba(0,0,0,0.6)`
                      : `0 0 10px ${palette.ropeGlow}`,
                    cursor: 'grab',
                    zIndex: isSel ? 86 : 82,
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'center',
                    padding: 0,
                  }}
                >
                  <span
                    style={{
                      width: 6,
                      height: 6,
                      borderRadius: '50%',
                      background: isSel ? '#0b0e17' : palette.bhAccentHex,
                    }}
                  />
                </button>
              ))}

              {/* Branch Directional Angle & Length Tip Handle */}
              {branchTip && (
                <button
                  key={`${anchor.id}-branch-tip`}
                  type="button"
                  title="拖动调整树枝伸展方向与长度"
                  onPointerDown={(e) => beginDrag({ kind: 'branch-tip', anchorId: anchor.id }, e)}
                  style={{
                    position: 'fixed',
                    left: branchTip.x,
                    top: branchTip.y,
                    transform: 'translate(-50%, -50%)',
                    width: 20,
                    height: 20,
                    borderRadius: 6,
                    border: '2px solid var(--accent-cool)',
                    background: 'var(--bg-glass-elevated)',
                    boxShadow: '0 0 14px rgba(100, 181, 246, 0.55)',
                    cursor: 'nwse-resize',
                    zIndex: isSel ? 86 : 82,
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'center',
                    padding: 0,
                  }}
                >
                  <GitBranch size={11} style={{ color: 'var(--accent-cool)' }} />
                </button>
              )}

              {/* Orbit Radius Ring Handle */}
              {orbitRadiusHandle && (
                <button
                  key={`${anchor.id}-orbit-radius`}
                  type="button"
                  title="拖动调整星轨半径"
                  onPointerDown={(e) => beginDrag({ kind: 'orbit-radius', anchorId: anchor.id }, e)}
                  style={{
                    position: 'fixed',
                    left: orbitRadiusHandle.x,
                    top: orbitRadiusHandle.y,
                    transform: 'translate(-50%, -50%)',
                    width: 20,
                    height: 20,
                    borderRadius: '50%',
                    border: '2px solid var(--accent-cool)',
                    background: 'var(--bg-glass-elevated)',
                    boxShadow: '0 0 14px rgba(100, 181, 246, 0.55)',
                    cursor: 'ew-resize',
                    zIndex: isSel ? 86 : 82,
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'center',
                    padding: 0,
                  }}
                >
                  <Orbit size={11} style={{ color: 'var(--accent-cool)' }} />
                </button>
              )}
            </React.Fragment>
          );
        })}

      {/* Floating Selection Pill near Selected Anchor */}
      {selectedAnchor && selectionPillPos && (
        <div
          className="orbit-glass orbit-animate-in"
          style={{
            position: 'fixed',
            left: selectionPillPos.x,
            top: selectionPillPos.y,
            transform: 'translate(-50%, -50%)',
            borderRadius: 12,
            padding: '5px 8px',
            display: 'inline-flex',
            alignItems: 'center',
            gap: 5,
            zIndex: 88,
            backdropFilter: 'blur(18px)',
            WebkitBackdropFilter: 'blur(18px)',
            whiteSpace: 'nowrap',
          }}
        >
          <span
            style={{
              fontSize: 11.5,
              fontWeight: 600,
              color: 'var(--text-primary)',
              maxWidth: 100,
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              paddingRight: 3,
            }}
          >
            {selectedAnchor.name}
          </span>

          {/* Quick Morphology Switch */}
          <div
            style={{
              display: 'inline-flex',
              gap: 2,
              padding: 2,
              borderRadius: 7,
              background: 'var(--bg-glass-primary)',
              border: '1px solid var(--border-subtle)',
            }}
          >
            {(
              [
                { id: 'rope' as AnchorMorphology, label: '吊绳', icon: Waves },
                { id: 'branch' as AnchorMorphology, label: '树枝', icon: GitBranch },
                { id: 'orbit' as AnchorMorphology, label: '星轨', icon: Orbit },
              ]
            ).map(({ id, label, icon: Icon }) => {
              const active = selectedAnchor.morphology === id;
              return (
                <button
                  key={id}
                  type="button"
                  onClick={() => handleSwitchMorphology(selectedAnchor.id, id)}
                  style={{
                    display: 'inline-flex',
                    alignItems: 'center',
                    gap: 3,
                    padding: '3px 7px',
                    borderRadius: 5,
                    border: 'none',
                    cursor: 'pointer',
                    fontSize: 11,
                    fontWeight: active ? 600 : 500,
                    background: active ? 'var(--accent-primary)' : 'transparent',
                    color: active ? '#0b0e17' : 'var(--text-secondary)',
                  }}
                >
                  <Icon size={11} />
                  <span>{label}</span>
                </button>
              );
            })}
          </div>

          <button
            type="button"
            className="orbit-btn"
            onClick={() => handleToggleCompact(selectedAnchor.id)}
            style={{
              padding: '4px 8px',
              fontSize: 11,
              borderColor: selectedAnchor.compactMode
                ? 'var(--border-active)'
                : 'var(--border-subtle)',
              color: selectedAnchor.compactMode
                ? 'var(--accent-primary)'
                : 'var(--text-secondary)',
            }}
          >
            <Minimize2 size={11} />
            <span>紧凑收纳</span>
          </button>

          <button
            type="button"
            className="orbit-btn"
            title="复制挂件"
            onClick={() => void handleDuplicate(selectedAnchor.id)}
            style={{ padding: '4px 7px', fontSize: 11 }}
          >
            <Copy size={11.5} />
            <span>复制</span>
          </button>

          <button
            type="button"
            className="orbit-btn"
            title="删除挂件（仅移除挂件，真实文件零改动）"
            onClick={() => void handleRemove(selectedAnchor.id)}
            style={{
              padding: '4px 7px',
              fontSize: 11,
              color: 'var(--danger)',
              borderColor: 'rgba(239, 68, 68, 0.3)',
            }}
          >
            <Trash2 size={11.5} />
            <span>删除挂件</span>
          </button>
        </div>
      )}
    </div>
  );
};
