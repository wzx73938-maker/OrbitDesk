/**
 * OrbitDesk Gravitational Orbit Physics Engine
 *
 * Inclined 2.5D Keplerian planetary ring system for `morphology === 'orbit'`:
 *  - Centered at `anchorPoints[0]` with base semi-major axis `orbitRadiusPx`
 *    (default 92px) and automatic 2nd outer concentric ring (`1.48 * R`) when
 *    item count > 8 so 16+ items stay spacious and legible
 *  - Inclined 2.5D Keplerian projection (`inclination = 54°`, `rollTilt = -14°`,
 *    eccentricity `0.14`, 2-iteration Newton-Raphson Kepler solver)
 *  - 2.5D depth sorting (`zNorm ∈ [-1, 1]`, `zIndex = 20 + 15*zNorm`, focused
 *    icon boosted to `60`, depth scale `0.84..1.14`, depth opacity `0.72..1.0`
 *    smoothly leveling to `1.0` on hover)
 *  - Relativistic hover time dilation: smoothly springs orbital velocity from
 *    `1.0` (calm drift) -> `0.18` (outer gravity halo) -> `0.0` (complete
 *    orbital freeze inside the ring or over an icon) for zero moving-target
 *    frustration
 *  - Gaussian hover magnification + `erf` angular neighbor repulsion keeping
 *    the focused planet pinned directly beneath the cursor while ring neighbors
 *    part cleanly
 *  - Compact miniature orbital nucleus (`compactMode: true`): rests at
 *    `radius * 0.42` and blooms smoothly (`bloomProgress: 0 -> 1`) on zero-click
 *    hover
 */

import type { HitShape, MorphologyConfig, PhysicsAnchor } from '../../shared/schema';
import { fastErf, stepCriticallyDampedSpring } from './fisheye';
import { resolveMonitorAnchorCoord, type Point2D, type ViewportOrigin } from './world';

export interface OrbitRingTrack {
  rx: number;
  ry: number;
  rollRad: number;
  inclinationRad: number;
  highlight: number;
}

export interface OrbitIconState {
  id: string;
  index: number;
  ringIndex: number;
  x: number;
  y: number;
  zNorm: number;
  zIndex: number;
  scale: number;
  opacity: number;
  hoverWeight: number;
  isFocused: boolean;
}

export interface OrbitSnapshot {
  center: { x: number; y: number };
  rings: OrbitRingTrack[];
  icons: OrbitIconState[];
  focalIndex: number;
  hoverActive: boolean;
  timeDilation: number;
  bloomProgress: number;
  sleeping: boolean;
}

export interface OrbitSimulationOptions {
  center: Point2D;
  itemIds: string[];
  morphology?: Partial<MorphologyConfig>;
  hoverScale?: number;
  compactMode?: boolean;
  /** Base icon diameter in CSS px (default: 48) */
  iconSizePx?: number;
  /** Reduce motion accessibility flag */
  reduceMotion?: boolean;
}

const MAX_FRAME_DT = 0.05;
const TWO_PI = Math.PI * 2;
const SQRT_2 = Math.SQRT2;

const INCLINATION_RAD = (54 * Math.PI) / 180;
const COS_INCLINATION = Math.cos(INCLINATION_RAD);
const ROLL_RAD = (-14 * Math.PI) / 180;
const COS_ROLL = Math.cos(ROLL_RAD);
const SIN_ROLL = Math.sin(ROLL_RAD);

const ECCENTRICITY = 0.14;
const SEMI_MINOR_RATIO = Math.sqrt(1 - ECCENTRICITY * ECCENTRICITY);
const OUTER_RING_MULT = 1.48;
const OUTER_RING_KEPLER_OMEGA_RATIO = Math.pow(OUTER_RING_MULT, -1.5); // ~0.5554

const COMPACT_RADIUS_MULT = 0.42;
const ENTER_RADIUS_PX = 42;
const EXIT_RADIUS_PX = 76;
const COLLAPSE_GRACE_MS = 160;
const COMPACT_COLLAPSE_GRACE_MS = 260;
const FOCAL_SWITCH_DEADBAND_PX = 5;

const OUTER_HALO_DILATION = 0.18;
const OUTER_HALO_MARGIN_PX = 108;
const FREEZE_RING_MARGIN_PX = 24;

function clamp(v: number, min: number, max: number): number {
  return v < min ? min : v > max ? max : v;
}

function lerp(a: number, b: number, t: number): number {
  return a + (b - a) * t;
}

/**
 * Wraps angle into [-pi, +pi].
 */
function wrapAnglePi(rad: number): number {
  let a = (rad + Math.PI) % TWO_PI;
  if (a < 0) a += TWO_PI;
  return a - Math.PI;
}

/**
 * 2-iteration Newton-Raphson solver for Kepler's equation: E - e*sin(E) = M.
 * For e = 0.14, 2 iterations converge to < 1e-11 rad accuracy.
 */
function solveKeplerEccentricAnomaly(meanAnomalyRad: number, e: number): number {
  const m = wrapAnglePi(meanAnomalyRad);
  let E = m + e * Math.sin(m);
  // Iteration 1
  E -= (E - e * Math.sin(E) - m) / (1 - e * Math.cos(E));
  // Iteration 2
  E -= (E - e * Math.sin(E) - m) / (1 - e * Math.cos(E));
  return E;
}

export class OrbitSimulation {
  private centerX: number;
  private centerY: number;

  private orbitRadiusPx: number;
  private autoRotateSpeed: number;
  private hoverScale: number;
  private compactMode: boolean;
  private iconSizePx: number;
  private reduceMotion: boolean;

  private itemIds: string[] = [];
  private ringCount = 1;
  private readonly ringItemCounts = [0, 0];
  private readonly ringPhase = [0, Math.PI * 0.25];
  private readonly ringHighlight = [0, 0];

  // Per-icon ring assignment & spring buffers (zero per-frame heap allocation)
  private capacity = 0;
  private iconRingIndex = new Int32Array(0);
  private iconBasePhase = new Float32Array(0);
  private restScreenX = new Float32Array(0);
  private restScreenY = new Float32Array(0);

  private visHoverScale = new Float32Array(0);
  private velHoverScale = new Float32Array(0);
  private targetHoverScale = new Float32Array(0);

  private visHoverWeight = new Float32Array(0);
  private velHoverWeight = new Float32Array(0);
  private targetHoverWeight = new Float32Array(0);

  private visDeltaAngle = new Float32Array(0);
  private velDeltaAngle = new Float32Array(0);
  private targetDeltaAngle = new Float32Array(0);

  // Relativistic time dilation spring (1.0 drift -> 0.18 halo -> 0.0 frozen)
  private timeDilation = 1.0;
  private timeDilationVel = 0.0;
  private targetTimeDilation = 1.0;

  // Static Star-Chart rest envelope (0.0 frozen star-chart <-> 1.0 active orbital drift)
  private restVelocityScale = 0.0;
  private restVelocityVel = 0.0;
  private targetRestVelocity = 0.0;

  // Compact mode bloom spring (0.0 miniature nucleus -> 1.0 full rings)
  private bloomProgress = 1.0;
  private bloomVel = 0.0;
  private bloomActive = true;
  private bloomOutsideSinceMs: number | null = null;

  // Gravitational pulse ripple spring
  private pulseOffset = 0.0;
  private pulseVel = 0.0;
  private pulseGlow = 0.0;

  // Pointer & Schmitt-trigger hover state
  private pointerPresent = false;
  private pointerX = 0;
  private pointerY = 0;

  private hoverActive = false;
  private hoverOutsideSinceMs: number | null = null;
  private focalIndex = -1;

  private sleeping = false;

  // Reusable snapshot objects
  private readonly rings: OrbitRingTrack[] = [];
  private readonly icons: OrbitIconState[] = [];
  private readonly snapshot: OrbitSnapshot;

  constructor(options: OrbitSimulationOptions) {
    this.centerX = options.center.x;
    this.centerY = options.center.y;
    this.iconSizePx = Math.max(24, options.iconSizePx ?? 48);
    this.orbitRadiusPx = clamp(options.morphology?.orbitRadiusPx ?? 92, 48, 360);
    this.autoRotateSpeed = clamp(options.morphology?.orbitAutoRotateSpeed ?? 0.18, -3.0, 3.0);
    this.hoverScale = Math.max(1.0, options.hoverScale ?? 1.48);
    this.compactMode = Boolean(options.compactMode);
    this.reduceMotion = Boolean(options.reduceMotion);

    this.bloomActive = !this.compactMode;
    this.bloomProgress = this.compactMode ? 0.0 : 1.0;
    this.bloomVel = 0.0;

    this.snapshot = {
      center: { x: this.centerX, y: this.centerY },
      rings: this.rings,
      icons: this.icons,
      focalIndex: -1,
      hoverActive: false,
      timeDilation: this.timeDilation,
      bloomProgress: this.bloomProgress,
      sleeping: false,
    };

    this.setItems(options.itemIds);
    this.recomputeRestingScreenPositions();
    this.rebuildSnapshot();
  }

  public static fromPhysicsAnchor(
    anchor: PhysicsAnchor,
    vw: number,
    vh: number,
    iconSize = 48,
    reduceMotion = false,
    origin?: ViewportOrigin,
  ): OrbitSimulation {
    const firstAnchor = anchor.anchorPoints[0];
    const center: Point2D = firstAnchor
      ? resolveMonitorAnchorCoord(firstAnchor, vw, vh, origin)
      : { x: vw * 0.5, y: vh * 0.5 };

    return new OrbitSimulation({
      center,
      itemIds: anchor.items.map((item) => item.id),
      morphology: anchor.morphologyConfig,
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
    const center: Point2D = firstAnchor
      ? resolveMonitorAnchorCoord(firstAnchor, vw, vh, origin)
      : { x: vw * 0.5, y: vh * 0.5 };

    const dx = center.x - this.centerX;
    const dy = center.y - this.centerY;
    if (dx * dx + dy * dy > 0.25) {
      this.centerX = center.x;
      this.centerY = center.y;
      this.wake();
    }

    const nextRadius = clamp(anchor.morphologyConfig.orbitRadiusPx ?? 92, 48, 360);
    const nextSpeed = clamp(anchor.morphologyConfig.orbitAutoRotateSpeed ?? 0.18, -3.0, 3.0);
    if (
      Math.abs(nextRadius - this.orbitRadiusPx) > 0.25 ||
      Math.abs(nextSpeed - this.autoRotateSpeed) > 1e-4
    ) {
      this.orbitRadiusPx = nextRadius;
      this.autoRotateSpeed = nextSpeed;
      this.wake();
    }

    this.hoverScale = Math.max(1.0, anchor.hoverScale || 1.48);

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

    this.setItems(anchor.items.map((item) => item.id));
    this.recomputeRestingScreenPositions();
    this.rebuildSnapshot();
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
      this.visHoverScale[i] = 1.0;
      this.velHoverScale[i] = 0.0;
      this.targetHoverScale[i] = 1.0;
      this.visHoverWeight[i] = 0.0;
      this.velHoverWeight[i] = 0.0;
      this.targetHoverWeight[i] = 0.0;
      this.visDeltaAngle[i] = 0.0;
      this.velDeltaAngle[i] = 0.0;
      this.targetDeltaAngle[i] = 0.0;
    }

    // Ring distribution: 1 ring for <= 8 items; 2 concentric rings (R and 1.48*R) for > 8 items
    if (n <= 8) {
      this.ringCount = 1;
      this.ringItemCounts[0] = n;
      this.ringItemCounts[1] = 0;
    } else {
      this.ringCount = 2;
      const innerCount = Math.min(8, Math.max(4, Math.round(n * 0.42)));
      this.ringItemCounts[0] = innerCount;
      this.ringItemCounts[1] = n - innerCount;
    }

    const innerCount = this.ringItemCounts[0];
    const outerCount = this.ringItemCounts[1];

    for (let i = 0; i < n; i++) {
      if (i < innerCount) {
        this.iconRingIndex[i] = 0;
        this.iconBasePhase[i] = innerCount > 0 ? (i / innerCount) * TWO_PI : 0;
      } else {
        const localIdx = i - innerCount;
        this.iconRingIndex[i] = 1;
        this.iconBasePhase[i] =
          outerCount > 0 ? ((localIdx + 0.5) / outerCount) * TWO_PI : 0;
      }
    }

    if (this.icons.length > n) {
      this.icons.length = n;
    }
    for (let i = 0; i < n; i++) {
      if (!this.icons[i]) {
        this.icons[i] = {
          id: this.itemIds[i],
          index: i,
          ringIndex: this.iconRingIndex[i],
          x: this.centerX,
          y: this.centerY,
          zNorm: 0,
          zIndex: 20,
          scale: 1,
          opacity: 1,
          hoverWeight: 0,
          isFocused: false,
        };
      } else {
        this.icons[i].id = this.itemIds[i];
        this.icons[i].index = i;
        this.icons[i].ringIndex = this.iconRingIndex[i];
      }
    }

    if (this.rings.length > this.ringCount) {
      this.rings.length = this.ringCount;
    }
    for (let r = 0; r < this.ringCount; r++) {
      if (!this.rings[r]) {
        this.rings[r] = {
          rx: this.orbitRadiusPx,
          ry: this.orbitRadiusPx * SEMI_MINOR_RATIO * COS_INCLINATION,
          rollRad: ROLL_RAD,
          inclinationRad: INCLINATION_RAD,
          highlight: 0,
        };
      }
    }

    if (this.focalIndex >= n) {
      this.focalIndex = -1;
    }

    this.wake();
    this.recomputeRestingScreenPositions();
    this.rebuildSnapshot();
  }

  public setPointer(x: number, y: number, _nowMs: number = performance.now()): void {
    this.pointerPresent = true;
    this.pointerX = x;
    this.pointerY = y;

    const maxR = this.getMaxOuterSemiMajor(1.0) + OUTER_HALO_MARGIN_PX + 36;
    const dx = x - this.centerX;
    const dy = y - this.centerY;
    if (dx * dx + dy * dy <= maxR * maxR) {
      this.wake();
    }
  }

  public clearPointer(): void {
    this.pointerPresent = false;
    if (
      this.restVelocityScale > 0.001 ||
      this.hoverActive ||
      this.timeDilation < 0.999 ||
      (this.compactMode && this.bloomActive)
    ) {
      this.wake();
    }
  }

  /**
   * Injects a subtle gravitational pulse ripple (e.g. on app launch or click).
   */
  public pulse(intensity = 1.0): void {
    if (this.reduceMotion) return;
    const amp = clamp(intensity, 0.1, 2.5);
    this.pulseVel += 64 * amp;
    this.pulseGlow = clamp(this.pulseGlow + 0.85 * amp, 0, 1);
    this.wake();
  }

  public isSleeping(): boolean {
    return this.sleeping;
  }

  public wake(): void {
    this.sleeping = false;
  }

  public step(dtSec: number, nowMs: number = performance.now()): OrbitSnapshot {
    const dt = Math.min(MAX_FRAME_DT, Math.max(0.0001, dtSec));

    // 1) Compact mode bloom spring (nucleus 0.42*R <-> full orbit 1.0*R)
    this.updateCompactBloom(dt, nowMs);

    // 2) Update un-repelled resting screen positions for current orbital phase
    this.recomputeRestingScreenPositions();

    // 3) Evaluate relativistic time dilation + Schmitt-trigger hover + angular repulsion
    this.updateRelativisticAndHoverState(dt, nowMs);

    const effectiveAutoSpeed = this.reduceMotion ? 0 : this.autoRotateSpeed;
    const orbitalSpeedFactor = this.timeDilation * this.restVelocityScale;
    const rotating = Math.abs(effectiveAutoSpeed) > 1e-4 && orbitalSpeedFactor > 0.001;
    const springsMoving = this.areSpringsMoving();

    if (this.sleeping) {
      if (rotating || springsMoving || this.hoverActive) {
        this.wake();
      } else {
        this.snapshot.sleeping = true;
        return this.snapshot;
      }
    }

    // 4) Advance orbital phases modulated by rest velocity envelope & relativistic timeDilation
    if (rotating) {
      const dPhase0 = effectiveAutoSpeed * orbitalSpeedFactor * dt;
      this.ringPhase[0] = (this.ringPhase[0] + dPhase0) % TWO_PI;
      if (this.ringCount > 1) {
        const dPhase1 = dPhase0 * OUTER_RING_KEPLER_OMEGA_RATIO;
        this.ringPhase[1] = (this.ringPhase[1] + dPhase1) % TWO_PI;
      }
    }

    // 5) Step gravitational pulse spring
    if (Math.abs(this.pulseOffset) > 1e-3 || Math.abs(this.pulseVel) > 1e-3) {
      const [np, nv] = stepCriticallyDampedSpring(this.pulseOffset, this.pulseVel, 0, 16, dt);
      this.pulseOffset = clamp(np, -18, 22);
      this.pulseVel = nv;
      if (Math.abs(this.pulseOffset) < 0.02 && Math.abs(this.pulseVel) < 0.05) {
        this.pulseOffset = 0;
        this.pulseVel = 0;
      }
    }
    this.pulseGlow = Math.max(0, this.pulseGlow - dt * 2.2);

    // 6) Smooth ring highlights
    const focusedRing =
      this.hoverActive && this.focalIndex >= 0 && this.focalIndex < this.itemIds.length
        ? this.iconRingIndex[this.focalIndex]
        : -1;
    const haloBoost = this.targetTimeDilation < 0.99 ? (1 - this.timeDilation) * 0.45 : 0;

    for (let r = 0; r < this.ringCount; r++) {
      const targetHl = clamp(
        (r === focusedRing ? 0.95 : haloBoost) + this.pulseGlow * 0.65,
        0,
        1,
      );
      this.ringHighlight[r] += (targetHl - this.ringHighlight[r]) * Math.min(1, dt * 12);
      if (targetHl === 0 && this.ringHighlight[r] < 0.004) {
        this.ringHighlight[r] = 0;
      }
    }

    // 7) Rebuild final 2.5D Keplerian icon states & ring tracks
    this.rebuildSnapshot();

    // 8) Sleep cleanly when rotation is disabled/zero and all springs have settled
    this.sleeping = !rotating && !springsMoving && !this.hoverActive;
    this.snapshot.sleeping = this.sleeping;
    return this.snapshot;
  }

  public getSnapshot(): OrbitSnapshot {
    return this.snapshot;
  }

  public hitTestIcon(x: number, y: number, extraPaddingPx = 6): OrbitIconState | null {
    if (this.compactMode && this.bloomProgress < 0.25) {
      return null;
    }
    const baseRadius = this.iconSizePx * 0.5;

    // Prioritize focused icon first (zIndex = 60)
    if (this.focalIndex >= 0 && this.focalIndex < this.icons.length) {
      const icon = this.icons[this.focalIndex];
      const r = baseRadius * icon.scale + extraPaddingPx;
      const dx = x - icon.x;
      const dy = y - icon.y;
      if (dx * dx + dy * dy <= r * r) {
        return icon;
      }
    }

    // Among overlapping icons, prefer front-most (highest zIndex) then closest
    let best: OrbitIconState | null = null;
    let bestZ = -Infinity;
    let bestDistSq = Infinity;

    for (let i = 0; i < this.icons.length; i++) {
      const icon = this.icons[i];
      const r = baseRadius * icon.scale + extraPaddingPx;
      const dx = x - icon.x;
      const dy = y - icon.y;
      const dSq = dx * dx + dy * dy;
      if (dSq <= r * r) {
        if (icon.zIndex > bestZ || (icon.zIndex === bestZ && dSq < bestDistSq)) {
          bestZ = icon.zIndex;
          bestDistSq = dSq;
          best = icon;
        }
      }
    }
    return best;
  }

  /**
   * Computes tight `HitShape[]` envelopes in CSS pixels for Windows click-through.
   */
  public computeHitShapes(pad = 14): HitShape[] {
    const shapes: HitShape[] = [];

    // Compact miniature orbital nucleus: single tight circular hover trigger
    if (this.compactMode && this.bloomProgress < 0.25) {
      const compactR = Math.ceil(
        this.orbitRadiusPx * COMPACT_RADIUS_MULT + this.iconSizePx * 0.5 + Math.max(24, pad),
      );
      shapes.push({
        kind: 'circle',
        x: Math.round(this.centerX),
        y: Math.round(this.centerY),
        radius: compactR,
      });
      return shapes;
    }

    const baseRadius = this.iconSizePx * 0.5;

    // 1) Every live icon circle
    for (let i = 0; i < this.icons.length; i++) {
      const icon = this.icons[i];
      shapes.push({
        kind: 'circle',
        x: Math.round(icon.x),
        y: Math.round(icon.y),
        radius: Math.ceil(baseRadius * icon.scale + pad),
      });
    }

    // 2) Orbital ring interior & track corridor so entering the ring triggers
    //    relativistic orbital freeze before clicking any moving planet!
    const outerRing = this.rings[this.rings.length - 1];
    if (outerRing) {
      const coreRadius = Math.ceil(outerRing.ry + pad);
      shapes.push({
        kind: 'circle',
        x: Math.round(this.centerX),
        y: Math.round(this.centerY),
        radius: Math.max(36, coreRadius),
      });

      const samples = this.ringCount > 1 ? 12 : 8;
      const trackRadius = Math.max(24, Math.ceil(baseRadius * 0.85 + pad));
      for (let s = 0; s < samples; s++) {
        const theta = (s / samples) * TWO_PI;
        const px = outerRing.rx * Math.cos(theta);
        const py = outerRing.ry * Math.sin(theta);
        const sx = this.centerX + px * COS_ROLL - py * SIN_ROLL;
        const sy = this.centerY + px * SIN_ROLL + py * COS_ROLL;
        shapes.push({
          kind: 'circle',
          x: Math.round(sx),
          y: Math.round(sy),
          radius: trackRadius,
        });
      }
    }

    return shapes;
  }

  // -------------------------------------------------------------------------
  // Internal Kepler Projection & Springs
  // -------------------------------------------------------------------------

  private ensureCapacity(n: number): void {
    if (n <= this.capacity) return;
    const cap = Math.max(n, this.capacity * 2, 16);
    this.iconRingIndex = this.growInt(this.iconRingIndex, cap);
    this.iconBasePhase = this.growFloat(this.iconBasePhase, cap, 0);
    this.restScreenX = this.growFloat(this.restScreenX, cap, this.centerX);
    this.restScreenY = this.growFloat(this.restScreenY, cap, this.centerY);

    this.visHoverScale = this.growFloat(this.visHoverScale, cap, 1.0);
    this.velHoverScale = this.growFloat(this.velHoverScale, cap, 0.0);
    this.targetHoverScale = this.growFloat(this.targetHoverScale, cap, 1.0);

    this.visHoverWeight = this.growFloat(this.visHoverWeight, cap, 0.0);
    this.velHoverWeight = this.growFloat(this.velHoverWeight, cap, 0.0);
    this.targetHoverWeight = this.growFloat(this.targetHoverWeight, cap, 0.0);

    this.visDeltaAngle = this.growFloat(this.visDeltaAngle, cap, 0.0);
    this.velDeltaAngle = this.growFloat(this.velDeltaAngle, cap, 0.0);
    this.targetDeltaAngle = this.growFloat(this.targetDeltaAngle, cap, 0.0);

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

  private getRingSemiMajor(ringIndex: number, bloom = this.bloomProgress): number {
    const bloomMult = lerp(COMPACT_RADIUS_MULT, 1.0, bloom);
    const ringMult = ringIndex === 0 ? 1.0 : OUTER_RING_MULT;
    return this.orbitRadiusPx * ringMult * bloomMult + this.pulseOffset * (ringIndex === 0 ? 0.65 : 1.0);
  }

  private getMaxOuterSemiMajor(bloom = this.bloomProgress): number {
    return this.getRingSemiMajor(this.ringCount - 1, bloom);
  }

  /**
   * Computes pointer's effective elliptical radius in orbital-plane CSS pixels
   * (inverted through roll tilt and inclination foreshortening).
   */
  private pointerOrbitalRadiusPx(x: number, y: number): number {
    const dx = x - this.centerX;
    const dy = y - this.centerY;
    // Rotate by -rollRad back into un-rolled ellipse frame
    const rx = dx * COS_ROLL + dy * SIN_ROLL;
    const ry = -dx * SIN_ROLL + dy * COS_ROLL;
    const unTiltedY = ry / (SEMI_MINOR_RATIO * COS_INCLINATION);
    return Math.sqrt(rx * rx + unTiltedY * unTiltedY);
  }

  private updateCompactBloom(dt: number, nowMs: number): void {
    if (!this.compactMode) {
      this.bloomActive = true;
      this.bloomOutsideSinceMs = null;
      this.bloomProgress = 1.0;
      this.bloomVel = 0.0;
      return;
    }

    const dx = this.pointerX - this.centerX;
    const dy = this.pointerY - this.centerY;
    const dist = Math.sqrt(dx * dx + dy * dy);
    const compactTrigger = Math.max(
      58,
      this.orbitRadiusPx * COMPACT_RADIUS_MULT + this.iconSizePx * 0.55,
    );

    if (!this.bloomActive) {
      if (this.pointerPresent && dist <= compactTrigger) {
        this.bloomActive = true;
        this.bloomOutsideSinceMs = null;
        this.wake();
      }
    } else {
      const orbDist = this.pointerOrbitalRadiusPx(this.pointerX, this.pointerY);
      const effectiveDist = Math.min(orbDist, dist);
      const keepOpenRadius =
        this.getMaxOuterSemiMajor(1.0) + Math.max(EXIT_RADIUS_PX, OUTER_HALO_MARGIN_PX);
      if (this.pointerPresent && (effectiveDist <= keepOpenRadius || dist <= compactTrigger)) {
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

  private projectKeplerPoint(
    semiMajorA: number,
    meanAnomalyRad: number,
  ): { x: number; y: number; zNorm: number } {
    const E = solveKeplerEccentricAnomaly(meanAnomalyRad, ECCENTRICITY);
    const b = semiMajorA * SEMI_MINOR_RATIO;
    const ox = semiMajorA * Math.cos(E);
    const oy = b * Math.sin(E);

    // 2.5D inclination around X axis, then roll tilt around Z axis
    const px = ox;
    const py = oy * COS_INCLINATION;
    const x = this.centerX + px * COS_ROLL - py * SIN_ROLL;
    const y = this.centerY + px * SIN_ROLL + py * COS_ROLL;
    const zNorm = clamp(Math.sin(E), -1, 1);

    return { x, y, zNorm };
  }

  private recomputeRestingScreenPositions(): void {
    const n = this.itemIds.length;
    for (let i = 0; i < n; i++) {
      const r = this.iconRingIndex[i];
      const a = this.getRingSemiMajor(r);
      const meanAnomaly = this.ringPhase[r] + this.iconBasePhase[i];
      const p = this.projectKeplerPoint(a, meanAnomaly);
      this.restScreenX[i] = p.x;
      this.restScreenY[i] = p.y;
    }
  }

  private updateRelativisticAndHoverState(dt: number, nowMs: number): void {
    const n = this.itemIds.length;
    const collapsed = this.compactMode && this.bloomProgress < 0.65;

    // 1) Nearest resting icon for Schmitt-trigger hover & relativistic freeze
    let bestIdx = -1;
    let bestDistSq = Infinity;
    if (this.pointerPresent && !collapsed) {
      for (let i = 0; i < n; i++) {
        const dx = this.pointerX - this.restScreenX[i];
        const dy = this.pointerY - this.restScreenY[i];
        const dSq = dx * dx + dy * dy;
        if (dSq < bestDistSq) {
          bestDistSq = dSq;
          bestIdx = i;
        }
      }
    }
    const bestDist = Math.sqrt(bestDistSq);

    // 2) Schmitt-trigger hysteresis (R_enter = 42px, R_exit = 76px, 160ms grace) + 5px deadband
    if (n === 0 || collapsed) {
      this.hoverActive = false;
      this.hoverOutsideSinceMs = null;
      this.focalIndex = -1;
    } else if (!this.hoverActive) {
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
          const fdx = this.pointerX - this.restScreenX[this.focalIndex];
          const fdy = this.pointerY - this.restScreenY[this.focalIndex];
          const focalDist = Math.sqrt(fdx * fdx + fdy * fdy);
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

    // 3) Static Star-Chart Rest & Relativistic Hover Time Dilation:
    //    Resting (!hoverActive && outside hotzone): gently damp orbital drift to 0 (0-FPS star-chart!)
    //    Hotzone entered: smoothly ramp orbital drift up, time-dilate toward 0.18 in halo, and freeze at 0.0 over ring/icon.
    const outerA = this.getMaxOuterSemiMajor();
    const orbDist = this.pointerPresent
      ? this.pointerOrbitalRadiusPx(this.pointerX, this.pointerY)
      : Infinity;
    const euclidDist = this.pointerPresent
      ? Math.hypot(this.pointerX - this.centerX, this.pointerY - this.centerY)
      : Infinity;
    const minPointerDist = Math.min(orbDist, euclidDist);
    const hotzoneRadius = outerA + OUTER_HALO_MARGIN_PX + 36;
    const pointerInsideHotzone =
      this.pointerPresent && !collapsed && minPointerDist <= hotzoneRadius;

    if (!this.hoverActive && !pointerInsideHotzone) {
      this.targetRestVelocity = 0.0;
      this.targetTimeDilation = 1.0;
    } else {
      this.targetRestVelocity = 1.0;
      const insideRingOrIcon =
        this.hoverActive ||
        bestDist <= ENTER_RADIUS_PX + 6 ||
        orbDist <= outerA + FREEZE_RING_MARGIN_PX;

      if (insideRingOrIcon) {
        this.targetTimeDilation = 0.0;
      } else {
        const haloStart = outerA + FREEZE_RING_MARGIN_PX;
        const haloSpan = Math.max(1, hotzoneRadius - haloStart);
        const haloT = clamp((minPointerDist - haloStart) / haloSpan, 0, 1);
        this.targetTimeDilation = lerp(OUTER_HALO_DILATION, 1.0, haloT);
      }
    }

    if (this.reduceMotion) {
      this.restVelocityScale = this.targetRestVelocity;
      this.restVelocityVel = 0;
      this.timeDilation = this.targetTimeDilation;
      this.timeDilationVel = 0;
    } else {
      const restOmega = this.targetRestVelocity > this.restVelocityScale ? 12 : 7.5;
      const [nr, nrv] = stepCriticallyDampedSpring(
        this.restVelocityScale,
        this.restVelocityVel,
        this.targetRestVelocity,
        restOmega,
        dt,
      );
      this.restVelocityScale = clamp(nr, 0, 1);
      this.restVelocityVel = nrv;
      if (
        this.targetRestVelocity === 0 &&
        this.restVelocityScale < 0.002 &&
        Math.abs(this.restVelocityVel) < 0.01
      ) {
        this.restVelocityScale = 0;
        this.restVelocityVel = 0;
      } else if (
        Math.abs(this.restVelocityScale - this.targetRestVelocity) < 1e-4 &&
        Math.abs(this.restVelocityVel) < 1e-3
      ) {
        this.restVelocityScale = this.targetRestVelocity;
        this.restVelocityVel = 0;
      }

      const [nd, nv] = stepCriticallyDampedSpring(
        this.timeDilation,
        this.timeDilationVel,
        this.targetTimeDilation,
        16,
        dt,
      );
      this.timeDilation = clamp(nd, 0, 1);
      this.timeDilationVel = nv;
      if (this.targetTimeDilation === 0 && this.timeDilation < 0.002) {
        this.timeDilation = 0;
        this.timeDilationVel = 0;
      } else if (
        Math.abs(this.timeDilation - this.targetTimeDilation) < 1e-4 &&
        Math.abs(this.timeDilationVel) < 1e-3
      ) {
        this.timeDilation = this.targetTimeDilation;
        this.timeDilationVel = 0;
      }
    }

    // 4) Gaussian Hover Magnification + Angular Neighbor Repulsion (same ring)
    const mag = Math.max(0, this.hoverScale - 1.0);
    const hasFocus = this.hoverActive && this.focalIndex >= 0 && this.focalIndex < n;

    if (hasFocus && mag > 1e-4) {
      const focalRing = this.iconRingIndex[this.focalIndex];
      const focalPhase = this.iconBasePhase[this.focalIndex];
      const ringN = Math.max(1, this.ringItemCounts[focalRing]);
      const nominalSpacingRad = TWO_PI / ringN;
      const sigmaRad = Math.max(0.42, nominalSpacingRad * 1.15);
      const invTwoSigmaSq = 1 / (2 * sigmaRad * sigmaRad);
      const invSqrt2Sigma = 1 / (SQRT_2 * sigmaRad);
      // Angular repulsion amplitude scales gently with hoverScale & ring density
      const repulsionAmp = clamp(mag * nominalSpacingRad * 0.42, 0.10, 0.34);

      for (let i = 0; i < n; i++) {
        if (this.iconRingIndex[i] === focalRing) {
          const dTheta = wrapAnglePi(this.iconBasePhase[i] - focalPhase);
          const gauss = Math.exp(-(dTheta * dTheta) * invTwoSigmaSq);
          // Smooth taper near the antipode (±pi) so opposite planets never pinch at the seam
          const seamTaper = 1 - Math.pow(Math.abs(dTheta) / Math.PI, 4);

          this.targetHoverScale[i] = 1.0 + mag * gauss;
          this.targetHoverWeight[i] = gauss;
          // erf(0) === 0 => focused icon stays pinned directly beneath cursor!
          this.targetDeltaAngle[i] =
            repulsionAmp * fastErf(dTheta * invSqrt2Sigma) * seamTaper;
        } else {
          this.targetHoverScale[i] = 1.0;
          this.targetHoverWeight[i] = 0.0;
          this.targetDeltaAngle[i] = 0.0;
        }
      }
    } else {
      for (let i = 0; i < n; i++) {
        this.targetHoverScale[i] = 1.0;
        this.targetHoverWeight[i] = 0.0;
        this.targetDeltaAngle[i] = 0.0;
      }
    }

    // 5) Critically-damped spring integration (omega_n = 22 rad/s)
    const omega = 22;
    const e = Math.exp(-omega * dt);

    for (let i = 0; i < n; i++) {
      // Scale
      {
        const x0 = this.visHoverScale[i] - this.targetHoverScale[i];
        const v0 = this.velHoverScale[i];
        const k = v0 + omega * x0;
        this.visHoverScale[i] = this.targetHoverScale[i] + (x0 + k * dt) * e;
        this.velHoverScale[i] = (v0 - omega * k * dt) * e;
      }
      // HoverWeight
      {
        const x0 = this.visHoverWeight[i] - this.targetHoverWeight[i];
        const v0 = this.velHoverWeight[i];
        const k = v0 + omega * x0;
        this.visHoverWeight[i] = clamp(
          this.targetHoverWeight[i] + (x0 + k * dt) * e,
          0,
          1,
        );
        this.velHoverWeight[i] = (v0 - omega * k * dt) * e;
      }
      // Angular neighbor repulsion
      {
        const x0 = this.visDeltaAngle[i] - this.targetDeltaAngle[i];
        const v0 = this.velDeltaAngle[i];
        const k = v0 + omega * x0;
        this.visDeltaAngle[i] = this.targetDeltaAngle[i] + (x0 + k * dt) * e;
        this.velDeltaAngle[i] = (v0 - omega * k * dt) * e;
      }
    }
  }

  private areSpringsMoving(): boolean {
    const targetBloom = this.compactMode ? (this.bloomActive ? 1.0 : 0.0) : 1.0;
    if (
      Math.abs(this.bloomProgress - targetBloom) > 1e-3 ||
      Math.abs(this.bloomVel) > 1e-3 ||
      Math.abs(this.restVelocityScale - this.targetRestVelocity) > 1e-3 ||
      Math.abs(this.restVelocityVel) > 1e-3 ||
      Math.abs(this.timeDilation - this.targetTimeDilation) > 1e-3 ||
      Math.abs(this.timeDilationVel) > 1e-3 ||
      Math.abs(this.pulseOffset) > 0.02 ||
      Math.abs(this.pulseVel) > 0.05 ||
      this.pulseGlow > 0.005
    ) {
      return true;
    }

    const n = this.itemIds.length;
    for (let i = 0; i < n; i++) {
      if (
        Math.abs(this.visHoverScale[i] - this.targetHoverScale[i]) > 1e-3 ||
        Math.abs(this.velHoverScale[i]) > 1e-2 ||
        Math.abs(this.visHoverWeight[i] - this.targetHoverWeight[i]) > 1e-3 ||
        Math.abs(this.visDeltaAngle[i] - this.targetDeltaAngle[i]) > 1e-3
      ) {
        return true;
      }
    }
    return false;
  }

  private rebuildSnapshot(): void {
    const n = this.itemIds.length;
    const bloom = this.bloomProgress;

    // 1) Ring ellipse tracks
    for (let r = 0; r < this.ringCount; r++) {
      const a = this.getRingSemiMajor(r, bloom);
      const track = this.rings[r];
      track.rx = a;
      track.ry = a * SEMI_MINOR_RATIO * COS_INCLINATION;
      track.rollRad = ROLL_RAD;
      track.inclinationRad = INCLINATION_RAD;
      track.highlight = this.ringHighlight[r];
    }

    // 2) Live 2.5D depth-sorted icon states
    const bloomScale = lerp(0.46, 1.0, bloom);
    const bloomOpacity = this.compactMode ? lerp(0.42, 1.0, bloom) : 1.0;

    for (let i = 0; i < n; i++) {
      const r = this.iconRingIndex[i];
      const a = this.getRingSemiMajor(r, bloom);
      const liveMeanAnomaly =
        this.ringPhase[r] + this.iconBasePhase[i] + this.visDeltaAngle[i];

      const p = this.projectKeplerPoint(a, liveMeanAnomaly);
      const hoverW = this.visHoverWeight[i];
      const isFocused = this.hoverActive && i === this.focalIndex;

      // 2.5D depth cues smoothly level to 1.0 when hovered
      const depthT = (p.zNorm + 1) * 0.5; // [0 back .. 1 front]
      const depthScale = lerp(0.84 + 0.30 * depthT, 1.0, hoverW);
      const depthOpacity = lerp(0.72 + 0.28 * depthT, 1.0, hoverW);

      const icon = this.icons[i];
      icon.ringIndex = r;
      icon.x = p.x;
      icon.y = p.y;
      icon.zNorm = p.zNorm;
      icon.zIndex = isFocused ? 60 : Math.round(20 + 15 * p.zNorm);
      icon.scale = bloomScale * depthScale * this.visHoverScale[i];
      icon.opacity = clamp(bloomOpacity * depthOpacity, 0, 1);
      icon.hoverWeight = hoverW;
      icon.isFocused = isFocused;
    }

    this.snapshot.center.x = this.centerX;
    this.snapshot.center.y = this.centerY;
    this.snapshot.focalIndex = this.hoverActive ? this.focalIndex : -1;
    this.snapshot.hoverActive = this.hoverActive;
    this.snapshot.timeDilation = this.timeDilation;
    this.snapshot.bloomProgress = this.bloomProgress;
  }
}
