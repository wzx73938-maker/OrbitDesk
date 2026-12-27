/**
 * OrbitDesk 120Hz Fixed-Timestep Verlet Catenary Rope Solver
 *
 * Pure zero-allocation Float32Array physics kernel:
 *  - Fixed timestep dt = 1/120s, clamped dtFrame <= 0.05s, max 4 substeps
 *  - Supports dual-pin top catenary suspension & single-pin corner hanging mode
 *  - 8 Gauss-Seidel distance + soft bending relaxation iterations per substep
 *  - Deterministic 2D Simplex natural gust ambient breeze
 *  - Mouse-cursor plucking velocity impulse (x_prev -= dv * dt), smoothly
 *    attenuated near the actively hovered focal icon for rock-steady clicking
 *  - Weighted pendant secondary pendulum rotation (theta_i clamped to ±30°),
 *    smoothly leveling upright to 0° when hovered
 *  - Computes both resting equilibrium curve (for zero-fleeing fisheye) and
 *    live arc-length lookup tables
 *  - Automatic kinetic energy sleep (0% CPU when settled with no hover/wind)
 */

export interface Point2D {
  x: number;
  y: number;
}

export interface SampledCurvePoint {
  x: number;
  y: number;
  /** Unit tangent along increasing arc length */
  tx: number;
  ty: number;
  /** Unit outward/downward normal perpendicular to tangent */
  nx: number;
  ny: number;
}

export interface CurveProjection {
  arcS: number;
  dist: number;
  x: number;
  y: number;
  /** Normalized parameter [0..1] */
  t: number;
}

export interface RopeSolverConfig {
  /** Number of Verlet nodes (default: 24) */
  nodeCount?: number;
  /** 1 anchor = single-pin hanging cord; 2 anchors = dual-pin catenary rope */
  anchors: Point2D[];
  /** Catenary sag: <= 1.2 treated as ratio of span (default 0.18), > 1.2 treated as pixels */
  ropeSag?: number;
  /** Rope length in px when using single-pin corner mode (default: 340) */
  singlePinLengthPx?: number;
  /** Gravity (auto-normalized: <=3 => G multiplier, <=50 => m/s^2*100, >50 => px/s^2; default 980) */
  gravity?: number;
  /** Damping (auto-normalized: >0.5 => retention factor [0.9..0.999], <=0.5 => drag ratio; default 0.988) */
  damping?: number;
  /** Bending/constraint stiffness [0.1..1.0] (default: 0.85) */
  stiffness?: number;
  /** Ambient wind gust amplitude (<=2.5 treated as normalized [0..1], >2.5 as px/s^2; default 0.28) */
  swayAmplitude?: number;
  /** Number of hanging pendant items */
  itemCount: number;
  /** Reduce-motion accessibility flag */
  reduceMotion?: boolean;
}

export const ROPE_FIXED_DT = 1 / 120;
export const ROPE_MAX_FRAME_DT = 0.05;
export const ROPE_MAX_SUBSTEPS = 4;
export const ROPE_RELAX_ITERATIONS = 8;
export const MAX_PENDANT_ANGLE_RAD = Math.PI / 6; // ±30°

const SLEEP_KE_THRESHOLD = 0.015;
const SLEEP_SETTLE_SEC = 0.55;

function clamp(v: number, min: number, max: number): number {
  return v < min ? min : v > max ? max : v;
}

/**
 * Normalizes gravity whether configured as G-multiplier (1.0), m/s² (9.8), or px/s² (980).
 */
function normalizeGravityPx(g: number | undefined): number {
  if (g === undefined || !Number.isFinite(g)) return 980;
  if (g <= 0) return 0;
  if (g <= 3.0) return g * 980;
  if (g <= 50.0) return g * 100;
  return clamp(g, 0, 4000);
}

/**
 * Normalizes damping to per-120Hz-step velocity retention factor in [0.92, 0.998].
 */
function normalizeDampingRetention(d: number | undefined): number {
  if (d === undefined || !Number.isFinite(d)) return 0.988;
  if (d > 0.5) return clamp(d, 0.90, 0.998);
  return clamp(1 - d * 0.08, 0.92, 0.998);
}

/**
 * Normalizes wind sway amplitude to px/s² acceleration scale.
 */
function normalizeWindForcePx(sway: number | undefined): number {
  if (sway === undefined || !Number.isFinite(sway)) return 28;
  if (sway <= 0) return 0;
  if (sway <= 2.5) return sway * 95;
  return clamp(sway, 0, 320);
}

// ---------------------------------------------------------------------------
// Fast Deterministic 2D Gradient Noise (for natural organic wind gusts)
// ---------------------------------------------------------------------------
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

function gustField2D(x: number, y: number, t: number): number {
  const n1 = smoothNoise2D(x * 0.0042 + t * 0.42, y * 0.0042 - t * 0.19);
  const n2 = smoothNoise2D(x * 0.0095 - t * 0.78 + 11.3, y * 0.0085 + t * 0.34);
  const gustEnvelope = 0.58 + 0.42 * Math.sin(t * 0.67 + 0.4) * Math.sin(t * 0.29 + 1.8);
  return (n1 * 0.68 + n2 * 0.32) * gustEnvelope;
}

export class RopeSolver {
  public readonly nodeCount: number;

  // Flat Float32Array Verlet node buffers
  public readonly x: Float32Array;
  public readonly y: Float32Array;
  public readonly prevX: Float32Array;
  public readonly prevY: Float32Array;
  public readonly invMass: Float32Array;

  // Un-expanded resting catenary equilibrium curve (for zero-fleeing fisheye!)
  public readonly restX: Float32Array;
  public readonly restY: Float32Array;

  // Cumulative arc-length lookup tables
  public readonly cumLen: Float32Array;
  public readonly restCumLen: Float32Array;

  // Interleaved canvas polyline buffer [x0, y0, x1, y1, ...]
  public readonly polyline: Float32Array;

  // Secondary weighted pendant pendulum states
  public pendantTheta: Float32Array = new Float32Array(0);
  public pendantOmega: Float32Array = new Float32Array(0);
  private pendantPrevAnchorX: Float32Array = new Float32Array(0);
  private pendantPrevAnchorY: Float32Array = new Float32Array(0);
  private pendantInitialized: Uint8Array = new Uint8Array(0);

  private anchors: Point2D[] = [];
  private isDualPin = true;
  private ropeSag: number;
  private singlePinLengthPx: number;
  private segmentLen = 20;
  private totalRestArcLen = 0;
  private totalLiveArcLen = 0;

  private gravityPx: number;
  private dampingRetention: number;
  private stiffness: number;
  private windForcePx: number;
  private reduceMotion: boolean;
  private ambientBreezeEnabled = true;

  private itemCount = 0;
  private itemCapacity = 0;

  private accumulator = 0;
  private simTime = 0;
  private kineticEnergy = 0;
  private calmElapsed = 0;
  private sleeping = false;

  constructor(config: RopeSolverConfig) {
    this.nodeCount = Math.max(8, Math.min(64, (config.nodeCount ?? 24) | 0));

    this.x = new Float32Array(this.nodeCount);
    this.y = new Float32Array(this.nodeCount);
    this.prevX = new Float32Array(this.nodeCount);
    this.prevY = new Float32Array(this.nodeCount);
    this.invMass = new Float32Array(this.nodeCount);

    this.restX = new Float32Array(this.nodeCount);
    this.restY = new Float32Array(this.nodeCount);

    this.cumLen = new Float32Array(this.nodeCount);
    this.restCumLen = new Float32Array(this.nodeCount);
    this.polyline = new Float32Array(this.nodeCount * 2);

    this.ropeSag = config.ropeSag ?? 0.18;
    this.singlePinLengthPx = Math.max(80, config.singlePinLengthPx ?? 340);
    this.gravityPx = normalizeGravityPx(config.gravity);
    this.dampingRetention = normalizeDampingRetention(config.damping);
    this.stiffness = clamp(config.stiffness ?? 0.85, 0.1, 1.0);
    this.windForcePx = normalizeWindForcePx(config.swayAmplitude);
    this.reduceMotion = config.reduceMotion ?? false;

    this.setItemCount(config.itemCount);
    this.setAnchors(config.anchors, true);
  }

  // -------------------------------------------------------------------------
  // Configuration & Lifecycle
  // -------------------------------------------------------------------------

  public getAnchors(): readonly Point2D[] {
    return this.anchors;
  }

  public getTotalRestArcLength(): number {
    return this.totalRestArcLen;
  }

  public getTotalLiveArcLength(): number {
    return this.totalLiveArcLen;
  }

  public isSleeping(): boolean {
    return this.sleeping;
  }

  public getKineticEnergy(): number {
    return this.kineticEnergy;
  }

  public wake(): void {
    this.sleeping = false;
    this.calmElapsed = 0;
  }

  public setAmbientBreezeEnabled(enabled: boolean): void {
    if (this.ambientBreezeEnabled === enabled) return;
    this.ambientBreezeEnabled = enabled;
    if (enabled && !this.reduceMotion && this.windForcePx > 0.1) {
      this.wake();
    }
  }

  public setReduceMotion(reduce: boolean): void {
    this.reduceMotion = reduce;
    if (!reduce && this.windForcePx > 0.1) {
      this.wake();
    }
  }

  public setPhysicsParams(params: {
    gravity?: number;
    damping?: number;
    stiffness?: number;
    swayAmplitude?: number;
    ropeSag?: number;
    singlePinLengthPx?: number;
  }): void {
    let geometryChanged = false;
    if (params.gravity !== undefined) {
      this.gravityPx = normalizeGravityPx(params.gravity);
    }
    if (params.damping !== undefined) {
      this.dampingRetention = normalizeDampingRetention(params.damping);
    }
    if (params.stiffness !== undefined) {
      this.stiffness = clamp(params.stiffness, 0.1, 1.0);
    }
    if (params.swayAmplitude !== undefined) {
      this.windForcePx = normalizeWindForcePx(params.swayAmplitude);
    }
    if (params.ropeSag !== undefined && Math.abs(params.ropeSag - this.ropeSag) > 1e-4) {
      this.ropeSag = params.ropeSag;
      geometryChanged = true;
    }
    if (
      params.singlePinLengthPx !== undefined &&
      Math.abs(params.singlePinLengthPx - this.singlePinLengthPx) > 0.5
    ) {
      this.singlePinLengthPx = Math.max(80, params.singlePinLengthPx);
      geometryChanged = true;
    }

    if (geometryChanged) {
      this.recomputeGeometryAndRestCurve(false);
    }
    this.wake();
  }

  public setItemCount(count: number): void {
    const n = Math.max(0, count | 0);
    if (n > this.itemCapacity) {
      const nextCap = Math.max(n, this.itemCapacity * 2, 16);
      this.pendantTheta = this.growFloat32(this.pendantTheta, nextCap);
      this.pendantOmega = this.growFloat32(this.pendantOmega, nextCap);
      this.pendantPrevAnchorX = this.growFloat32(this.pendantPrevAnchorX, nextCap);
      this.pendantPrevAnchorY = this.growFloat32(this.pendantPrevAnchorY, nextCap);
      const nextInit = new Uint8Array(nextCap);
      nextInit.set(this.pendantInitialized);
      this.pendantInitialized = nextInit;
      this.itemCapacity = nextCap;
    }
    for (let i = this.itemCount; i < n; i++) {
      this.pendantTheta[i] = 0;
      this.pendantOmega[i] = 0;
      this.pendantInitialized[i] = 0;
    }
    this.itemCount = n;
  }

  public setAnchors(anchors: Point2D[], snapToRest = false): void {
    const sanitized: Point2D[] =
      anchors.length === 0
        ? [
            { x: 160, y: 36 },
            { x: 680, y: 36 },
          ]
        : anchors.slice(0, 2).map((p) => ({ x: p.x, y: p.y }));

    const topologyChanged =
      sanitized.length !== this.anchors.length ||
      this.anchors.length === 0;

    this.anchors = sanitized;
    this.isDualPin = sanitized.length >= 2;
    this.recomputeGeometryAndRestCurve(snapToRest || topologyChanged);
    this.wake();
  }

  // -------------------------------------------------------------------------
  // Interactive Plucking
  // -------------------------------------------------------------------------

  /**
   * Injects a Verlet velocity impulse (`prevX -= dvx * dt`) into nearby rope nodes.
   * Smoothly attenuates the pluck near `focalArcS` when hovering so clicking an
   * icon feels rock-steady while sweeping across the rope plucks it delightfully!
   */
  public applyPointerPluck(
    px: number,
    py: number,
    vx: number,
    vy: number,
    focalArcS: number | null,
    hoverActive: boolean,
  ): void {
    const speed = Math.hypot(vx, vy);
    if (speed < 18) return;

    const motionMul = this.reduceMotion ? 0.25 : 1.0;
    const pluckRadius = 62;
    const pluckRadiusSq = pluckRadius * pluckRadius;
    const maxImpulseVel = 340 * motionMul;

    const clampedSpeed = Math.min(speed, 1800);
    const scale = (clampedSpeed / speed) * 0.22 * motionMul;
    let impX = vx * scale;
    let impY = vy * scale;
    const impMag = Math.hypot(impX, impY);
    if (impMag > maxImpulseVel) {
      const k = maxImpulseVel / impMag;
      impX *= k;
      impY *= k;
    }

    let touched = false;
    const n = this.nodeCount;
    for (let i = 0; i < n; i++) {
      if (this.invMass[i] === 0) continue;

      const dx = this.x[i] - px;
      const dy = this.y[i] - py;
      const d2 = dx * dx + dy * dy;
      if (d2 >= pluckRadiusSq) continue;

      const distRatio = Math.sqrt(d2) / pluckRadius;
      let weight = (1 - distRatio) * (1 - distRatio);

      // Smoothly attenuate pluck impulse near the actively hovered focal icon
      if (hoverActive && focalArcS !== null) {
        const arcDelta = this.cumLen[i] - focalArcS;
        const focusMask = Math.exp(-(arcDelta * arcDelta) / (2 * 68 * 68));
        weight *= 1 - 0.92 * focusMask;
      }

      if (weight > 0.005) {
        this.prevX[i] -= impX * weight * ROPE_FIXED_DT;
        this.prevY[i] -= impY * weight * ROPE_FIXED_DT;
        touched = true;
      }
    }

    if (touched) {
      this.wake();
    }
  }

  /**
   * Injects a direct localized Verlet velocity impulse along the rope centered
   * at live arc-length coordinate `arcS` (e.g. tactile icon click / hover tap).
   */
  public applyArcImpulse(
    arcS: number,
    dvx: number,
    dvy: number,
    itemIndex = -1,
    radiusPx = 78,
  ): void {
    const motionMul = this.reduceMotion ? 0.25 : 1.0;
    const maxMag = 420 * motionMul;
    let ix = dvx * motionMul;
    let iy = dvy * motionMul;
    const mag = Math.hypot(ix, iy);
    if (mag < 1e-3) return;
    if (mag > maxMag) {
      const s = maxMag / mag;
      ix *= s;
      iy *= s;
    }

    const invTwoR2 = 1 / (2 * radiusPx * radiusPx);
    let touched = false;
    for (let i = 0; i < this.nodeCount; i++) {
      if (this.invMass[i] === 0) continue;
      const ds = this.cumLen[i] - arcS;
      const w = Math.exp(-(ds * ds) * invTwoR2);
      if (w > 0.01) {
        this.prevX[i] -= ix * w * ROPE_FIXED_DT;
        this.prevY[i] -= iy * w * ROPE_FIXED_DT;
        touched = true;
      }
    }

    if (itemIndex >= 0 && itemIndex < this.itemCount) {
      this.pendantOmega[itemIndex] += clamp((ix * 0.004 + iy * 0.0012), -2.4, 2.4);
      touched = true;
    }

    if (touched) {
      this.wake();
    }
  }

  // -------------------------------------------------------------------------
  // Fixed-Timestep Verlet Integration (120Hz)
  // -------------------------------------------------------------------------

  /**
   * Advances Verlet rope simulation using a 120Hz fixed-timestep accumulator
   * (clamped frame dt <= 0.05s, max 4 substeps).
   * Pass `externalActive = true` while fisheye/hover is active to prevent sleep.
   */
  public step(dtFrameSec: number, externalActive = false): void {
    const breezeActive =
      this.ambientBreezeEnabled && !this.reduceMotion && this.windForcePx > 0.1;

    if (this.sleeping) {
      if (breezeActive || externalActive) {
        this.wake();
      } else {
        return;
      }
    }

    const dtClamped = Math.min(ROPE_MAX_FRAME_DT, Math.max(0, dtFrameSec));
    this.accumulator += dtClamped;

    let substeps = 0;
    while (this.accumulator >= ROPE_FIXED_DT && substeps < ROPE_MAX_SUBSTEPS) {
      this.stepFixed(breezeActive);
      this.accumulator -= ROPE_FIXED_DT;
      substeps++;
    }

    // Drop excess backlog if tab was backgrounded so physics never spirals
    if (this.accumulator > ROPE_FIXED_DT * ROPE_MAX_SUBSTEPS) {
      this.accumulator = 0;
    }

    if (substeps > 0) {
      this.updateLiveArcLengthsAndPolyline();
    }

    // Automatic kinetic energy sleep when settled and no breeze/hover active
    if (!breezeActive && !externalActive && this.kineticEnergy < SLEEP_KE_THRESHOLD) {
      this.calmElapsed += dtClamped;
      if (this.calmElapsed >= SLEEP_SETTLE_SEC) {
        this.sleeping = true;
        this.accumulator = 0;
      }
    } else {
      this.calmElapsed = 0;
    }
  }

  /**
   * Advances each item's weighted secondary pendulum rotation (theta_i clamped ±30°),
   * driven by rope attachment horizontal acceleration + tangent tilt + gentle breeze,
   * and smoothly leveling upright to 0° as `hoverWeight -> 1`.
   */
  public stepPendants(
    dtSec: number,
    anchorXs: Float32Array,
    anchorYs: Float32Array,
    tangentXs: Float32Array,
    tangentYs: Float32Array,
    hoverWeights: Float32Array,
    count: number,
  ): void {
    if (this.sleeping && count > 0) return;

    const dt = Math.min(ROPE_MAX_FRAME_DT, Math.max(0.001, dtSec));
    const invDtSq = 1 / (dt * dt);
    const pendulumLengthPx = 38;
    const gravityOverL = Math.max(4, this.gravityPx / pendulumLengthPx);
    const angDamping = 5.8;
    const breezeActive =
      this.ambientBreezeEnabled && !this.reduceMotion && this.windForcePx > 0.1;

    let pendantKE = 0;

    for (let i = 0; i < count; i++) {
      const ax = anchorXs[i];
      const ay = anchorYs[i];

      if (!this.pendantInitialized[i]) {
        this.pendantPrevAnchorX[i] = ax;
        this.pendantPrevAnchorY[i] = ay;
        this.pendantInitialized[i] = 1;
        this.pendantTheta[i] = 0;
        this.pendantOmega[i] = 0;
        continue;
      }

      // Attachment point acceleration coupled into pendulum pivot
      const dx = ax - this.pendantPrevAnchorX[i];
      const dy = ay - this.pendantPrevAnchorY[i];
      this.pendantPrevAnchorX[i] = ax;
      this.pendantPrevAnchorY[i] = ay;

      const accelX = clamp(dx * invDtSq * 0.08, -1400, 1400);
      const hoverW = clamp(hoverWeights[i] ?? 0, 0, 1);

      // Subtle rest-slope coupling so pendants feel naturally hung from the catenary
      const slopeAngle = Math.atan2(tangentYs[i], Math.max(0.25, Math.abs(tangentXs[i])));
      const restTilt = clamp(slopeAngle * 0.22, -0.22, 0.22) * (1 - hoverW);

      const windTorque = breezeActive
        ? gustField2D(ax, ay + 24, this.simTime + i * 0.17) *
          (this.windForcePx / pendulumLengthPx) *
          0.32 *
          (1 - hoverW * 0.95)
        : 0;

      let theta = this.pendantTheta[i];
      let omega = this.pendantOmega[i];

      // Restoring torque + extra upright-leveling spring when hovered!
      const uprightSpring = hoverW * 42.0;
      const pivotTorque = -(accelX / pendulumLengthPx) * Math.cos(theta) * (1 - hoverW * 0.9);
      const alpha =
        -gravityOverL * Math.sin(theta - restTilt) -
        uprightSpring * theta -
        (angDamping + hoverW * 8.0) * omega +
        pivotTorque +
        windTorque +
        clamp(dy * 0.002, -0.5, 0.5);

      omega += alpha * dt;
      theta += omega * dt;

      // Hard physical clamp to ±30° (±pi/6)
      if (theta > MAX_PENDANT_ANGLE_RAD) {
        theta = MAX_PENDANT_ANGLE_RAD;
        if (omega > 0) omega *= -0.25;
      } else if (theta < -MAX_PENDANT_ANGLE_RAD) {
        theta = -MAX_PENDANT_ANGLE_RAD;
        if (omega < 0) omega *= -0.25;
      }

      this.pendantTheta[i] = theta;
      this.pendantOmega[i] = omega;
      pendantKE += omega * omega * 0.2;
    }

    this.kineticEnergy += pendantKE;
  }

  // -------------------------------------------------------------------------
  // Arc-Length Sampling & Resting Curve Projection
  // -------------------------------------------------------------------------

  public sampleLiveAtArc(s: number, out: SampledCurvePoint): SampledCurvePoint {
    return this.sampleCurveAtArc(this.x, this.y, this.cumLen, this.totalLiveArcLen, s, out);
  }

  public sampleRestAtArc(s: number, out: SampledCurvePoint): SampledCurvePoint {
    return this.sampleCurveAtArc(
      this.restX,
      this.restY,
      this.restCumLen,
      this.totalRestArcLen,
      s,
      out,
    );
  }

  /**
   * Projects screen point `(px, py)` onto the UN-EXPANDED resting catenary polyline.
   * Zero allocations; exact piecewise-linear closest point.
   */
  public projectPointOntoRestCurve(px: number, py: number, out?: CurveProjection): CurveProjection {
    const res: CurveProjection = out ?? { arcS: 0, dist: Infinity, x: 0, y: 0, t: 0 };
    const n = this.nodeCount;
    const rx = this.restX;
    const ry = this.restY;
    const rLen = this.restCumLen;

    let bestDistSq = Infinity;
    let bestArcS = 0;
    let bestX = rx[0];
    let bestY = ry[0];

    for (let i = 0; i < n - 1; i++) {
      const ax = rx[i];
      const ay = ry[i];
      const bx = rx[i + 1];
      const by = ry[i + 1];
      const abx = bx - ax;
      const aby = by - ay;
      const abLenSq = abx * abx + aby * aby;

      let u = 0;
      if (abLenSq > 1e-6) {
        u = ((px - ax) * abx + (py - ay) * aby) / abLenSq;
        if (u < 0) u = 0;
        else if (u > 1) u = 1;
      }

      const cx = ax + abx * u;
      const cy = ay + aby * u;
      const dx = px - cx;
      const dy = py - cy;
      const dSq = dx * dx + dy * dy;

      if (dSq < bestDistSq) {
        bestDistSq = dSq;
        bestX = cx;
        bestY = cy;
        bestArcS = rLen[i] + (rLen[i + 1] - rLen[i]) * u;
      }
    }

    res.arcS = bestArcS;
    res.dist = Math.sqrt(bestDistSq);
    res.x = bestX;
    res.y = bestY;
    res.t = this.totalRestArcLen > 1e-4 ? bestArcS / this.totalRestArcLen : 0;
    return res;
  }

  // -------------------------------------------------------------------------
  // Internal Verlet Step & Catenary Geometry
  // -------------------------------------------------------------------------

  private stepFixed(breezeActive: boolean): void {
    const n = this.nodeCount;
    const dt = ROPE_FIXED_DT;
    const dtSq = dt * dt;
    const damp = this.dampingRetention;
    const grav = this.gravityPx;
    const windAmp = breezeActive ? this.windForcePx : 0;
    const x = this.x;
    const y = this.y;
    const px = this.prevX;
    const py = this.prevY;
    const invM = this.invMass;

    this.simTime += dt;
    const t = this.simTime;

    // 1) Verlet velocity integration + gravity + organic 2D gust breeze
    let ke = 0;
    for (let i = 0; i < n; i++) {
      if (invM[i] === 0) continue;

      const vx = (x[i] - px[i]) * damp;
      const vy = (y[i] - py[i]) * damp;
      ke += vx * vx + vy * vy;

      px[i] = x[i];
      py[i] = y[i];

      let ax = 0;
      let ay = grav;
      if (windAmp > 0) {
        const gust = gustField2D(x[i], y[i], t);
        ax += gust * windAmp;
        // Subtle vertical thermal lift so the rope breathes in 2D
        ay += gustField2D(x[i] + 47.2, y[i] - 31.8, t * 0.85) * windAmp * 0.22;
      }

      x[i] += vx + ax * dtSq;
      y[i] += vy + ay * dtSq;
    }

    // 2) 8 Gauss-Seidel distance + soft bending relaxation iterations
    const segLen = this.segmentLen;
    const bendTargetLen = segLen * 1.992;
    const bendWeight = 0.08 * this.stiffness;
    const stretchWeight = 0.72 + 0.28 * this.stiffness;

    const a0 = this.anchors[0];
    const a1 = this.isDualPin ? this.anchors[1] : null;

    for (let iter = 0; iter < ROPE_RELAX_ITERATIONS; iter++) {
      // Pin enforcement
      x[0] = a0.x;
      y[0] = a0.y;
      if (a1) {
        x[n - 1] = a1.x;
        y[n - 1] = a1.y;
      }

      // Alternating sweep direction reduces Gauss-Seidel directional bias
      const forward = (iter & 1) === 0;
      if (forward) {
        for (let i = 0; i < n - 1; i++) {
          this.solveDistanceConstraint(i, i + 1, segLen, stretchWeight);
        }
      } else {
        for (let i = n - 2; i >= 0; i--) {
          this.solveDistanceConstraint(i, i + 1, segLen, stretchWeight);
        }
      }

      // Soft bending constraint across (i - 1, i + 1) eliminates sharp kinks
      for (let i = 1; i < n - 1; i++) {
        this.solveDistanceConstraint(i - 1, i + 1, bendTargetLen, bendWeight);
      }
    }

    // Final pin lock
    x[0] = a0.x;
    y[0] = a0.y;
    px[0] = a0.x;
    py[0] = a0.y;
    if (a1) {
      x[n - 1] = a1.x;
      y[n - 1] = a1.y;
      px[n - 1] = a1.x;
      py[n - 1] = a1.y;
    }

    this.kineticEnergy = ke;
  }

  private solveDistanceConstraint(
    i: number,
    j: number,
    targetDist: number,
    weight: number,
  ): void {
    const w1 = this.invMass[i];
    const w2 = this.invMass[j];
    const wSum = w1 + w2;
    if (wSum === 0) return;

    const dx = this.x[j] - this.x[i];
    const dy = this.y[j] - this.y[i];
    const dist = Math.hypot(dx, dy);
    if (dist < 1e-6) return;

    const diff = ((dist - targetDist) / dist) * weight;
    const corrX = dx * diff;
    const corrY = dy * diff;

    const r1 = w1 / wSum;
    const r2 = w2 / wSum;

    this.x[i] += corrX * r1;
    this.y[i] += corrY * r1;
    this.x[j] -= corrX * r2;
    this.y[j] -= corrY * r2;
  }

  private recomputeGeometryAndRestCurve(snapLiveNodes: boolean): void {
    const n = this.nodeCount;
    const a0 = this.anchors[0];

    this.invMass.fill(1);
    this.invMass[0] = 0;

    if (this.isDualPin && this.anchors.length >= 2) {
      const a1 = this.anchors[1];
      this.invMass[n - 1] = 0;

      const dx = a1.x - a0.x;
      const dy = a1.y - a0.y;
      const span = Math.max(40, Math.hypot(dx, dy));
      const sagPx =
        this.ropeSag <= 1.2
          ? span * clamp(this.ropeSag, 0.02, 0.85)
          : clamp(this.ropeSag, 8, span * 0.85);

      // Parabolic catenary initial rest shape + exact arc length
      for (let i = 0; i < n; i++) {
        const u = i / (n - 1);
        const sagOffset = 4 * sagPx * u * (1 - u);
        this.restX[i] = a0.x + dx * u;
        this.restY[i] = a0.y + dy * u + sagOffset;
      }

      this.updateRestArcLengths();
      this.segmentLen = Math.max(4, this.totalRestArcLen / (n - 1));
    } else {
      // Single-pin hanging vertical/slight-angle corner mode
      const totalLen = this.singlePinLengthPx;
      this.segmentLen = Math.max(4, totalLen / (n - 1));
      for (let i = 0; i < n; i++) {
        const u = i / (n - 1);
        this.restX[i] = a0.x;
        this.restY[i] = a0.y + totalLen * u;
      }
      this.updateRestArcLengths();
    }

    if (snapLiveNodes) {
      this.x.set(this.restX);
      this.y.set(this.restY);
      this.prevX.set(this.restX);
      this.prevY.set(this.restY);
      this.pendantInitialized.fill(0);
    } else {
      // Keep live momentum, just lock updated anchor coordinates cleanly
      this.x[0] = a0.x;
      this.y[0] = a0.y;
      this.prevX[0] = a0.x;
      this.prevY[0] = a0.y;
      if (this.isDualPin && this.anchors.length >= 2) {
        const a1 = this.anchors[1];
        this.x[n - 1] = a1.x;
        this.y[n - 1] = a1.y;
        this.prevX[n - 1] = a1.x;
        this.prevY[n - 1] = a1.y;
      }
    }

    this.updateLiveArcLengthsAndPolyline();
  }

  private updateRestArcLengths(): void {
    const n = this.nodeCount;
    let total = 0;
    this.restCumLen[0] = 0;
    for (let i = 1; i < n; i++) {
      total += Math.hypot(this.restX[i] - this.restX[i - 1], this.restY[i] - this.restY[i - 1]);
      this.restCumLen[i] = total;
    }
    this.totalRestArcLen = total;
  }

  private updateLiveArcLengthsAndPolyline(): void {
    const n = this.nodeCount;
    let total = 0;
    this.cumLen[0] = 0;
    this.polyline[0] = this.x[0];
    this.polyline[1] = this.y[0];

    for (let i = 1; i < n; i++) {
      const xi = this.x[i];
      const yi = this.y[i];
      total += Math.hypot(xi - this.x[i - 1], yi - this.y[i - 1]);
      this.cumLen[i] = total;
      this.polyline[i * 2] = xi;
      this.polyline[i * 2 + 1] = yi;
    }
    this.totalLiveArcLen = total;
  }

  private sampleCurveAtArc(
    xs: Float32Array,
    ys: Float32Array,
    cum: Float32Array,
    totalLen: number,
    s: number,
    out: SampledCurvePoint,
  ): SampledCurvePoint {
    const n = this.nodeCount;
    if (n < 2 || totalLen <= 1e-5) {
      out.x = xs[0];
      out.y = ys[0];
      out.tx = 1;
      out.ty = 0;
      out.nx = 0;
      out.ny = 1;
      return out;
    }

    const clampedS = clamp(s, 0, totalLen);

    // Binary search for segment containing clampedS
    let lo = 0;
    let hi = n - 2;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (cum[mid + 1] < clampedS) {
        lo = mid + 1;
      } else {
        hi = mid;
      }
    }

    const s0 = cum[lo];
    const s1 = cum[lo + 1];
    const seg = s1 - s0;
    const u = seg > 1e-5 ? (clampedS - s0) / seg : 0;

    const ax = xs[lo];
    const ay = ys[lo];
    const bx = xs[lo + 1];
    const by = ys[lo + 1];

    out.x = ax + (bx - ax) * u;
    out.y = ay + (by - ay) * u;

    const dx = bx - ax;
    const dy = by - ay;
    const dLen = Math.hypot(dx, dy);
    if (dLen > 1e-5) {
      out.tx = dx / dLen;
      out.ty = dy / dLen;
      // Normal pointing downward (+Y) for left-to-right ropes
      out.nx = -out.ty;
      out.ny = out.tx;
      if (out.ny < 0 && Math.abs(out.tx) > 0.25) {
        out.nx = -out.nx;
        out.ny = -out.ny;
      }
    } else {
      out.tx = 1;
      out.ty = 0;
      out.nx = 0;
      out.ny = 1;
    }

    return out;
  }

  private growFloat32(oldArr: Float32Array, nextCap: number): Float32Array {
    const next = new Float32Array(nextCap);
    next.set(oldArr);
    return next;
  }
}
