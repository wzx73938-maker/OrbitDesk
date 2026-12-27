/**
 * OrbitDesk Organic Branch Physics Engine
 *
 * Articulated botanical kinematic tree for `morphology === 'branch'`:
 *  - 3 curved trunk joints with descending stiffness (root -> mid -> tip)
 *  - Alternating phyllotaxis sub-twigs distributing visible icons like glowing
 *    leaves/lanterns with zero resting overlap
 *  - Fixed-timestep (120Hz) damped angular springs with bidirectional wave
 *    torque coupling (parent acceleration induces child inertial lag; child
 *    deflection exerts elastic recoil onto parent)
 *  - Deterministic 2D smooth gradient noise + trig ambient breeze sway
 *  - Mouse-cursor brush cross-product torque (attenuated near focused icon)
 *  - Zero-click hover magnification + neighboring twig angular spread (±8°–14°)
 *    with Schmitt-trigger hysteresis (R_enter = 42px, R_exit = 76px, 160ms grace)
 *    and 5px focal-icon switch deadband
 *  - Compact canopy bud mode (`compactMode: true`): folds cleanly to a glowing
 *    bud near the anchor root and blooms smoothly (`bloomProgress: 0 -> 1`) on
 *    zero-click hover within 58px
 */

import type {
  HitShape,
  MorphologyConfig,
  PhysicsAnchor,
  PhysicsParams,
  SnapEdge,
} from '../../shared/schema';
import { stepCriticallyDampedSpring } from './fisheye';
import { resolveMonitorAnchorCoord, type Point2D, type ViewportOrigin } from './world';

export interface BranchSegment {
  x0: number;
  y0: number;
  cx: number;
  cy: number;
  x1: number;
  y1: number;
  thicknessStart: number;
  thicknessEnd: number;
  depth: number;
  highlight: number;
}

export interface BranchIconState {
  id: string;
  index: number;
  x: number;
  y: number;
  attachX: number;
  attachY: number;
  scale: number;
  opacity: number;
  rotationRad: number;
  hoverWeight: number;
  isFocused: boolean;
}

export interface BranchSnapshot {
  root: { x: number; y: number };
  segments: BranchSegment[];
  icons: BranchIconState[];
  focalIndex: number;
  hoverActive: boolean;
  bloomProgress: number;
  sleeping: boolean;
}

export interface BranchSimulationOptions {
  root: Point2D;
  itemIds: string[];
  physics?: Partial<PhysicsParams>;
  morphology?: Partial<MorphologyConfig>;
  hoverScale?: number;
  compactMode?: boolean;
  /** Base icon diameter in CSS px (default: 48) */
  iconSizePx?: number;
  /** Reduce motion accessibility flag */
  reduceMotion?: boolean;
}

const TRUNK_JOINTS = 3;
const FIXED_DT = 1 / 120;
const MAX_FRAME_DT = 0.05;
const MAX_SUBSTEPS = 4;

const ENTER_RADIUS_PX = 42;
const EXIT_RADIUS_PX = 76;
const COLLAPSE_GRACE_MS = 160;
const FOCAL_SWITCH_DEADBAND_PX = 5;
const COMPACT_BUD_TRIGGER_PX = 58;
const COMPACT_COLLAPSE_GRACE_MS = 260;

const MAX_TRUNK_DEFLECTION_RAD = 0.42;
const MAX_TWIG_DEFLECTION_RAD = 0.56;
const MAX_LEAF_TILT_RAD = (26 * Math.PI) / 180;

const SLEEP_KE_THRESHOLD = 0.004;
const SLEEP_SETTLE_SEC = 0.55;

const TRUNK_LEN_RATIOS = [0.36, 0.34, 0.30] as const;
const TRUNK_STIFF_RATIOS = [1.0, 0.68, 0.44] as const;
const TRUNK_THICKNESS = [7.4, 5.3, 3.5, 1.9] as const;

function clamp(v: number, min: number, max: number): number {
  return v < min ? min : v > max ? max : v;
}

function lerp(a: number, b: number, t: number): number {
  return a + (b - a) * t;
}

function smoothstep(edge0: number, edge1: number, x: number): number {
  const t = clamp((x - edge0) / Math.max(1e-5, edge1 - edge0), 0, 1);
  return t * t * (3 - 2 * t);
}

function inferDefaultBranchAngleDeg(snapEdge?: SnapEdge): number {
  switch (snapEdge) {
    case 'right':
      return 180;
    case 'top-right':
      return 145;
    case 'bottom-right':
      return -145;
    case 'top-left':
      return 35;
    case 'bottom-left':
      return -35;
    case 'top':
      return 90;
    case 'bottom':
      return -90;
    case 'left':
    case 'none':
    default:
      return 0;
  }
}

function hash2(ix: number, iy: number): number {
  let n = Math.imul(ix, 374761393) + Math.imul(iy, 668265263);
  n = (n ^ (n >>> 13)) | 0;
  n = Math.imul(n, 1274126177);
  return ((n ^ (n >>> 16)) >>> 0) / 4294967295;
}

function smoothNoise2D(x: number, y: number): number {
  const ix = Math.floor(x);
  const iy = Math.floor(y);
  const fx = x - ix;
  const fy = y - iy;
  const ux = fx * fx * (3 - 2 * fx);
  const uy = fy * fy * (3 - 2 * fy);

  const a = hash2(ix, iy);
  const b = hash2(ix + 1, iy);
  const c = hash2(ix, iy + 1);
  const d = hash2(ix + 1, iy + 1);

  const v = a + (b - a) * ux + (c - a) * uy + (a - b - c + d) * ux * uy;
  return v * 2 - 1;
}

function breezeField2D(x: number, y: number, t: number): number {
  const n1 = smoothNoise2D(x * 0.0046 + t * 0.44, y * 0.0046 - t * 0.17);
  const n2 = smoothNoise2D(x * 0.0102 - t * 0.72 + 13.7, y * 0.0091 + t * 0.31);
  const trigHarmonic =
    0.55 * Math.sin(t * 0.92 + x * 0.007) +
    0.45 * Math.cos(t * 0.41 - y * 0.006 + 1.2);
  const envelope = 0.62 + 0.38 * Math.sin(t * 0.58 + 0.6);
  return (n1 * 0.46 + n2 * 0.24 + trigHarmonic * 0.30) * envelope;
}

function distToSegmentSq(
  px: number,
  py: number,
  x0: number,
  y0: number,
  x1: number,
  y1: number,
): { distSq: number; t: number; cx: number; cy: number } {
  const dx = x1 - x0;
  const dy = y1 - y0;
  const lenSq = dx * dx + dy * dy;
  if (lenSq < 1e-6) {
    const ox = px - x0;
    const oy = py - y0;
    return { distSq: ox * ox + oy * oy, t: 0, cx: x0, cy: y0 };
  }
  const t = clamp(((px - x0) * dx + (py - y0) * dy) / lenSq, 0, 1);
  const cx = x0 + dx * t;
  const cy = y0 + dy * t;
  const ox = px - cx;
  const oy = py - cy;
  return { distSq: ox * ox + oy * oy, t, cx, cy };
}

export class BranchSimulation {
  private rootX: number;
  private rootY: number;

  private branchAngleRad: number;
  private branchSpreadRad: number;
  private branchLengthPx: number;
  private baseStiffness: number;
  private dampingRatio: number;
  private swayAmplitude: number;
  private hoverScale: number;
  private compactMode: boolean;
  private iconSizePx: number;
  private pendantHangPx: number;
  private reduceMotion: boolean;
  private ambientBreezeEnabled = true;

  private itemIds: string[] = [];

  // Trunk joint kinematic & spring state (3 joints)
  private readonly trunkRestLocal = new Float32Array(TRUNK_JOINTS);
  private readonly trunkAngle = new Float32Array(TRUNK_JOINTS);
  private readonly trunkVel = new Float32Array(TRUNK_JOINTS);
  private readonly trunkAccel = new Float32Array(TRUNK_JOINTS);
  private readonly trunkWorldAngle = new Float32Array(TRUNK_JOINTS);
  private readonly trunkStartX = new Float32Array(TRUNK_JOINTS);
  private readonly trunkStartY = new Float32Array(TRUNK_JOINTS);
  private readonly trunkEndX = new Float32Array(TRUNK_JOINTS);
  private readonly trunkEndY = new Float32Array(TRUNK_JOINTS);
  private readonly trunkHighlight = new Float32Array(TRUNK_JOINTS);

  // Per-twig layout & spring buffers (grown dynamically, zero per-frame alloc)
  private capacity = 0;
  private twigParentJoint = new Int32Array(0);
  private twigParentFrac = new Float32Array(0);
  private twigSide = new Float32Array(0);
  private twigRestLocal = new Float32Array(0);
  private twigBaseLength = new Float32Array(0);

  private twigAngle = new Float32Array(0);
  private twigVel = new Float32Array(0);
  private twigSpreadOffset = new Float32Array(0);
  private twigSpreadVel = new Float32Array(0);
  private twigSpreadTarget = new Float32Array(0);

  private twigAttachX = new Float32Array(0);
  private twigAttachY = new Float32Array(0);
  private twigTipX = new Float32Array(0);
  private twigTipY = new Float32Array(0);

  // Resting (un-deflected, full-bloom) icon positions for zero-fleeing hit & focus
  private restIconX = new Float32Array(0);
  private restIconY = new Float32Array(0);

  // Secondary leaf/lantern pendulum + hover springs
  private leafAngle = new Float32Array(0);
  private leafVel = new Float32Array(0);
  private visScale = new Float32Array(0);
  private velScale = new Float32Array(0);
  private visHoverWeight = new Float32Array(0);
  private velHoverWeight = new Float32Array(0);
  private targetScale = new Float32Array(0);
  private targetHoverWeight = new Float32Array(0);

  // Compact mode bloom spring
  private bloomProgress = 1.0;
  private bloomVel = 0.0;
  private bloomActive = true;
  private bloomOutsideSinceMs: number | null = null;

  // Hover hysteresis & pointer tracking
  private pointerPresent = false;
  private pointerX = 0;
  private pointerY = 0;
  private prevPointerX = 0;
  private prevPointerY = 0;
  private prevPointerMs = 0;
  private hasPrevPointer = false;

  private hoverActive = false;
  private hoverOutsideSinceMs: number | null = null;
  private focalIndex = -1;

  // Fixed-timestep & sleep state
  private simTime = 0;
  private accumulator = 0;
  private kineticEnergy = 0;
  private calmElapsed = 0;
  private sleeping = false;

  // Reusable snapshot output objects
  private readonly segments: BranchSegment[] = [];
  private readonly icons: BranchIconState[] = [];
  private readonly snapshot: BranchSnapshot;

  constructor(options: BranchSimulationOptions) {
    this.rootX = options.root.x;
    this.rootY = options.root.y;
    this.iconSizePx = Math.max(24, options.iconSizePx ?? 48);
    this.pendantHangPx = Math.max(6, this.iconSizePx * 0.18);
    this.hoverScale = Math.max(1.0, options.hoverScale ?? 1.5);
    this.compactMode = Boolean(options.compactMode);
    this.reduceMotion = Boolean(options.reduceMotion);

    this.branchAngleRad = ((options.morphology?.branchAngleDeg ?? 0) * Math.PI) / 180;
    this.branchSpreadRad =
      (clamp(options.morphology?.branchSpreadDeg ?? 56, 18, 120) * Math.PI) / 180;
    this.branchLengthPx = clamp(options.morphology?.branchLengthPx ?? 220, 90, 640);

    this.baseStiffness = this.normalizeStiffness(options.physics?.stiffness);
    this.dampingRatio = this.normalizeDampingRatio(options.physics?.damping);
    this.swayAmplitude = this.normalizeSway(options.physics?.swayAmplitude);

    this.bloomActive = !this.compactMode;
    this.bloomProgress = this.compactMode ? 0.0 : 1.0;
    this.bloomVel = 0.0;

    this.snapshot = {
      root: { x: this.rootX, y: this.rootY },
      segments: this.segments,
      icons: this.icons,
      focalIndex: -1,
      hoverActive: false,
      bloomProgress: this.bloomProgress,
      sleeping: false,
    };

    this.recomputeTrunkRestPose();
    this.setItems(options.itemIds);
    this.rebuildKinematicsAndSnapshot();
  }

  public static fromPhysicsAnchor(
    anchor: PhysicsAnchor,
    vw: number,
    vh: number,
    iconSize = 48,
    reduceMotion = false,
    origin?: ViewportOrigin,
  ): BranchSimulation {
    const firstAnchor = anchor.anchorPoints[0];
    const root: Point2D = firstAnchor
      ? resolveMonitorAnchorCoord(firstAnchor, vw, vh, origin)
      : { x: 0, y: vh * 0.35 };

    const angleDeg =
      anchor.morphologyConfig.branchAngleDeg ??
      inferDefaultBranchAngleDeg(firstAnchor?.snapEdge);

    return new BranchSimulation({
      root,
      itemIds: anchor.items.map((item) => item.id),
      physics: anchor.physicsParams,
      morphology: {
        ...anchor.morphologyConfig,
        branchAngleDeg: angleDeg,
      },
      hoverScale: anchor.hoverScale,
      compactMode: anchor.compactMode ?? false,
      iconSizePx: iconSize,
      reduceMotion,
    });
  }

  public syncFromPhysicsAnchor(
    anchor: PhysicsAnchor,
    vw: number,
    vh: number,
    reduceMotion?: boolean,
    origin?: ViewportOrigin,
  ): void {
    const firstAnchor = anchor.anchorPoints[0];
    const root: Point2D = firstAnchor
      ? resolveMonitorAnchorCoord(firstAnchor, vw, vh, origin)
      : { x: 0, y: vh * 0.35 };

    const dx = root.x - this.rootX;
    const dy = root.y - this.rootY;
    if (dx * dx + dy * dy > 0.25) {
      this.rootX = root.x;
      this.rootY = root.y;
      this.wake();
    }

    const angleDeg =
      anchor.morphologyConfig.branchAngleDeg ??
      inferDefaultBranchAngleDeg(firstAnchor?.snapEdge);
    const nextAngleRad = (angleDeg * Math.PI) / 180;
    const nextSpreadRad =
      (clamp(anchor.morphologyConfig.branchSpreadDeg ?? 56, 18, 120) * Math.PI) / 180;
    const nextLengthPx = clamp(anchor.morphologyConfig.branchLengthPx ?? 220, 90, 640);

    const geomChanged =
      Math.abs(nextAngleRad - this.branchAngleRad) > 1e-4 ||
      Math.abs(nextSpreadRad - this.branchSpreadRad) > 1e-4 ||
      Math.abs(nextLengthPx - this.branchLengthPx) > 0.25;

    this.branchAngleRad = nextAngleRad;
    this.branchSpreadRad = nextSpreadRad;
    this.branchLengthPx = nextLengthPx;

    this.baseStiffness = this.normalizeStiffness(anchor.physicsParams.stiffness);
    this.dampingRatio = this.normalizeDampingRatio(anchor.physicsParams.damping);
    this.swayAmplitude = this.normalizeSway(anchor.physicsParams.swayAmplitude);
    this.hoverScale = Math.max(1.0, anchor.hoverScale || 1.5);

    const nextCompact = Boolean(anchor.compactMode);
    if (nextCompact !== this.compactMode) {
      this.compactMode = nextCompact;
      if (!nextCompact) {
        this.bloomActive = true;
        this.bloomOutsideSinceMs = null;
      } else if (!this.hoverActive) {
        this.bloomActive = false;
      }
      this.wake();
    }

    if (reduceMotion !== undefined && reduceMotion !== this.reduceMotion) {
      this.reduceMotion = reduceMotion;
      this.wake();
    }

    if (geomChanged) {
      this.recomputeTrunkRestPose();
      this.recomputeTwigLayout();
      this.wake();
    }

    this.setItems(anchor.items.map((item) => item.id));
    this.recomputeRestingIconPositions();
    this.rebuildKinematicsAndSnapshot();
  }

  public setItems(itemIds: string[]): void {
    const sameLen = itemIds.length === this.itemIds.length;
    let sameOrder = sameLen;
    if (sameLen) {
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

    const prevCount = this.itemIds.length;
    this.itemIds = itemIds.slice();
    const n = this.itemIds.length;
    this.ensureCapacity(n);

    for (let i = prevCount; i < n; i++) {
      this.twigAngle[i] = 0;
      this.twigVel[i] = 0;
      this.twigSpreadOffset[i] = 0;
      this.twigSpreadVel[i] = 0;
      this.twigSpreadTarget[i] = 0;
      this.leafAngle[i] = 0;
      this.leafVel[i] = 0;
      this.visScale[i] = 1.0;
      this.velScale[i] = 0;
      this.visHoverWeight[i] = 0;
      this.velHoverWeight[i] = 0;
      this.targetScale[i] = 1.0;
      this.targetHoverWeight[i] = 0;
    }

    if (this.icons.length > n) {
      this.icons.length = n;
    }
    for (let i = 0; i < n; i++) {
      if (!this.icons[i]) {
        this.icons[i] = {
          id: this.itemIds[i],
          index: i,
          x: this.rootX,
          y: this.rootY,
          attachX: this.rootX,
          attachY: this.rootY,
          scale: 1,
          opacity: this.compactMode ? 0 : 1,
          rotationRad: 0,
          hoverWeight: 0,
          isFocused: false,
        };
      } else {
        this.icons[i].id = this.itemIds[i];
        this.icons[i].index = i;
      }
    }

    const totalSegments = TRUNK_JOINTS + n;
    if (this.segments.length > totalSegments) {
      this.segments.length = totalSegments;
    }
    for (let i = 0; i < totalSegments; i++) {
      if (!this.segments[i]) {
        this.segments[i] = {
          x0: this.rootX,
          y0: this.rootY,
          cx: this.rootX,
          cy: this.rootY,
          x1: this.rootX,
          y1: this.rootY,
          thicknessStart: 2,
          thicknessEnd: 1,
          depth: i < TRUNK_JOINTS ? 0 : 1,
          highlight: 0,
        };
      }
    }

    if (this.focalIndex >= n) {
      this.focalIndex = -1;
    }

    this.recomputeTwigLayout();
    this.recomputeRestingIconPositions();
    this.wake();
    this.rebuildKinematicsAndSnapshot();
  }

  public setAmbientBreezeEnabled(enabled: boolean): void {
    this.ambientBreezeEnabled = enabled;
    if (enabled) this.wake();
  }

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
        this.brush(x, y, vx, vy);
      }
    }

    this.prevPointerX = x;
    this.prevPointerY = y;
    this.prevPointerMs = nowMs;
    this.hasPrevPointer = true;

    // Wake immediately when cursor approaches bud or branch canopy
    if (this.isPointerNearBranch(x, y, EXIT_RADIUS_PX + 12)) {
      this.wake();
    }
  }

  public clearPointer(): void {
    this.pointerPresent = false;
    this.hasPrevPointer = false;
  }

  /**
   * Applies mouse-cursor brush cross-product torque (r × F) to trunk joints and
   * twigs near `(x, y)`. Smoothly attenuated near the actively hovered focal
   * icon so clicking stays rock-steady.
   */
  public brush(x: number, y: number, vx: number, vy: number): void {
    if (this.reduceMotion) return;

    const speedSq = vx * vx + vy * vy;
    if (speedSq < 16) return;

    // Cap extreme velocity spikes
    const speed = Math.sqrt(speedSq);
    const maxSpeed = 1600;
    const scaleV = speed > maxSpeed ? maxSpeed / speed : 1;
    const cvx = vx * scaleV;
    const cvy = vy * scaleV;

    let touched = false;

    // 1) Cross-product torque on trunk joints
    const trunkBrushRadius = 68;
    const trunkBrushRadiusSq = trunkBrushRadius * trunkBrushRadius;
    for (let j = 0; j < TRUNK_JOINTS; j++) {
      const hit = distToSegmentSq(
        x,
        y,
        this.trunkStartX[j],
        this.trunkStartY[j],
        this.trunkEndX[j],
        this.trunkEndY[j],
      );
      if (hit.distSq < trunkBrushRadiusSq) {
        const falloff = 1 - Math.sqrt(hit.distSq) / trunkBrushRadius;
        const rx = hit.cx - this.trunkStartX[j];
        const ry = hit.cy - this.trunkStartY[j];
        const leverSq = rx * rx + ry * ry + 900;
        const cross = rx * cvy - ry * cvx;
        const focusDamp = this.hoverActive ? 0.28 : 1.0;
        const deltaOmega = clamp(
          (cross / leverSq) * falloff * 0.22 * focusDamp,
          -2.4,
          2.4,
        );
        this.trunkVel[j] = clamp(this.trunkVel[j] + deltaOmega, -5.5, 5.5);
        touched = true;
      }
    }

    // 2) Cross-product torque on individual twigs
    const n = this.itemIds.length;
    const twigBrushRadius = 56;
    const twigBrushRadiusSq = twigBrushRadius * twigBrushRadius;
    const bloomGain = 0.25 + 0.75 * this.bloomProgress;

    for (let i = 0; i < n; i++) {
      const hit = distToSegmentSq(
        x,
        y,
        this.twigAttachX[i],
        this.twigAttachY[i],
        this.twigTipX[i],
        this.twigTipY[i],
      );
      if (hit.distSq < twigBrushRadiusSq) {
        const falloff = 1 - Math.sqrt(hit.distSq) / twigBrushRadius;
        const rx = hit.cx - this.twigAttachX[i];
        const ry = hit.cy - this.twigAttachY[i];
        const leverSq = rx * rx + ry * ry + 625;
        const cross = rx * cvy - ry * cvx;
        // Attenuate strongly on the actively focused icon so it never flees clicks
        const focusAtten =
          i === this.focalIndex && this.hoverActive
            ? 0.08
            : 1 - 0.65 * this.visHoverWeight[i];
        const deltaOmega = clamp(
          (cross / leverSq) * falloff * 0.34 * focusAtten * bloomGain,
          -3.2,
          3.2,
        );
        this.twigVel[i] = clamp(this.twigVel[i] + deltaOmega, -7.5, 7.5);
        this.leafVel[i] = clamp(
          this.leafVel[i] + clamp(cvx * 0.0014 * falloff * focusAtten, -2.0, 2.0),
          -5.0,
          5.0,
        );
        touched = true;
      }
    }

    if (touched) {
      this.wake();
    }
  }

  /**
   * Injects a tactile launch impulse on a specific leaf/twig icon.
   */
  public applyItemImpulse(index: number, vx: number, vy: number): void {
    if (index < 0 || index >= this.itemIds.length || this.reduceMotion) return;
    const rx = this.twigTipX[index] - this.twigAttachX[index];
    const ry = this.twigTipY[index] - this.twigAttachY[index];
    const leverSq = rx * rx + ry * ry + 625;
    const cross = rx * vy - ry * vx;
    this.twigVel[index] = clamp(this.twigVel[index] + (cross / leverSq) * 0.45, -7, 7);
    const parentJ = this.twigParentJoint[index];
    this.trunkVel[parentJ] = clamp(
      this.trunkVel[parentJ] + (cross / leverSq) * 0.14,
      -4.5,
      4.5,
    );
    this.leafVel[index] = clamp(this.leafVel[index] + vx * 0.0022, -4.5, 4.5);
    this.wake();
  }

  public isSleeping(): boolean {
    return this.sleeping;
  }

  public wake(): void {
    this.sleeping = false;
    this.calmElapsed = 0;
  }

  public step(dtSec: number, nowMs: number = performance.now()): BranchSnapshot {
    const dtClamped = Math.min(MAX_FRAME_DT, Math.max(0, dtSec));

    // 1) Compact-mode bud hover & bloom state machine
    this.updateCompactBloomState(dtClamped, nowMs);

    // 2) Schmitt-trigger icon hover hysteresis & focal deadband
    this.updateHoverAndSpreadState(dtClamped, nowMs);

    const breezeActive =
      this.ambientBreezeEnabled && !this.reduceMotion && this.swayAmplitude > 0.005;
    const springsMoving = this.areUiSpringsMoving();
    const externalActive = this.hoverActive || springsMoving;

    if (this.sleeping) {
      if (breezeActive || externalActive) {
        this.wake();
      } else {
        this.snapshot.sleeping = true;
        return this.snapshot;
      }
    }

    // 3) Fixed-timestep (120Hz) articulated angular spring solver with bidirectional coupling
    this.accumulator += dtClamped;
    let substeps = 0;
    while (this.accumulator >= FIXED_DT && substeps < MAX_SUBSTEPS) {
      this.stepPhysicsFixed(breezeActive);
      this.accumulator -= FIXED_DT;
      substeps++;
    }
    if (this.accumulator > FIXED_DT * MAX_SUBSTEPS) {
      this.accumulator = 0;
    }

    // 4) Rebuild live Bezier segments & icon states
    this.rebuildKinematicsAndSnapshot();

    // 5) Automatic kinetic sleep when settled
    if (!breezeActive && !externalActive && this.kineticEnergy < SLEEP_KE_THRESHOLD) {
      this.calmElapsed += dtClamped;
      if (this.calmElapsed >= SLEEP_SETTLE_SEC) {
        this.sleeping = true;
        this.accumulator = 0;
      }
    } else {
      this.calmElapsed = 0;
    }

    this.snapshot.sleeping = this.sleeping;
    return this.snapshot;
  }

  public getSnapshot(): BranchSnapshot {
    return this.snapshot;
  }

  public hitTestIcon(x: number, y: number, extraPaddingPx = 6): BranchIconState | null {
    if (this.compactMode && this.bloomProgress < 0.25) {
      return null;
    }
    const baseRadius = this.iconSizePx * 0.5;
    if (this.focalIndex >= 0 && this.focalIndex < this.icons.length) {
      const icon = this.icons[this.focalIndex];
      const r = baseRadius * icon.scale + extraPaddingPx;
      const dx = x - icon.x;
      const dy = y - icon.y;
      if (dx * dx + dy * dy <= r * r) {
        return icon;
      }
    }

    let best: BranchIconState | null = null;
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
   * Computes tight `HitShape[]` envelopes in CSS pixels for Windows click-through.
   */
  public computeHitShapes(pad = 14): HitShape[] {
    const shapes: HitShape[] = [];
    const bud = this.getBudCenter();

    // Collapsed compact mode: tight canopy bud trigger circle
    if (this.compactMode && this.bloomProgress < 0.25) {
      shapes.push({
        kind: 'circle',
        x: Math.round(bud.x),
        y: Math.round(bud.y),
        radius: Math.ceil(Math.max(COMPACT_BUD_TRIGGER_PX, 36 + pad)),
      });
      return shapes;
    }

    const baseRadius = this.iconSizePx * 0.5;

    // 1) Icon hit circles
    for (let i = 0; i < this.icons.length; i++) {
      const icon = this.icons[i];
      shapes.push({
        kind: 'circle',
        x: Math.round(icon.x),
        y: Math.round(icon.y),
        radius: Math.ceil(baseRadius * icon.scale + pad),
      });
    }

    // 2) Trunk corridor circles + root bud anchor so brushing along the branch wakes smoothly
    const trunkCorridorRadius = Math.max(22, Math.round(pad * 1.4));
    shapes.push({
      kind: 'circle',
      x: Math.round(bud.x),
      y: Math.round(bud.y),
      radius: Math.max(trunkCorridorRadius, 32),
    });
    for (let j = 0; j < TRUNK_JOINTS; j++) {
      const mx = (this.trunkStartX[j] + this.trunkEndX[j]) * 0.5;
      const my = (this.trunkStartY[j] + this.trunkEndY[j]) * 0.5;
      shapes.push({
        kind: 'circle',
        x: Math.round(mx),
        y: Math.round(my),
        radius: trunkCorridorRadius,
      });
      shapes.push({
        kind: 'circle',
        x: Math.round(this.trunkEndX[j]),
        y: Math.round(this.trunkEndY[j]),
        radius: trunkCorridorRadius,
      });
    }

    return shapes;
  }

  // -------------------------------------------------------------------------
  // Internal Physics & Layout
  // -------------------------------------------------------------------------

  private normalizeStiffness(stiffness?: number): number {
    if (stiffness === undefined || !Number.isFinite(stiffness)) return 210;
    if (stiffness <= 2.0) {
      return lerp(115, 290, clamp(stiffness, 0.1, 1.5) / 1.5);
    }
    return clamp(stiffness, 80, 420);
  }

  private normalizeDampingRatio(damping?: number): number {
    if (damping === undefined || !Number.isFinite(damping)) return 0.42;
    if (damping > 0.5) {
      // Retention-style damping (0.90..0.998) -> organic underdamped zeta (0.58..0.28)
      const t = clamp((damping - 0.9) / 0.098, 0, 1);
      return lerp(0.58, 0.28, t);
    }
    return clamp(0.24 + damping * 0.9, 0.22, 0.72);
  }

  private normalizeSway(sway?: number): number {
    if (sway === undefined || !Number.isFinite(sway)) return 0.28;
    if (sway <= 0) return 0;
    if (sway <= 2.5) return sway;
    return clamp(sway / 95, 0, 2.5);
  }

  private getBudCenter(): Point2D {
    const offset = 24;
    return {
      x: this.rootX + Math.cos(this.branchAngleRad) * offset,
      y: this.rootY + Math.sin(this.branchAngleRad) * offset,
    };
  }

  private ensureCapacity(n: number): void {
    if (n <= this.capacity) return;
    const cap = Math.max(n, this.capacity * 2, 16);
    this.twigParentJoint = this.growInt(this.twigParentJoint, cap);
    this.twigParentFrac = this.growFloat(this.twigParentFrac, cap, 0);
    this.twigSide = this.growFloat(this.twigSide, cap, 1);
    this.twigRestLocal = this.growFloat(this.twigRestLocal, cap, 0);
    this.twigBaseLength = this.growFloat(this.twigBaseLength, cap, 52);

    this.twigAngle = this.growFloat(this.twigAngle, cap, 0);
    this.twigVel = this.growFloat(this.twigVel, cap, 0);
    this.twigSpreadOffset = this.growFloat(this.twigSpreadOffset, cap, 0);
    this.twigSpreadVel = this.growFloat(this.twigSpreadVel, cap, 0);
    this.twigSpreadTarget = this.growFloat(this.twigSpreadTarget, cap, 0);

    this.twigAttachX = this.growFloat(this.twigAttachX, cap, this.rootX);
    this.twigAttachY = this.growFloat(this.twigAttachY, cap, this.rootY);
    this.twigTipX = this.growFloat(this.twigTipX, cap, this.rootX);
    this.twigTipY = this.growFloat(this.twigTipY, cap, this.rootY);
    this.restIconX = this.growFloat(this.restIconX, cap, this.rootX);
    this.restIconY = this.growFloat(this.restIconY, cap, this.rootY);

    this.leafAngle = this.growFloat(this.leafAngle, cap, 0);
    this.leafVel = this.growFloat(this.leafVel, cap, 0);
    this.visScale = this.growFloat(this.visScale, cap, 1.0);
    this.velScale = this.growFloat(this.velScale, cap, 0);
    this.visHoverWeight = this.growFloat(this.visHoverWeight, cap, 0);
    this.velHoverWeight = this.growFloat(this.velHoverWeight, cap, 0);
    this.targetScale = this.growFloat(this.targetScale, cap, 1.0);
    this.targetHoverWeight = this.growFloat(this.targetHoverWeight, cap, 0);

    this.capacity = cap;
  }

  private growFloat(oldArr: Float32Array, cap: number, fill: number): Float32Array {
    const next = new Float32Array(cap);
    next.fill(fill);
    next.set(oldArr);
    return next;
  }

  private growInt(oldArr: Int32Array, cap: number): Int32Array {
    const next = new Int32Array(cap);
    next.set(oldArr);
    return next;
  }

  private recomputeTrunkRestPose(): void {
    // Gentle upward organic arch regardless of whether branch grows left or right
    const archSign = Math.cos(this.branchAngleRad) >= 0 ? -1 : 1;
    this.trunkRestLocal[0] = 0;
    this.trunkRestLocal[1] = archSign * 0.085;
    this.trunkRestLocal[2] = -archSign * 0.05;
  }

  private recomputeTwigLayout(): void {
    const n = this.itemIds.length;
    if (n === 0) return;

    const minTwigLen = Math.max(48, this.iconSizePx * 1.08);
    const nominalTwigLen = clamp(this.branchLengthPx * 0.27, minTwigLen, 84);
    const denseMode = n > 8;

    for (let i = 0; i < n; i++) {
      const u = n === 1 ? 0.88 : 0.10 + (i / (n - 1)) * 0.88;
      // Map u in [0..1] onto trunk joint index [0..2] and local fraction [0..1]
      let acc = 0;
      let parentJ = TRUNK_JOINTS - 1;
      let parentF = 1;
      for (let j = 0; j < TRUNK_JOINTS; j++) {
        const nextAcc = acc + TRUNK_LEN_RATIOS[j];
        if (u <= nextAcc || j === TRUNK_JOINTS - 1) {
          parentJ = j;
          parentF = clamp((u - acc) / TRUNK_LEN_RATIOS[j], 0, 1);
          break;
        }
        acc = nextAcc;
      }

      const side = i % 2 === 0 ? -1 : 1;
      const isTerminalLeaf = n >= 3 && n % 2 === 1 && i === n - 1;
      const isOuterTier = denseMode && (i >> 1) % 2 === 1;
      // Outer staggered twigs fan slightly steeper outward so they never project forward into the next inner twig
      const angleFactor = isOuterTier ? 1.12 - 0.14 * u : 0.94 - 0.12 * u;
      const restLocal = isTerminalLeaf ? 0 : side * this.branchSpreadRad * angleFactor;

      const tierMult = isTerminalLeaf
        ? 0.96
        : denseMode
          ? isOuterTier
            ? 1.32
            : 0.86
          : 1.04 - 0.08 * u;
      const length = Math.max(minTwigLen * 0.92, nominalTwigLen * tierMult);

      this.twigParentJoint[i] = parentJ;
      this.twigParentFrac[i] = parentF;
      this.twigSide[i] = side;
      this.twigRestLocal[i] = restLocal;
      this.twigBaseLength[i] = length;
    }
  }

  /**
   * Computes un-deflected, full-bloom resting icon positions for zero-fleeing
   * pointer hit & Schmitt-trigger focal selection.
   */
  private recomputeRestingIconPositions(): void {
    const n = this.itemIds.length;
    let curX = this.rootX;
    let curY = this.rootY;
    let curAngle = this.branchAngleRad;

    const restStartX = [0, 0, 0];
    const restStartY = [0, 0, 0];
    const restEndX = [0, 0, 0];
    const restEndY = [0, 0, 0];
    const restWorldAngle = [0, 0, 0];

    for (let j = 0; j < TRUNK_JOINTS; j++) {
      curAngle += this.trunkRestLocal[j];
      const segLen = this.branchLengthPx * TRUNK_LEN_RATIOS[j];
      restStartX[j] = curX;
      restStartY[j] = curY;
      curX += Math.cos(curAngle) * segLen;
      curY += Math.sin(curAngle) * segLen;
      restEndX[j] = curX;
      restEndY[j] = curY;
      restWorldAngle[j] = curAngle;
    }

    for (let i = 0; i < n; i++) {
      const pj = this.twigParentJoint[i];
      const pf = this.twigParentFrac[i];
      const ax = lerp(restStartX[pj], restEndX[pj], pf);
      const ay = lerp(restStartY[pj], restEndY[pj], pf);
      const worldAngle = restWorldAngle[pj] + this.twigRestLocal[i];
      const len = this.twigBaseLength[i];
      this.restIconX[i] = ax + Math.cos(worldAngle) * len;
      this.restIconY[i] = ay + Math.sin(worldAngle) * len + this.pendantHangPx;
    }
  }

  private isPointerNearBranch(x: number, y: number, radiusPx: number): boolean {
    const rSq = radiusPx * radiusPx;
    const bud = this.getBudCenter();
    const bdx = x - bud.x;
    const bdy = y - bud.y;
    if (bdx * bdx + bdy * bdy <= Math.max(rSq, COMPACT_BUD_TRIGGER_PX * COMPACT_BUD_TRIGGER_PX)) {
      return true;
    }

    if (this.compactMode && this.bloomProgress < 0.2) {
      return false;
    }

    const n = this.itemIds.length;
    for (let i = 0; i < n; i++) {
      const dx = x - this.restIconX[i];
      const dy = y - this.restIconY[i];
      if (dx * dx + dy * dy <= rSq) return true;
    }

    for (let j = 0; j < TRUNK_JOINTS; j++) {
      const hit = distToSegmentSq(
        x,
        y,
        this.trunkStartX[j],
        this.trunkStartY[j],
        this.trunkEndX[j],
        this.trunkEndY[j],
      );
      if (hit.distSq <= rSq) return true;
    }
    return false;
  }

  private updateCompactBloomState(dtSec: number, nowMs: number): void {
    if (!this.compactMode) {
      this.bloomActive = true;
      this.bloomOutsideSinceMs = null;
      this.bloomProgress = 1.0;
      this.bloomVel = 0.0;
      return;
    }

    const bud = this.getBudCenter();
    const bdx = this.pointerX - bud.x;
    const bdy = this.pointerY - bud.y;
    const nearBud =
      this.pointerPresent &&
      bdx * bdx + bdy * bdy <= COMPACT_BUD_TRIGGER_PX * COMPACT_BUD_TRIGGER_PX;

    if (!this.bloomActive) {
      if (nearBud) {
        this.bloomActive = true;
        this.bloomOutsideSinceMs = null;
        this.wake();
      }
    } else {
      const insideCanopy =
        this.pointerPresent &&
        (nearBud || this.isPointerNearBranch(this.pointerX, this.pointerY, EXIT_RADIUS_PX));
      if (insideCanopy) {
        this.bloomOutsideSinceMs = null;
      } else {
        if (this.bloomOutsideSinceMs === null) {
          this.bloomOutsideSinceMs = nowMs;
        } else if (nowMs - this.bloomOutsideSinceMs >= COMPACT_COLLAPSE_GRACE_MS) {
          this.bloomActive = false;
          this.bloomOutsideSinceMs = null;
        }
      }
    }

    const targetBloom = this.bloomActive ? 1.0 : 0.0;
    const dt = Math.max(0.0001, dtSec);
    if (this.reduceMotion) {
      this.bloomProgress = targetBloom;
      this.bloomVel = 0;
    } else {
      const [nb, nv] = stepCriticallyDampedSpring(
        this.bloomProgress,
        this.bloomVel,
        targetBloom,
        15,
        dt,
      );
      this.bloomProgress = clamp(nb, 0, 1);
      this.bloomVel = nv;
      if (Math.abs(this.bloomProgress - targetBloom) < 1e-4 && Math.abs(this.bloomVel) < 1e-3) {
        this.bloomProgress = targetBloom;
        this.bloomVel = 0;
      }
    }
  }

  private updateHoverAndSpreadState(dtSec: number, nowMs: number): void {
    const n = this.itemIds.length;
    if (n === 0 || (this.compactMode && this.bloomProgress < 0.65)) {
      this.hoverActive = false;
      this.hoverOutsideSinceMs = null;
      this.focalIndex = -1;
    } else {
      // Nearest resting icon distance (zero-fleeing guarantee)
      let bestIdx = -1;
      let bestDistSq = Infinity;
      if (this.pointerPresent) {
        for (let i = 0; i < n; i++) {
          const dx = this.pointerX - this.restIconX[i];
          const dy = this.pointerY - this.restIconY[i];
          const dSq = dx * dx + dy * dy;
          if (dSq < bestDistSq) {
            bestDistSq = dSq;
            bestIdx = i;
          }
        }
      }
      const bestDist = Math.sqrt(bestDistSq);

      // Schmitt-trigger hysteresis (R_enter = 42px, R_exit = 76px, 160ms grace)
      if (!this.hoverActive) {
        if (this.pointerPresent && bestDist <= ENTER_RADIUS_PX) {
          this.hoverActive = true;
          this.hoverOutsideSinceMs = null;
          this.focalIndex = bestIdx;
        }
      } else {
        if (this.pointerPresent && bestDist <= EXIT_RADIUS_PX) {
          this.hoverOutsideSinceMs = null;
          if (this.focalIndex < 0 || this.focalIndex >= n) {
            this.focalIndex = bestIdx;
          } else if (bestIdx >= 0 && bestIdx !== this.focalIndex) {
            const fdx = this.pointerX - this.restIconX[this.focalIndex];
            const fdy = this.pointerY - this.restIconY[this.focalIndex];
            const focalDist = Math.sqrt(fdx * fdx + fdy * fdy);
            // 5px focal-icon switch deadband
            if (bestDist + FOCAL_SWITCH_DEADBAND_PX < focalDist) {
              this.focalIndex = bestIdx;
            }
          }
        } else {
          if (this.hoverOutsideSinceMs === null) {
            this.hoverOutsideSinceMs = nowMs;
          } else if (nowMs - this.hoverOutsideSinceMs >= COLLAPSE_GRACE_MS) {
            this.hoverActive = false;
            this.hoverOutsideSinceMs = null;
            this.focalIndex = -1;
          }
        }
      }
    }

    // Compute per-icon hover scale, hover weight, and neighboring twig spread (±8°–14°)
    const mag = Math.max(0, this.hoverScale - 1.0);
    const hasFocus = this.hoverActive && this.focalIndex >= 0 && this.focalIndex < n;
    const focusX = hasFocus ? this.restIconX[this.focalIndex] : 0;
    const focusY = hasFocus ? this.restIconY[this.focalIndex] : 0;

    for (let i = 0; i < n; i++) {
      if (hasFocus) {
        if (i === this.focalIndex) {
          this.targetScale[i] = 1.0 + mag;
          this.targetHoverWeight[i] = 1.0;
          this.twigSpreadTarget[i] = 0.0;
        } else {
          const dx = this.restIconX[i] - focusX;
          const dy = this.restIconY[i] - focusY;
          const dist = Math.sqrt(dx * dx + dy * dy);
          const prox = Math.exp(-(dist * dist) / (2 * 96 * 96));

          // Slight sympathetic scale lift for immediate neighbor, full focus stays on focalIndex
          this.targetScale[i] = 1.0 + mag * 0.16 * prox;
          this.targetHoverWeight[i] = 0.22 * prox;

          // Sibling spread: deflect neighboring twigs apart by ±8°–14° (0.14..0.244 rad)
          if (dist < 220) {
            const spreadIntensity = 1 - smoothstep(48, 220, dist);
            const spreadRad = lerp((8 * Math.PI) / 180, (14 * Math.PI) / 180, spreadIntensity);
            const ax = this.twigAttachX[i];
            const ay = this.twigAttachY[i];
            const tx = this.restIconX[i] - ax;
            const ty = this.restIconY[i] - ay;
            const fx = focusX - ax;
            const fy = focusY - ay;
            // Cross product determines which angular direction moves twig AWAY from focal icon
            const cross = tx * fy - ty * fx;
            const pushSign = cross > 0 ? -1 : cross < 0 ? 1 : this.twigSide[i];
            this.twigSpreadTarget[i] = pushSign * spreadRad * (0.45 + 0.55 * spreadIntensity);
          } else {
            this.twigSpreadTarget[i] = 0.0;
          }
        }
      } else {
        this.targetScale[i] = 1.0;
        this.targetHoverWeight[i] = 0.0;
        this.twigSpreadTarget[i] = 0.0;
      }
    }

    // Critically-damped spring integration for hover scale, hoverWeight, and twig spread
    const dt = Math.max(0.0001, dtSec);
    const omegaHover = 22;
    const omegaSpread = 20;
    const eH = Math.exp(-omegaHover * dt);
    const eS = Math.exp(-omegaSpread * dt);

    for (let i = 0; i < n; i++) {
      // Scale
      {
        const x0 = this.visScale[i] - this.targetScale[i];
        const v0 = this.velScale[i];
        const k = v0 + omegaHover * x0;
        this.visScale[i] = this.targetScale[i] + (x0 + k * dt) * eH;
        this.velScale[i] = (v0 - omegaHover * k * dt) * eH;
      }
      // HoverWeight
      {
        const x0 = this.visHoverWeight[i] - this.targetHoverWeight[i];
        const v0 = this.velHoverWeight[i];
        const k = v0 + omegaHover * x0;
        this.visHoverWeight[i] = clamp(
          this.targetHoverWeight[i] + (x0 + k * dt) * eH,
          0,
          1,
        );
        this.velHoverWeight[i] = (v0 - omegaHover * k * dt) * eH;
      }
      // Sibling twig spread
      {
        const x0 = this.twigSpreadOffset[i] - this.twigSpreadTarget[i];
        const v0 = this.twigSpreadVel[i];
        const k = v0 + omegaSpread * x0;
        this.twigSpreadOffset[i] = this.twigSpreadTarget[i] + (x0 + k * dt) * eS;
        this.twigSpreadVel[i] = (v0 - omegaSpread * k * dt) * eS;
      }
    }
  }

  private areUiSpringsMoving(): boolean {
    const targetBloom = this.compactMode ? (this.bloomActive ? 1.0 : 0.0) : 1.0;
    if (
      Math.abs(this.bloomProgress - targetBloom) > 1e-3 ||
      Math.abs(this.bloomVel) > 1e-3
    ) {
      return true;
    }
    const n = this.itemIds.length;
    for (let i = 0; i < n; i++) {
      if (
        Math.abs(this.visScale[i] - this.targetScale[i]) > 1e-3 ||
        Math.abs(this.velScale[i]) > 1e-2 ||
        Math.abs(this.visHoverWeight[i] - this.targetHoverWeight[i]) > 1e-3 ||
        Math.abs(this.twigSpreadOffset[i] - this.twigSpreadTarget[i]) > 1e-3
      ) {
        return true;
      }
    }
    return false;
  }

  /**
   * 120Hz fixed-timestep articulated angular spring integration with:
   *  - Descending trunk joint stiffness
   *  - Bidirectional wave torque coupling (parent accel -> child lag, child deflection -> parent recoil)
   *  - 2D Perlin/trig ambient breeze
   *  - Secondary lantern/leaf pendulum leveling
   */
  private stepPhysicsFixed(breezeActive: boolean): void {
    this.simTime += FIXED_DT;
    const n = this.itemIds.length;

    const breezeGain = breezeActive
      ? this.swayAmplitude * (this.hoverActive ? 0.35 : 1.0) * (0.2 + 0.8 * this.bloomProgress)
      : 0;

    // 1) Accumulate child twig recoil torque onto their parent trunk joints
    const twigRecoil0 = [0, 0, 0];
    const recoilScale = n > 0 ? 0.16 / Math.sqrt(n) : 0;
    const baseTwigK = this.baseStiffness * 0.36;

    for (let i = 0; i < n; i++) {
      const pj = this.twigParentJoint[i];
      const twigK = baseTwigK * (1 - 0.12 * (pj / TRUNK_JOINTS));
      const twigC = 2 * this.dampingRatio * Math.sqrt(twigK);
      twigRecoil0[pj] +=
        recoilScale * (twigK * this.twigAngle[i] + twigC * this.twigVel[i] * 0.32);
    }

    // 2) Step 3 curved trunk joints with bidirectional parent<->child coupling
    const nextTrunkAccel0 = [0, 0, 0];
    let totalKE = 0;

    for (let j = 0; j < TRUNK_JOINTS; j++) {
      const k = this.baseStiffness * TRUNK_STIFF_RATIOS[j];
      const c = 2 * this.dampingRatio * Math.sqrt(k);

      // Elastic restoring + viscous damping
      let torque = -k * this.trunkAngle[j] - c * this.trunkVel[j];

      // Parent -> Child inertial lag wave coupling
      if (j > 0) {
        torque -= 0.34 * this.trunkAccel[j - 1];
      }

      // Child -> Parent elastic recoil coupling
      if (j < TRUNK_JOINTS - 1) {
        const childK = this.baseStiffness * TRUNK_STIFF_RATIOS[j + 1];
        const childC = 2 * this.dampingRatio * Math.sqrt(childK);
        torque +=
          0.26 * (childK * this.trunkAngle[j + 1] + childC * this.trunkVel[j + 1] * 0.35);
      }

      // Attached twigs elastic recoil onto parent trunk joint
      torque += twigRecoil0[j];

      // 2D Perlin + trig ambient breeze torque (amplifies naturally toward flexible tip)
      if (breezeGain > 0) {
        const bx = (this.trunkStartX[j] + this.trunkEndX[j]) * 0.5;
        const by = (this.trunkStartY[j] + this.trunkEndY[j]) * 0.5;
        const gust = breezeField2D(bx, by, this.simTime + j * 0.18);
        torque += gust * breezeGain * (3.8 + j * 2.2);
      }

      nextTrunkAccel0[j] = clamp(torque, -120, 120);
      this.trunkVel[j] = clamp(this.trunkVel[j] + nextTrunkAccel0[j] * FIXED_DT, -6, 6);
      this.trunkAngle[j] = clamp(
        this.trunkAngle[j] + this.trunkVel[j] * FIXED_DT,
        -MAX_TRUNK_DEFLECTION_RAD,
        MAX_TRUNK_DEFLECTION_RAD,
      );
      totalKE += this.trunkVel[j] * this.trunkVel[j] + 0.2 * this.trunkAngle[j] * this.trunkAngle[j];
    }

    // Cumulative parent angular acceleration per trunk joint for twig inertial lag
    const cumTrunkAccel = [
      nextTrunkAccel0[0],
      nextTrunkAccel0[0] + nextTrunkAccel0[1],
      nextTrunkAccel0[0] + nextTrunkAccel0[1] + nextTrunkAccel0[2],
    ];
    for (let j = 0; j < TRUNK_JOINTS; j++) {
      this.trunkAccel[j] = nextTrunkAccel0[j];
    }

    // 3) Step each phyllotaxis twig angular spring + hanging lantern/leaf pendulum
    for (let i = 0; i < n; i++) {
      const pj = this.twigParentJoint[i];
      const twigK = baseTwigK * (1 - 0.12 * (pj / TRUNK_JOINTS));
      const twigC = 2 * (this.dampingRatio + 0.06) * Math.sqrt(twigK);

      let torque = -twigK * this.twigAngle[i] - twigC * this.twigVel[i];

      // Parent trunk wave inertial lag into twig
      torque -= 0.22 * cumTrunkAccel[pj];

      // Ambient breeze on twig (suppressed on hovered icon for crisp clicking)
      if (breezeGain > 0) {
        const hoverMute = 1 - 0.85 * this.visHoverWeight[i];
        const gust = breezeField2D(
          this.twigTipX[i],
          this.twigTipY[i],
          this.simTime + i * 0.27,
        );
        torque += gust * breezeGain * 6.4 * hoverMute;
      }

      const accel = clamp(torque, -180, 180);
      this.twigVel[i] = clamp(this.twigVel[i] + accel * FIXED_DT, -8, 8);
      this.twigAngle[i] = clamp(
        this.twigAngle[i] + this.twigVel[i] * FIXED_DT,
        -MAX_TWIG_DEFLECTION_RAD,
        MAX_TWIG_DEFLECTION_RAD,
      );

      // Secondary hanging leaf/lantern pendulum (levels cleanly to 0° when hovered)
      const hoverW = this.visHoverWeight[i];
      const leafK = 36 + hoverW * 54;
      const leafC = 5.4 + hoverW * 7.2;
      const leafDrive = -(accel * 0.026 + cumTrunkAccel[pj] * 0.014) * (1 - hoverW);
      const leafTorque = -leafK * this.leafAngle[i] - leafC * this.leafVel[i] + leafDrive;
      this.leafVel[i] = clamp(this.leafVel[i] + leafTorque * FIXED_DT, -6, 6);
      this.leafAngle[i] = clamp(
        this.leafAngle[i] + this.leafVel[i] * FIXED_DT,
        -MAX_LEAF_TILT_RAD,
        MAX_LEAF_TILT_RAD,
      );

      totalKE +=
        0.5 * (this.twigVel[i] * this.twigVel[i] + this.leafVel[i] * this.leafVel[i]) +
        0.12 * (this.twigAngle[i] * this.twigAngle[i] + this.leafAngle[i] * this.leafAngle[i]);
    }

    this.kineticEnergy = totalKE;
  }

  private rebuildKinematicsAndSnapshot(): void {
    const n = this.itemIds.length;
    const bloom = this.bloomProgress;
    const trunkLengthScale = lerp(0.16, 1.0, bloom);
    const twigLengthScale = lerp(0.14, 1.0, bloom);
    const spreadScale = lerp(0.22, 1.0, bloom);
    const thicknessScale = lerp(0.45, 1.0, bloom);

    // Compute conductive bioluminescent highlight along trunk path to focused icon
    const focusedParent =
      this.hoverActive && this.focalIndex >= 0 && this.focalIndex < n
        ? this.twigParentJoint[this.focalIndex]
        : -1;
    const focusGlow =
      this.hoverActive && this.focalIndex >= 0 && this.focalIndex < n
        ? this.visHoverWeight[this.focalIndex]
        : 0;

    for (let j = 0; j < TRUNK_JOINTS; j++) {
      const targetHl =
        focusedParent >= j
          ? focusGlow * (0.45 + 0.55 * ((j + 1) / (focusedParent + 1)))
          : this.compactMode && this.bloomActive
            ? 0.25 * (1 - bloom)
            : 0;
      this.trunkHighlight[j] = clamp(targetHl, 0, 1);
    }

    // 1) Forward kinematics for the 3 curved trunk joints
    let curX = this.rootX;
    let curY = this.rootY;
    let curAngle = this.branchAngleRad;

    for (let j = 0; j < TRUNK_JOINTS; j++) {
      const prevAngle = curAngle;
      curAngle +=
        this.trunkRestLocal[j] * spreadScale +
        this.trunkAngle[j] * (0.25 + 0.75 * bloom);

      const segLen = this.branchLengthPx * TRUNK_LEN_RATIOS[j] * trunkLengthScale;
      const x0 = curX;
      const y0 = curY;
      const x1 = x0 + Math.cos(curAngle) * segLen;
      const y1 = y0 + Math.sin(curAngle) * segLen;

      // Quadratic Bezier control point aligned smoothly with incoming tangent for C1 organic curve
      const midAngle = prevAngle + (curAngle - prevAngle) * 0.38;
      const cx = x0 + Math.cos(midAngle) * (segLen * 0.52);
      const cy = y0 + Math.sin(midAngle) * (segLen * 0.52);

      this.trunkStartX[j] = x0;
      this.trunkStartY[j] = y0;
      this.trunkEndX[j] = x1;
      this.trunkEndY[j] = y1;
      this.trunkWorldAngle[j] = curAngle;

      const seg = this.segments[j];
      seg.x0 = x0;
      seg.y0 = y0;
      seg.cx = cx;
      seg.cy = cy;
      seg.x1 = x1;
      seg.y1 = y1;
      seg.thicknessStart = TRUNK_THICKNESS[j] * thicknessScale;
      seg.thicknessEnd = TRUNK_THICKNESS[j + 1] * thicknessScale;
      seg.depth = 0;
      seg.highlight = this.trunkHighlight[j];

      curX = x1;
      curY = y1;
    }

    // 2) Forward kinematics for alternating phyllotaxis twigs & hanging leaf/lantern icons
    const iconBloomScale = lerp(0.32, 1.0, bloom);
    const iconBloomOpacity = this.compactMode ? smoothstep(0.14, 0.78, bloom) : 1.0;

    for (let i = 0; i < n; i++) {
      const pj = this.twigParentJoint[i];
      const pf = this.twigParentFrac[i];
      const trunkSeg = this.segments[pj];

      // Sample exact point along parent quadratic Bezier trunk segment so twigs never detach!
      const oneMinusT = 1 - pf;
      const ax =
        oneMinusT * oneMinusT * trunkSeg.x0 +
        2 * oneMinusT * pf * trunkSeg.cx +
        pf * pf * trunkSeg.x1;
      const ay =
        oneMinusT * oneMinusT * trunkSeg.y0 +
        2 * oneMinusT * pf * trunkSeg.cy +
        pf * pf * trunkSeg.y1;

      const localAngle =
        this.twigRestLocal[i] * spreadScale +
        (this.twigAngle[i] + this.twigSpreadOffset[i]) * (0.25 + 0.75 * bloom);
      const worldAngle = this.trunkWorldAngle[pj] + localAngle;
      const len = this.twigBaseLength[i] * twigLengthScale;

      const tipX = ax + Math.cos(worldAngle) * len;
      const tipY = ay + Math.sin(worldAngle) * len;

      // Graceful botanical arch control point blending trunk tangent into twig direction
      const ctrlAngle = this.trunkWorldAngle[pj] + localAngle * 0.42;
      const cx = ax + Math.cos(ctrlAngle) * (len * 0.56);
      const cy = ay + Math.sin(ctrlAngle) * (len * 0.56);

      this.twigAttachX[i] = ax;
      this.twigAttachY[i] = ay;
      this.twigTipX[i] = tipX;
      this.twigTipY[i] = tipY;

      const twigSeg = this.segments[TRUNK_JOINTS + i];
      twigSeg.x0 = ax;
      twigSeg.y0 = ay;
      twigSeg.cx = cx;
      twigSeg.cy = cy;
      twigSeg.x1 = tipX;
      twigSeg.y1 = tipY;
      twigSeg.thicknessStart = 2.6 * thicknessScale;
      twigSeg.thicknessEnd = 1.15 * thicknessScale;
      twigSeg.depth = 1;
      twigSeg.highlight = this.visHoverWeight[i];

      // Hanging lantern/leaf icon position
      const theta = this.leafAngle[i];
      const hang = this.pendantHangPx * bloom;
      const icon = this.icons[i];
      icon.attachX = tipX;
      icon.attachY = tipY;
      icon.x = tipX + Math.sin(theta) * hang;
      icon.y = tipY + Math.cos(theta) * hang;
      icon.scale = iconBloomScale * this.visScale[i];
      icon.opacity = iconBloomOpacity;
      icon.rotationRad = theta;
      icon.hoverWeight = this.visHoverWeight[i];
      icon.isFocused = this.hoverActive && i === this.focalIndex;
    }

    this.snapshot.root.x = this.rootX;
    this.snapshot.root.y = this.rootY;
    this.snapshot.focalIndex = this.hoverActive ? this.focalIndex : -1;
    this.snapshot.hoverActive = this.hoverActive;
    this.snapshot.bloomProgress = this.bloomProgress;
  }
}
