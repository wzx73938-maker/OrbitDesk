/**
 * OrbitDesk Zero-Fleeing, Zero-Overlap Gaussian Fisheye + `erf` Integral Engine
 *
 * Key mathematical guarantees:
 *  1. Evaluates cursor projection `sStar` strictly on the UN-EXPANDED resting
 *     curve, completely eliminating cursor-chasing / fleeing feedback loops.
 *  2. Uses Abramowitz & Stegun 7.1.26 polynomial `erf(x)` (~6 FLOPs, max error
 *     < 1.5e-7) to compute exact arc-length repulsion:
 *        DeltaS(s_i) = a * M * sigma * sqrt(pi/2) * erf((s_i - sStar) / (sqrt(2) * sigma))
 *     Because `erf(0) = 0`, the hovered icon stays pinned directly beneath the
 *     cursor while neighbors part symmetrically with zero overlap.
 *  3. Smooths rendered `visScale`, `visDeltaS`, and `visHoverWeight` through an
 *     exact analytical critically-damped spring (zeta = 1.0, omega_n = 22 rad/s).
 *  4. Applies Schmitt-trigger hysteresis (R_enter = 38px, R_exit = 72px,
 *     160ms collapse grace timer) plus a 5px focal-icon switch deadband so edge
 *     hovering never jitters.
 */

export interface FisheyeConfig {
  /** Peak scale factor at cursor center (e.g. 1.48 => +48% magnification) */
  hoverScale: number;
  /** Nominal center-to-center spacing between resting icons in CSS px */
  nominalSlotSpacing: number;
  /** Gaussian kernel standard deviation in CSS px (default: 1.35 * nominalSlotSpacing) */
  sigmaPx?: number;
  /** Schmitt-trigger enter radius from resting curve in CSS px (default: 38) */
  enterRadiusPx?: number;
  /** Schmitt-trigger exit radius from resting curve in CSS px (default: 72) */
  exitRadiusPx?: number;
  /** Grace period before collapsing after leaving exitRadiusPx (default: 160ms) */
  collapseGraceMs?: number;
  /** Hysteresis deadband in CSS px before switching active focal icon (default: 5) */
  focalSwitchDeadbandPx?: number;
  /** Natural frequency omega_n for critically-damped spring (default: 22 rad/s) */
  springOmegaN?: number;
  /** Minimum arc-length margin from rope anchor endpoints in CSS px (default: 22) */
  edgeMarginPx?: number;
}

export interface FisheyePointerInput {
  /** Whether a pointer is currently tracked inside the canvas */
  present: boolean;
  /** Projection coordinate s* along the un-expanded resting curve (CSS px) */
  restArcS: number;
  /** Euclidean distance from pointer to closest point on the resting curve (CSS px) */
  distToRestCurve: number;
  /** Current monotonic timestamp in ms (performance.now()) */
  nowMs: number;
}

const SQRT_2 = Math.SQRT2;
const SQRT_HALF_PI = Math.sqrt(Math.PI * 0.5);

/**
 * Fast high-precision error function approximation (Abramowitz & Stegun 7.1.26).
 * Maximum absolute error < 1.5e-7; zero allocations (~6 FLOPs + 1 exp).
 */
export function fastErf(x: number): number {
  const sign = x < 0 ? -1 : 1;
  const ax = Math.abs(x);
  const t = 1 / (1 + 0.3275911 * ax);
  const poly =
    t *
    (0.254829592 +
      t *
        (-0.284496736 +
          t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
  return sign * (1 - poly * Math.exp(-ax * ax));
}

/**
 * Exact analytical critically-damped spring step (zeta = 1.0).
 * Unconditionally stable for any positive dt, zero overshoot, zero ringing.
 */
export function stepCriticallyDampedSpring(
  value: number,
  velocity: number,
  target: number,
  omegaN: number,
  dt: number,
): [nextValue: number, nextVelocity: number] {
  const x0 = value - target;
  const e = Math.exp(-omegaN * dt);
  const k = velocity + omegaN * x0;
  const nextValue = target + (x0 + k * dt) * e;
  const nextVelocity = (velocity - omegaN * k * dt) * e;
  return [nextValue, nextVelocity];
}

export class FisheyeEngine {
  private hoverScale: number;
  private nominalSlotSpacing: number;
  private sigmaOverride: number | null;
  private readonly enterRadiusPx: number;
  private readonly exitRadiusPx: number;
  private readonly collapseGraceMs: number;
  private readonly focalSwitchDeadbandPx: number;
  private readonly springOmegaN: number;
  private readonly edgeMarginPx: number;

  private itemCount = 0;
  private capacity = 0;

  // Flat Float32Array spring states (zero per-frame heap allocation)
  public visScale: Float32Array = new Float32Array(0);
  private velScale: Float32Array = new Float32Array(0);

  public visDeltaS: Float32Array = new Float32Array(0);
  private velDeltaS: Float32Array = new Float32Array(0);

  public visHoverWeight: Float32Array = new Float32Array(0);
  private velHoverWeight: Float32Array = new Float32Array(0);

  private targetScale: Float32Array = new Float32Array(0);
  private targetDeltaS: Float32Array = new Float32Array(0);
  private targetHoverWeight: Float32Array = new Float32Array(0);

  // Schmitt-trigger hysteresis & focal tracking
  private active = false;
  private outsideSinceMs: number | null = null;
  private focalIndex = -1;
  private lastActiveSStar = 0;
  private settled = true;

  constructor(config: FisheyeConfig) {
    this.hoverScale = Math.max(1.0, config.hoverScale);
    this.nominalSlotSpacing = Math.max(24, config.nominalSlotSpacing);
    this.sigmaOverride = config.sigmaPx ?? null;
    this.enterRadiusPx = config.enterRadiusPx ?? 38;
    this.exitRadiusPx = config.exitRadiusPx ?? 72;
    this.collapseGraceMs = config.collapseGraceMs ?? 160;
    this.focalSwitchDeadbandPx = config.focalSwitchDeadbandPx ?? 5;
    this.springOmegaN = config.springOmegaN ?? 22;
    this.edgeMarginPx = config.edgeMarginPx ?? 22;
  }

  public setItemCount(count: number): void {
    const n = Math.max(0, count | 0);
    if (n > this.capacity) {
      const nextCap = Math.max(n, this.capacity * 2, 16);
      this.visScale = this.growArray(this.visScale, nextCap, 1.0);
      this.velScale = this.growArray(this.velScale, nextCap, 0.0);
      this.visDeltaS = this.growArray(this.visDeltaS, nextCap, 0.0);
      this.velDeltaS = this.growArray(this.velDeltaS, nextCap, 0.0);
      this.visHoverWeight = this.growArray(this.visHoverWeight, nextCap, 0.0);
      this.velHoverWeight = this.growArray(this.velHoverWeight, nextCap, 0.0);
      this.targetScale = this.growArray(this.targetScale, nextCap, 1.0);
      this.targetDeltaS = this.growArray(this.targetDeltaS, nextCap, 0.0);
      this.targetHoverWeight = this.growArray(this.targetHoverWeight, nextCap, 0.0);
      this.capacity = nextCap;
    }

    // Initialize newly added slots to clean rest state
    for (let i = this.itemCount; i < n; i++) {
      this.visScale[i] = 1.0;
      this.velScale[i] = 0.0;
      this.visDeltaS[i] = 0.0;
      this.velDeltaS[i] = 0.0;
      this.visHoverWeight[i] = 0.0;
      this.velHoverWeight[i] = 0.0;
      this.targetScale[i] = 1.0;
      this.targetDeltaS[i] = 0.0;
      this.targetHoverWeight[i] = 0.0;
    }

    this.itemCount = n;
    if (this.focalIndex >= n) {
      this.focalIndex = -1;
    }
  }

  public setHoverScale(hoverScale: number): void {
    this.hoverScale = Math.max(1.0, hoverScale);
  }

  public setNominalSlotSpacing(spacingPx: number): void {
    this.nominalSlotSpacing = Math.max(24, spacingPx);
  }

  public isActive(): boolean {
    return this.active;
  }

  public getFocalIndex(): number {
    return this.focalIndex;
  }

  public getFocusArcS(): number | null {
    return this.active ? this.lastActiveSStar : null;
  }

  public isSettled(): boolean {
    return this.settled && !this.active;
  }

  public reset(): void {
    this.active = false;
    this.outsideSinceMs = null;
    this.focalIndex = -1;
    for (let i = 0; i < this.itemCount; i++) {
      this.visScale[i] = 1.0;
      this.velScale[i] = 0.0;
      this.visDeltaS[i] = 0.0;
      this.velDeltaS[i] = 0.0;
      this.visHoverWeight[i] = 0.0;
      this.velHoverWeight[i] = 0.0;
      this.targetScale[i] = 1.0;
      this.targetDeltaS[i] = 0.0;
      this.targetHoverWeight[i] = 0.0;
    }
    this.settled = true;
  }

  /**
   * Updates Schmitt-trigger hysteresis, focal-icon deadband, closed-form Gaussian
   * + `erf` targets, and advances all critically-damped springs by `dtSec`.
   */
  public step(
    dtSec: number,
    pointer: FisheyePointerInput,
    restItemArcS: Float32Array,
    totalRestArcLength: number,
  ): void {
    const n = this.itemCount;
    if (n === 0) {
      this.active = false;
      this.focalIndex = -1;
      this.settled = true;
      return;
    }

    // -----------------------------------------------------------------------
    // 1) Schmitt-trigger hysteresis (R_enter = 38px, R_exit = 72px, 160ms grace)
    // -----------------------------------------------------------------------
    if (!this.active) {
      if (pointer.present && pointer.distToRestCurve <= this.enterRadiusPx) {
        this.active = true;
        this.outsideSinceMs = null;
        this.lastActiveSStar = pointer.restArcS;
      }
    } else {
      if (pointer.present && pointer.distToRestCurve <= this.exitRadiusPx) {
        this.outsideSinceMs = null;
        this.lastActiveSStar = pointer.restArcS;
      } else {
        if (this.outsideSinceMs === null) {
          this.outsideSinceMs = pointer.nowMs;
        } else if (pointer.nowMs - this.outsideSinceMs >= this.collapseGraceMs) {
          this.active = false;
          this.outsideSinceMs = null;
          this.focalIndex = -1;
        }
      }
    }

    // -----------------------------------------------------------------------
    // 2) Focal-icon tracking with 5px switch deadband (prevents edge jitter)
    // -----------------------------------------------------------------------
    if (this.active) {
      const sStar = this.lastActiveSStar;
      let bestIdx = 0;
      let bestDist = Math.abs(restItemArcS[0] - sStar);
      for (let i = 1; i < n; i++) {
        const d = Math.abs(restItemArcS[i] - sStar);
        if (d < bestDist) {
          bestDist = d;
          bestIdx = i;
        }
      }

      if (this.focalIndex < 0 || this.focalIndex >= n) {
        this.focalIndex = bestIdx;
      } else if (bestIdx !== this.focalIndex) {
        const currentDist = Math.abs(restItemArcS[this.focalIndex] - sStar);
        // Require the challenger to be at least 5px closer before switching!
        if (bestDist + this.focalSwitchDeadbandPx < currentDist) {
          this.focalIndex = bestIdx;
        }
      }
    } else {
      this.focalIndex = -1;
    }

    // -----------------------------------------------------------------------
    // 3) Closed-form Gaussian Fisheye + `erf` Integral Arc-Length Repulsion
    // -----------------------------------------------------------------------
    const mag = Math.max(0, this.hoverScale - 1.0);
    const sigma = this.sigmaOverride ?? Math.max(46, this.nominalSlotSpacing * 1.35);
    const invTwoSigmaSq = 1 / (2 * sigma * sigma);
    const invSqrt2Sigma = 1 / (SQRT_2 * sigma);
    const integralAmp = mag * sigma * SQRT_HALF_PI;

    if (this.active && mag > 1e-4) {
      const sStar = this.lastActiveSStar;
      const minArc = Math.min(this.edgeMarginPx, totalRestArcLength * 0.25);
      const maxArc = Math.max(minArc, totalRestArcLength - minArc);

      for (let i = 0; i < n; i++) {
        const si = restItemArcS[i];
        const ds = si - sStar;
        const gauss = Math.exp(-(ds * ds) * invTwoSigmaSq);

        this.targetScale[i] = 1.0 + mag * gauss;
        this.targetHoverWeight[i] = gauss;

        // Exact integral: erf(0) === 0 => hovered icon stays pinned under cursor!
        const rawDelta = integralAmp * fastErf(ds * invSqrt2Sigma);
        const clampedArc = Math.max(minArc, Math.min(maxArc, si + rawDelta));
        this.targetDeltaS[i] = clampedArc - si;
      }
    } else {
      for (let i = 0; i < n; i++) {
        this.targetScale[i] = 1.0;
        this.targetDeltaS[i] = 0.0;
        this.targetHoverWeight[i] = 0.0;
      }
    }

    // -----------------------------------------------------------------------
    // 4) Critically-damped spring integration (zeta = 1.0, omega_n = 22 rad/s)
    // -----------------------------------------------------------------------
    const dt = Math.min(0.05, Math.max(0.0001, dtSec));
    const omega = this.springOmegaN;
    const e = Math.exp(-omega * dt);

    let allSettled = true;
    for (let i = 0; i < n; i++) {
      // Scale spring
      {
        const x0 = this.visScale[i] - this.targetScale[i];
        const v0 = this.velScale[i];
        const k = v0 + omega * x0;
        const nv = this.targetScale[i] + (x0 + k * dt) * e;
        const nd = (v0 - omega * k * dt) * e;
        this.visScale[i] = nv;
        this.velScale[i] = nd;
        if (Math.abs(nv - this.targetScale[i]) > 1e-4 || Math.abs(nd) > 1e-3) {
          allSettled = false;
        }
      }

      // Arc displacement spring
      {
        const x0 = this.visDeltaS[i] - this.targetDeltaS[i];
        const v0 = this.velDeltaS[i];
        const k = v0 + omega * x0;
        const nv = this.targetDeltaS[i] + (x0 + k * dt) * e;
        const nd = (v0 - omega * k * dt) * e;
        this.visDeltaS[i] = nv;
        this.velDeltaS[i] = nd;
        if (Math.abs(nv - this.targetDeltaS[i]) > 0.02 || Math.abs(nd) > 0.1) {
          allSettled = false;
        }
      }

      // Hover weight spring
      {
        const x0 = this.visHoverWeight[i] - this.targetHoverWeight[i];
        const v0 = this.velHoverWeight[i];
        const k = v0 + omega * x0;
        const nv = this.targetHoverWeight[i] + (x0 + k * dt) * e;
        const nd = (v0 - omega * k * dt) * e;
        this.visHoverWeight[i] = nv;
        this.velHoverWeight[i] = nd;
        if (Math.abs(nv - this.targetHoverWeight[i]) > 1e-4 || Math.abs(nd) > 1e-3) {
          allSettled = false;
        }
      }
    }

    this.settled = allSettled;
  }

  private growArray(oldArr: Float32Array, nextCap: number, fillValue: number): Float32Array {
    const next = new Float32Array(nextCap);
    next.fill(fillValue);
    next.set(oldArr);
    return next;
  }
}
