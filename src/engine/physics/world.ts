/**
 * OrbitDesk RopeSimulation World
 *
 * High-level physics world combining:
 *  - `RopeSolver` (120Hz fixed-timestep Verlet catenary + 2D gust breeze +
 *    pointer plucking + weighted pendant pendulums + kinetic sleep)
 *  - `FisheyeEngine` (closed-form Gaussian + `erf` integral zero-fleeing
 *    zero-overlap magnification + critically-damped springs + Schmitt-trigger
 *    hysteresis + 5px focal-icon switch deadband)
 *
 * Produces live icon transforms `(x, y, scale, rotationRad, hoverWeight)`,
 * exact canvas polyline points, hit-testing, and tight `HitShape[]` envelopes
 * for Windows click-through region updates.
 */

import type {
  HitShape,
  MonitorAnchorCoord,
  MorphologyConfig,
  PhysicsAnchor,
  PhysicsParams,
} from '../../shared/schema';
import { FisheyeEngine } from './fisheye';
import {
  RopeSolver,
  type CurveProjection,
  type Point2D,
  type SampledCurvePoint,
} from './ropeSolver';

export type { Point2D };

export interface ViewportOrigin {
  x: number;
  y: number;
  monitorWidth: number;
  monitorHeight: number;
}

export interface RopeIconState {
  id: string;
  index: number;
  /** Live displaced icon center X in CSS px */
  x: number;
  /** Live displaced icon center Y in CSS px */
  y: number;
  /** Live rope attachment point X in CSS px (for drawing pendant string/clip) */
  attachX: number;
  /** Live rope attachment point Y in CSS px */
  attachY: number;
  /** Resting un-expanded arc-length coordinate in CSS px */
  restArcS: number;
  /** Live displaced arc-length coordinate in CSS px */
  liveArcS: number;
  /** Rendered scale factor (1.0 at rest .. hoverScale at focus) */
  scale: number;
  /** Secondary weighted pendulum rotation in radians, clamped to [-pi/6, +pi/6], levels to 0 when hovered */
  rotationRad: number;
  /** Smooth hover intensity [0..1] for glow, label reveal, and upright leveling */
  hoverWeight: number;
  /** True when this icon is the active focal icon (after 5px deadband) */
  isFocused: boolean;
}

export interface RopeSimulationSnapshot {
  /** Interleaved live rope polyline [x0, y0, x1, y1, ...] (length = nodeCount * 2) */
  polyline: Float32Array;
  nodeCount: number;
  /** Anchor endpoints in CSS px */
  anchors: readonly Point2D[];
  /** Live icon states in order of itemIds */
  icons: readonly RopeIconState[];
  /** Active focal icon index (-1 if none) */
  focalIndex: number;
  /** Whether hover envelope is currently active (Schmitt-trigger hysteresis) */
  hoverActive: boolean;
  /** True when physics & fisheye have settled to 0% CPU sleep */
  sleeping: boolean;
  /** Total live rope arc length in CSS px */
  totalArcLength: number;
}

export interface RopeSimulationOptions {
  anchors: Point2D[];
  itemIds: string[];
  physics?: Partial<PhysicsParams>;
  morphology?: Partial<MorphologyConfig>;
  hoverScale?: number;
  /** Base icon diameter in CSS px (default: 52) */
  iconSizePx?: number;
  /** Vertical pendant hang drop below rope attachment point in CSS px (default: 18) */
  pendantOffsetPx?: number;
  /** Verlet node count (default: 24) */
  nodeCount?: number;
  /** Reduce motion accessibility flag */
  reduceMotion?: boolean;
}

/**
 * Converts a normalized `MonitorAnchorCoord` from `OrbitDeskConfig` into CSS pixels
 * within a viewport of `(viewportWidth, viewportHeight)`.
 *
 * When `origin` is provided (compact-canvas mode), coordinates are resolved
 * against the full monitor dimensions `(origin.monitorWidth, origin.monitorHeight)`
 * and translated by `(-origin.x, -origin.y)` into local window CSS pixels for
 * zero-drift window shrinking.
 */
export function resolveMonitorAnchorCoord(
  coord: MonitorAnchorCoord,
  viewportWidth: number,
  viewportHeight: number,
  origin?: ViewportOrigin,
): Point2D {
  const refWidth = origin ? origin.monitorWidth : viewportWidth;
  const refHeight = origin ? origin.monitorHeight : viewportHeight;
  const originX = origin ? origin.x : 0;
  const originY = origin ? origin.y : 0;

  let baseX = coord.xRatio * refWidth;
  let baseY = coord.yRatio * refHeight;

  switch (coord.snapEdge) {
    case 'top':
      baseY = 0;
      break;
    case 'bottom':
      baseY = refHeight;
      break;
    case 'left':
      baseX = 0;
      break;
    case 'right':
      baseX = refWidth;
      break;
    case 'top-left':
      baseX = 0;
      baseY = 0;
      break;
    case 'top-right':
      baseX = refWidth;
      baseY = 0;
      break;
    case 'bottom-left':
      baseX = 0;
      baseY = refHeight;
      break;
    case 'bottom-right':
      baseX = refWidth;
      baseY = refHeight;
      break;
    case 'none':
    default:
      break;
  }

  const screenX = baseX + coord.offsetX;
  const screenY = baseY + coord.offsetY;

  return {
    x: screenX - originX,
    y: screenY - originY,
  };
}

export class RopeSimulation {
  private readonly solver: RopeSolver;
  private readonly fisheye: FisheyeEngine;

  private itemIds: string[] = [];
  private iconSizePx: number;
  private pendantOffsetPx: number;

  // Reusable typed buffers (zero per-frame allocations)
  private restItemArcS: Float32Array = new Float32Array(0);
  private scratchAttachX: Float32Array = new Float32Array(0);
  private scratchAttachY: Float32Array = new Float32Array(0);
  private scratchTangentX: Float32Array = new Float32Array(0);
  private scratchTangentY: Float32Array = new Float32Array(0);
  private readonly scratchSample: SampledCurvePoint = {
    x: 0,
    y: 0,
    tx: 1,
    ty: 0,
    nx: 0,
    ny: 1,
  };
  private readonly scratchProj: CurveProjection = {
    arcS: 0,
    dist: Infinity,
    x: 0,
    y: 0,
    t: 0,
  };

  // Pointer state
  private pointerPresent = false;
  private pointerX = 0;
  private pointerY = 0;
  private prevPointerX = 0;
  private prevPointerY = 0;
  private prevPointerMs = 0;
  private hasPrevPointer = false;

  // Reusable icon state objects & snapshot
  private icons: RopeIconState[] = [];
  private readonly snapshot: RopeSimulationSnapshot;

  constructor(options: RopeSimulationOptions) {
    this.iconSizePx = Math.max(24, options.iconSizePx ?? 52);
    this.pendantOffsetPx = Math.max(0, options.pendantOffsetPx ?? 18);

    this.solver = new RopeSolver({
      nodeCount: options.nodeCount ?? 24,
      anchors: options.anchors,
      ropeSag: options.morphology?.ropeSag ?? 0.18,
      singlePinLengthPx: options.morphology?.branchLengthPx ?? 340,
      gravity: options.physics?.gravity,
      damping: options.physics?.damping,
      stiffness: options.physics?.stiffness,
      swayAmplitude: options.physics?.swayAmplitude,
      itemCount: options.itemIds.length,
      reduceMotion: options.reduceMotion ?? false,
    });

    this.fisheye = new FisheyeEngine({
      hoverScale: options.hoverScale ?? 1.48,
      nominalSlotSpacing: Math.max(this.iconSizePx * 1.25, 64),
      enterRadiusPx: 38,
      exitRadiusPx: 72,
      collapseGraceMs: 160,
      focalSwitchDeadbandPx: 5,
      springOmegaN: 22,
      edgeMarginPx: Math.max(22, this.iconSizePx * 0.48),
    });

    this.snapshot = {
      polyline: this.solver.polyline,
      nodeCount: this.solver.nodeCount,
      anchors: this.solver.getAnchors(),
      icons: this.icons,
      focalIndex: -1,
      hoverActive: false,
      sleeping: false,
      totalArcLength: this.solver.getTotalLiveArcLength(),
    };

    this.setItems(options.itemIds);
    this.syncIconOutputs(0);
  }

  /**
   * Convenience factory that constructs a `RopeSimulation` directly from an
   * OrbitDesk `PhysicsAnchor` config and current CSS viewport dimensions.
   */
  public static fromPhysicsAnchor(
    anchor: PhysicsAnchor,
    viewportWidth: number,
    viewportHeight: number,
    iconSizePx = 52,
    reduceMotion = false,
    origin?: ViewportOrigin,
  ): RopeSimulation {
    const resolvedAnchors = anchor.anchorPoints.map((pt) =>
      resolveMonitorAnchorCoord(pt, viewportWidth, viewportHeight, origin),
    );
    return new RopeSimulation({
      anchors: resolvedAnchors,
      itemIds: anchor.items.map((item) => item.id),
      physics: anchor.physicsParams,
      morphology: anchor.morphologyConfig,
      hoverScale: anchor.hoverScale,
      iconSizePx,
      reduceMotion,
    });
  }

  /**
   * Updates this simulation from an updated `PhysicsAnchor` config without
   * discarding live rope momentum unless anchor topology changed.
   */
  public syncFromPhysicsAnchor(
    anchor: PhysicsAnchor,
    viewportWidth: number,
    viewportHeight: number,
    reduceMotion?: boolean,
    origin?: ViewportOrigin,
  ): void {
    const resolvedAnchors = anchor.anchorPoints.map((pt) =>
      resolveMonitorAnchorCoord(pt, viewportWidth, viewportHeight, origin),
    );
    this.setAnchors(resolvedAnchors);
    this.setPhysicsParams(anchor.physicsParams, anchor.morphologyConfig);
    this.setHoverScale(anchor.hoverScale);
    if (reduceMotion !== undefined) {
      this.setReduceMotion(reduceMotion);
    }
    this.setItems(anchor.items.map((item) => item.id));
  }

  public setAnchors(anchors: Point2D[]): void {
    this.solver.setAnchors(anchors, false);
    this.recomputeRestingItemArcSlots();
    this.snapshot.anchors = this.solver.getAnchors();
  }

  public setItems(itemIds: string[]): void {
    const sameLength = itemIds.length === this.itemIds.length;
    let sameOrder = sameLength;
    if (sameLength) {
      for (let i = 0; i < itemIds.length; i++) {
        if (itemIds[i] !== this.itemIds[i]) {
          sameOrder = false;
          break;
        }
      }
    }
    if (sameOrder && this.icons.length === itemIds.length) {
      return;
    }

    this.itemIds = itemIds.slice();
    const n = this.itemIds.length;

    this.solver.setItemCount(n);
    this.fisheye.setItemCount(n);
    this.ensureScratchCapacity(n);

    // Resize icon state array in place
    if (this.icons.length > n) {
      this.icons.length = n;
    }
    for (let i = 0; i < n; i++) {
      if (!this.icons[i]) {
        this.icons[i] = {
          id: this.itemIds[i],
          index: i,
          x: 0,
          y: 0,
          attachX: 0,
          attachY: 0,
          restArcS: 0,
          liveArcS: 0,
          scale: 1,
          rotationRad: 0,
          hoverWeight: 0,
          isFocused: false,
        };
      } else {
        this.icons[i].id = this.itemIds[i];
        this.icons[i].index = i;
      }
    }

    this.recomputeRestingItemArcSlots();
    this.solver.wake();
    this.syncIconOutputs(0);
  }

  public setPhysicsParams(
    params: Partial<PhysicsParams>,
    morphology?: Partial<MorphologyConfig>,
  ): void {
    this.solver.setPhysicsParams({
      gravity: params.gravity,
      damping: params.damping,
      stiffness: params.stiffness,
      swayAmplitude: params.swayAmplitude,
      ropeSag: morphology?.ropeSag,
      singlePinLengthPx: morphology?.branchLengthPx,
    });
    this.recomputeRestingItemArcSlots();
  }

  public setHoverScale(hoverScale: number): void {
    this.fisheye.setHoverScale(hoverScale);
    this.solver.wake();
  }

  public setReduceMotion(reduce: boolean): void {
    this.solver.setReduceMotion(reduce);
  }

  public setAmbientBreezeEnabled(enabled: boolean): void {
    this.solver.setAmbientBreezeEnabled(enabled);
  }

  /**
   * Feeds pointer screen coordinates (CSS px) to both the fisheye projection
   * (evaluated on the un-expanded resting curve) and the rope plucking impulse.
   */
  public setPointer(x: number, y: number, nowMs: number = performance.now()): void {
    this.pointerPresent = true;
    this.pointerX = x;
    this.pointerY = y;

    if (this.hasPrevPointer) {
      const dtMs = nowMs - this.prevPointerMs;
      if (dtMs > 0.5 && dtMs < 120) {
        const invDt = 1000 / dtMs;
        const vx = (x - this.prevPointerX) * invDt;
        const vy = (y - this.prevPointerY) * invDt;
        this.solver.applyPointerPluck(
          x,
          y,
          vx,
          vy,
          this.fisheye.getFocusArcS(),
          this.fisheye.isActive(),
        );
      }
    }

    this.prevPointerX = x;
    this.prevPointerY = y;
    this.prevPointerMs = nowMs;
    this.hasPrevPointer = true;

    // Wake solver if pointer is within hover activation band
    const proj = this.solver.projectPointOntoRestCurve(x, y, this.scratchProj);
    if (proj.dist <= 78) {
      this.solver.wake();
    }
  }

  /**
   * Signals that the pointer left the overlay window. The Schmitt-trigger
   * 160ms collapse grace timer will smoothly collapse fisheye magnification.
   */
  public clearPointer(): void {
    this.pointerPresent = false;
    this.hasPrevPointer = false;
  }

  /**
   * Injects an explicit pluck velocity impulse at `(x, y)` (e.g. tactile launch bounce).
   */
  public pluck(x: number, y: number, vx: number, vy: number): void {
    this.solver.applyPointerPluck(x, y, vx, vy, null, false);
  }

  /**
   * Injects a tactile velocity impulse directly at icon `index`'s rope attachment.
   */
  public applyItemImpulse(index: number, vx: number, vy: number): void {
    if (index < 0 || index >= this.icons.length) return;
    const icon = this.icons[index];
    this.solver.applyArcImpulse(icon.liveArcS, vx, vy, index);
  }

  public isSleeping(): boolean {
    return this.solver.isSleeping() && this.fisheye.isSettled();
  }

  public wake(): void {
    this.solver.wake();
  }

  /**
   * Steps the full rope + fisheye + secondary pendant pendulum simulation by `dtSec`.
   */
  public step(dtSec: number, nowMs: number = performance.now()): RopeSimulationSnapshot {
    // 1) Project pointer onto UN-EXPANDED resting curve (zero-fleeing guarantee)
    let restArcS = 0;
    let distToRestCurve = Infinity;
    if (this.pointerPresent) {
      const proj = this.solver.projectPointOntoRestCurve(
        this.pointerX,
        this.pointerY,
        this.scratchProj,
      );
      restArcS = proj.arcS;
      // Also account for pendant drop offset below the rope so hovering directly over
      // the lower half of a hanging icon triggers smoothly within R_enter = 38px
      const projPendant = this.solver.projectPointOntoRestCurve(
        this.pointerX,
        this.pointerY - this.pendantOffsetPx,
        this.scratchProj,
      );
      if (projPendant.dist < proj.dist) {
        restArcS = projPendant.arcS;
        distToRestCurve = projPendant.dist;
      } else {
        distToRestCurve = proj.dist;
      }
    }

    // 2) Step Gaussian + erf Fisheye & critically-damped springs
    this.fisheye.step(
      dtSec,
      {
        present: this.pointerPresent,
        restArcS,
        distToRestCurve,
        nowMs,
      },
      this.restItemArcS,
      this.solver.getTotalRestArcLength(),
    );

    const fisheyeMoving = !this.fisheye.isSettled() || this.fisheye.isActive();

    // 3) Step 120Hz fixed-timestep Verlet catenary rope
    this.solver.step(dtSec, fisheyeMoving);

    // 4) Map displaced arc lengths onto live rope curve & step weighted pendants
    this.syncIconOutputs(dtSec);

    this.snapshot.anchors = this.solver.getAnchors();
    this.snapshot.focalIndex = this.fisheye.getFocalIndex();
    this.snapshot.hoverActive = this.fisheye.isActive();
    this.snapshot.sleeping = this.isSleeping();
    this.snapshot.totalArcLength = this.solver.getTotalLiveArcLength();

    return this.snapshot;
  }

  public getSnapshot(): RopeSimulationSnapshot {
    return this.snapshot;
  }

  /**
   * Hit-tests screen point `(x, y)` against live scaled icon bounds.
   * Prioritizes the focused icon when icons are magnified.
   */
  public hitTestIcon(x: number, y: number, extraPaddingPx = 6): RopeIconState | null {
    const baseRadius = this.iconSizePx * 0.5;
    const focalIdx = this.fisheye.getFocalIndex();

    if (focalIdx >= 0 && focalIdx < this.icons.length) {
      const icon = this.icons[focalIdx];
      const r = baseRadius * icon.scale + extraPaddingPx;
      const dx = x - icon.x;
      const dy = y - icon.y;
      if (dx * dx + dy * dy <= r * r) {
        return icon;
      }
    }

    let best: RopeIconState | null = null;
    let bestDistSq = Infinity;
    for (let i = 0; i < this.icons.length; i++) {
      const icon = this.icons[i];
      const r = baseRadius * icon.scale + extraPaddingPx;
      const dx = x - icon.x;
      const dy = y - icon.y;
      const dSq = dx * dx + dy * dy;
      if (dSq <= r * r && dSq < bestDistSq) {
        bestDistSq = dSq;
        best = icon;
      }
    }
    return best;
  }

  /**
   * Computes a tight `HitShape[]` envelope (in CSS px) for Rust Windows
   * click-through (`updateCanvasHitRegions`), covering every live icon circle
   * plus lightweight rope corridor nodes so unrelated desktop areas stay 100%
   * click-through.
   */
  public computeHitShapes(paddingPx = 14): HitShape[] {
    const shapes: HitShape[] = [];
    const baseRadius = this.iconSizePx * 0.5;

    // 1) Tight circles around every live displaced & scaled icon
    for (let i = 0; i < this.icons.length; i++) {
      const icon = this.icons[i];
      shapes.push({
        kind: 'circle',
        x: Math.round(icon.x),
        y: Math.round(icon.y),
        radius: Math.ceil(baseRadius * icon.scale + paddingPx),
      });
    }

    // 2) Lightweight corridor circles along the rope so sweeping onto the rope
    //    between icons wakes the fisheye & plucking smoothly
    const liveLen = this.solver.getTotalLiveArcLength();
    if (liveLen > 10) {
      const stepPx = 42;
      const count = Math.max(2, Math.ceil(liveLen / stepPx));
      const corridorRadius = Math.max(16, Math.round(paddingPx * 1.15));
      for (let i = 0; i <= count; i++) {
        const s = (i / count) * liveLen;
        const pt = this.solver.sampleLiveAtArc(s, this.scratchSample);
        shapes.push({
          kind: 'circle',
          x: Math.round(pt.x),
          y: Math.round(pt.y),
          radius: corridorRadius,
        });
      }
    }

    return shapes;
  }

  // -------------------------------------------------------------------------
  // Internal Slot Distribution & Output Sync
  // -------------------------------------------------------------------------

  private ensureScratchCapacity(n: number): void {
    if (this.restItemArcS.length >= n) return;
    const cap = Math.max(n, 16);
    this.restItemArcS = new Float32Array(cap);
    this.scratchAttachX = new Float32Array(cap);
    this.scratchAttachY = new Float32Array(cap);
    this.scratchTangentX = new Float32Array(cap);
    this.scratchTangentY = new Float32Array(cap);
  }

  private recomputeRestingItemArcSlots(): void {
    const n = this.itemIds.length;
    if (n === 0) return;

    const totalLen = this.solver.getTotalRestArcLength();
    const edgePad = Math.min(totalLen * 0.14, Math.max(36, this.iconSizePx * 0.85));
    const usableLen = Math.max(1, totalLen - edgePad * 2);

    if (n === 1) {
      this.restItemArcS[0] = totalLen * 0.5;
      this.fisheye.setNominalSlotSpacing(Math.max(this.iconSizePx * 1.35, 68));
    } else {
      const spacing = usableLen / (n - 1);
      for (let i = 0; i < n; i++) {
        this.restItemArcS[i] = edgePad + i * spacing;
      }
      this.fisheye.setNominalSlotSpacing(Math.max(this.iconSizePx * 1.05, Math.min(spacing, 120)));
    }
  }

  private syncIconOutputs(dtSec: number): void {
    const n = this.itemIds.length;
    if (n === 0) return;

    const restTotal = Math.max(1e-4, this.solver.getTotalRestArcLength());
    const liveTotal = this.solver.getTotalLiveArcLength();
    const arcScaleRatio = liveTotal / restTotal;
    const focalIdx = this.fisheye.getFocalIndex();

    for (let i = 0; i < n; i++) {
      const restS = this.restItemArcS[i];
      const displacedRestS = restS + this.fisheye.visDeltaS[i];
      const liveS = Math.max(0, Math.min(liveTotal, displacedRestS * arcScaleRatio));

      const pt = this.solver.sampleLiveAtArc(liveS, this.scratchSample);
      this.scratchAttachX[i] = pt.x;
      this.scratchAttachY[i] = pt.y;
      this.scratchTangentX[i] = pt.tx;
      this.scratchTangentY[i] = pt.ty;

      const icon = this.icons[i];
      icon.restArcS = restS;
      icon.liveArcS = liveS;
      icon.attachX = pt.x;
      icon.attachY = pt.y;
      icon.scale = this.fisheye.visScale[i];
      icon.hoverWeight = this.fisheye.visHoverWeight[i];
      icon.isFocused = i === focalIdx;
    }

    if (dtSec > 0) {
      this.solver.stepPendants(
        dtSec,
        this.scratchAttachX,
        this.scratchAttachY,
        this.scratchTangentX,
        this.scratchTangentY,
        this.fisheye.visHoverWeight,
        n,
      );
    }

    // Apply weighted pendant offset rotated by theta_i (clamped ±30°, levels to 0° on hover)
    const drop = this.pendantOffsetPx;
    for (let i = 0; i < n; i++) {
      const theta = this.solver.pendantTheta[i];
      const icon = this.icons[i];
      icon.rotationRad = theta;
      icon.x = icon.attachX + Math.sin(theta) * drop;
      icon.y = icon.attachY + Math.cos(theta) * drop;
    }
  }
}
