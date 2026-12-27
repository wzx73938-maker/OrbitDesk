/**
 * OrbitDesk Power Governor & Physical DPI Canvas Observer
 *
 * Implements a 5-tier adaptive frame pacing engine designed for desktop
 * overlays on high-refresh-rate (120Hz / 144Hz / 180Hz) fractional-DPI displays:
 *  - SUSPENDED         (0fps)  : Window occluded, fullscreen app active, or paused.
 *  - DEEP_SLEEP        (0fps)  : Physics/visuals settled; zero timers or rAF callbacks.
 *  - AMBIENT_IDLE      (20fps) : Pure setTimeout pacing (never spins empty 180Hz rAF!).
 *  - INTERACTIVE_HOVER (60fps) : Exact integer-divisor rAF lock on 120Hz/180Hz panels.
 *  - BURST_ABSORB      (60fps) : High-responsiveness pacing for swallow/spit-out bursts.
 */

export type PowerTier =
  | 'SUSPENDED'
  | 'DEEP_SLEEP'
  | 'AMBIENT_IDLE'
  | 'INTERACTIVE_HOVER'
  | 'BURST_ABSORB';

export type PowerTickCallback = (dtSec: number, nowMs: number, tier: PowerTier) => void;

export interface PowerGovernorOptions {
  /** Initial tier (default: 'AMBIENT_IDLE') */
  initialTier?: PowerTier;
  /** Ambient idle frame rate in Hz (default: 20) */
  ambientFps?: number;
  /** Interactive frame rate cap in Hz (default: 60; exact integer divisor on 120/180Hz) */
  interactiveFps?: 60 | 90;
  /** Maximum dtSec forwarded to callback to prevent simulation spikes (default: 0.05) */
  maxDtSec?: number;
  /** Reduce-motion accessibility flag (caps ambient to 10fps when true) */
  reduceMotion?: boolean;
}

export interface PhysicalCanvasSize {
  physicalWidth: number;
  physicalHeight: number;
  cssWidth: number;
  cssHeight: number;
  dpr: number;
}

const DEFAULT_AMBIENT_FPS = 20;
const DEFAULT_INTERACTIVE_FPS = 60;
const DEFAULT_MAX_DT_SEC = 0.05;

export class PowerGovernor {
  private readonly onTick: PowerTickCallback;
  private tier: PowerTier;
  private ambientFps: number;
  private interactiveFps: 60 | 90;
  private readonly maxDtSec: number;
  private reduceMotion: boolean;

  private running = false;
  private disposed = false;

  private rafId: number | null = null;
  private timeoutId: number | null = null;
  private singleFrameRafId: number | null = null;

  private lastTickMs = 0;
  private lastRafMs = 0;

  /** Smoothed estimate of the native display refresh interval in ms (e.g. 5.556ms on 180Hz) */
  private panelIntervalMs = 16.6667;
  private panelSamples = 0;
  private rafTickCounter = 0;

  constructor(onTick: PowerTickCallback, options: PowerGovernorOptions = {}) {
    this.onTick = onTick;
    this.tier = options.initialTier ?? 'AMBIENT_IDLE';
    this.ambientFps = Math.max(5, Math.min(30, options.ambientFps ?? DEFAULT_AMBIENT_FPS));
    this.interactiveFps = options.interactiveFps ?? DEFAULT_INTERACTIVE_FPS;
    this.maxDtSec = options.maxDtSec ?? DEFAULT_MAX_DT_SEC;
    this.reduceMotion = options.reduceMotion ?? false;
  }

  public start(): void {
    if (this.disposed || this.running) return;
    this.running = true;
    this.lastTickMs = performance.now();
    this.lastRafMs = 0;
    this.rafTickCounter = 0;
    this.scheduleLoop();
  }

  public stop(): void {
    this.running = false;
    this.cancelScheduled();
  }

  public dispose(): void {
    this.stop();
    if (this.singleFrameRafId !== null) {
      cancelAnimationFrame(this.singleFrameRafId);
      this.singleFrameRafId = null;
    }
    this.disposed = true;
  }

  public isRunning(): boolean {
    return this.running && !this.disposed;
  }

  public getTier(): PowerTier {
    return this.tier;
  }

  public getMeasuredRefreshHz(): number {
    if (this.panelIntervalMs <= 0) return 60;
    return Math.round(1000 / this.panelIntervalMs);
  }

  public setTier(nextTier: PowerTier): void {
    if (this.disposed || this.tier === nextTier) return;
    const prevTier = this.tier;
    this.tier = nextTier;

    if (!this.running) return;

    const prevMode = this.modeForTier(prevTier);
    const nextMode = this.modeForTier(nextTier);

    if (prevMode !== nextMode) {
      this.cancelScheduled();
      this.lastTickMs = performance.now();
      this.lastRafMs = 0;
      this.rafTickCounter = 0;
      this.scheduleLoop();
    }
  }

  public setInteractiveFps(fps: 60 | 90): void {
    this.interactiveFps = fps;
    this.rafTickCounter = 0;
  }

  public setReduceMotion(reduce: boolean): void {
    this.reduceMotion = reduce;
  }

  /**
   * Paints a single crisp frame even when in DEEP_SLEEP (useful on resize,
   * theme switch, or initial mount). Ignored when SUSPENDED or disposed.
   */
  public requestSingleFrame(): void {
    if (this.disposed || this.tier === 'SUSPENDED') return;
    if (this.singleFrameRafId !== null) return;

    this.singleFrameRafId = requestAnimationFrame((nowMs) => {
      this.singleFrameRafId = null;
      if (this.disposed || this.tier === 'SUSPENDED') return;
      const dtSec = this.lastTickMs > 0
        ? Math.min(this.maxDtSec, Math.max(0, (nowMs - this.lastTickMs) * 0.001))
        : 1 / 60;
      this.lastTickMs = nowMs;
      this.onTick(dtSec, nowMs, this.tier);
    });
  }

  private modeForTier(tier: PowerTier): 'idle_zero' | 'timeout' | 'raf' {
    switch (tier) {
      case 'SUSPENDED':
      case 'DEEP_SLEEP':
        return 'idle_zero';
      case 'AMBIENT_IDLE':
        return 'timeout';
      case 'INTERACTIVE_HOVER':
      case 'BURST_ABSORB':
        return 'raf';
    }
  }

  private cancelScheduled(): void {
    if (this.rafId !== null) {
      cancelAnimationFrame(this.rafId);
      this.rafId = null;
    }
    if (this.timeoutId !== null) {
      window.clearTimeout(this.timeoutId);
      this.timeoutId = null;
    }
  }

  private scheduleLoop(): void {
    if (!this.running || this.disposed) return;

    const mode = this.modeForTier(this.tier);
    if (mode === 'idle_zero') {
      return;
    }

    if (mode === 'timeout') {
      this.scheduleAmbientTimeout(0);
      return;
    }

    this.rafId = requestAnimationFrame(this.handleRaf);
  }

  private scheduleAmbientTimeout(workMs: number): void {
    if (!this.running || this.disposed || this.tier !== 'AMBIENT_IDLE') return;
    const effectiveFps = this.reduceMotion ? Math.min(10, this.ambientFps) : this.ambientFps;
    const periodMs = 1000 / effectiveFps;
    const delayMs = Math.max(12, Math.round(periodMs - workMs));

    this.timeoutId = window.setTimeout(() => {
      this.timeoutId = null;
      if (!this.running || this.disposed || this.tier !== 'AMBIENT_IDLE') return;

      const startMs = performance.now();
      const rawDt = (startMs - this.lastTickMs) * 0.001;
      const dtSec = Math.min(this.maxDtSec, Math.max(0.001, rawDt));
      this.lastTickMs = startMs;

      this.onTick(dtSec, startMs, this.tier);

      const elapsedWorkMs = performance.now() - startMs;
      if (this.running && !this.disposed && this.tier === 'AMBIENT_IDLE') {
        this.scheduleAmbientTimeout(elapsedWorkMs);
      }
    }, delayMs);
  }

  private readonly handleRaf = (nowMs: number): void => {
    this.rafId = null;
    if (!this.running || this.disposed) return;
    if (this.modeForTier(this.tier) !== 'raf') return;

    // Continuously measure native panel cadence for exact integer-divisor pacing
    // (e.g. 180Hz -> 5.556ms -> divisor 3 -> exact 60.000fps; 120Hz -> divisor 2).
    if (this.lastRafMs > 0) {
      const rafDt = nowMs - this.lastRafMs;
      if (rafDt >= 3.2 && rafDt <= 25.0) {
        if (this.panelSamples < 8) {
          this.panelSamples++;
          this.panelIntervalMs =
            this.panelSamples === 1
              ? rafDt
              : this.panelIntervalMs * 0.65 + rafDt * 0.35;
        } else {
          this.panelIntervalMs = this.panelIntervalMs * 0.92 + rafDt * 0.08;
        }
      }
    }
    this.lastRafMs = nowMs;

    const targetFps = this.interactiveFps;
    const targetIntervalMs = 1000 / targetFps;
    const ratio = targetIntervalMs / Math.max(3.2, this.panelIntervalMs);
    const nearestDivisor = Math.max(1, Math.round(ratio));
    const isExactDivisorPanel = Math.abs(ratio - nearestDivisor) < 0.14;

    let shouldRender = false;
    if (isExactDivisorPanel) {
      // Exact integer divisor lock (60Hz->1, 120Hz->2, 180Hz->3, 240Hz->4)
      shouldRender = this.rafTickCounter % nearestDivisor === 0;
      this.rafTickCounter++;
    } else {
      // Non-integer refresh panel (e.g. 75Hz, 144Hz, 165Hz): slight early margin avoids dropped beats
      const elapsed = nowMs - this.lastTickMs;
      if (elapsed >= targetIntervalMs - Math.min(1.5, this.panelIntervalMs * 0.3)) {
        shouldRender = true;
      }
    }

    if (shouldRender) {
      const rawDt = (nowMs - this.lastTickMs) * 0.001;
      const dtSec = Math.min(this.maxDtSec, Math.max(0.0005, rawDt));
      this.lastTickMs = nowMs;
      this.onTick(dtSec, nowMs, this.tier);
    }

    if (this.running && !this.disposed && this.modeForTier(this.tier) === 'raf') {
      this.rafId = requestAnimationFrame(this.handleRaf);
    }
  };
}

/**
 * Observes a canvas element's exact physical pixel dimensions using
 * `ResizeObserver` with `box: 'device-pixel-content-box'` (with graceful
 * fallback to `contentRect * window.devicePixelRatio`).
 *
 * Eliminates 1px fractional-DPI rounding blur on monitors like 2560x1600 @ 175%.
 */
export function observePhysicalCanvasSize(
  canvas: HTMLCanvasElement,
  onResize: (size: PhysicalCanvasSize) => void,
): () => void {
  let lastPhysicalW = -1;
  let lastPhysicalH = -1;
  let lastCssW = -1;
  let lastCssH = -1;
  let disposed = false;

  const emitIfChanged = (
    physicalWidth: number,
    physicalHeight: number,
    cssWidth: number,
    cssHeight: number,
  ): void => {
    if (disposed) return;
    const pw = Math.max(1, Math.round(physicalWidth));
    const ph = Math.max(1, Math.round(physicalHeight));
    const cw = Math.max(1, cssWidth);
    const ch = Math.max(1, cssHeight);

    if (
      pw === lastPhysicalW &&
      ph === lastPhysicalH &&
      Math.abs(cw - lastCssW) < 0.01 &&
      Math.abs(ch - lastCssH) < 0.01
    ) {
      return;
    }

    lastPhysicalW = pw;
    lastPhysicalH = ph;
    lastCssW = cw;
    lastCssH = ch;

    const dpr = cw > 0 ? pw / cw : window.devicePixelRatio || 1;
    onResize({
      physicalWidth: pw,
      physicalHeight: ph,
      cssWidth: cw,
      cssHeight: ch,
      dpr,
    });
  };

  const measureFallback = (): void => {
    const rect = canvas.getBoundingClientRect();
    const cssW = rect.width || canvas.clientWidth || 1;
    const cssH = rect.height || canvas.clientHeight || 1;
    const dpr = window.devicePixelRatio || 1;
    emitIfChanged(cssW * dpr, cssH * dpr, cssW, cssH);
  };

  let supportsDevicePixelBox = false;

  const ro = new ResizeObserver((entries) => {
    for (const entry of entries) {
      if (entry.target !== canvas) continue;
      const cssW = entry.contentRect.width || canvas.clientWidth || 1;
      const cssH = entry.contentRect.height || canvas.clientHeight || 1;

      const dpBoxList = (
        entry as ResizeObserverEntry & {
          devicePixelContentBoxSize?: ReadonlyArray<ResizeObserverSize>;
        }
      ).devicePixelContentBoxSize;

      if (dpBoxList && dpBoxList.length > 0 && dpBoxList[0].inlineSize > 0) {
        supportsDevicePixelBox = true;
        emitIfChanged(dpBoxList[0].inlineSize, dpBoxList[0].blockSize, cssW, cssH);
      } else {
        const dpr = window.devicePixelRatio || 1;
        emitIfChanged(cssW * dpr, cssH * dpr, cssW, cssH);
      }
    }
  });

  try {
    ro.observe(canvas, { box: 'device-pixel-content-box' });
    supportsDevicePixelBox = true;
  } catch {
    supportsDevicePixelBox = false;
    ro.observe(canvas);
  }

  // Fallback DPR-change watcher in case device-pixel-content-box isn't supported
  let removeDprListener: (() => void) | null = null;
  const watchDprFallback = (): void => {
    if (disposed || supportsDevicePixelBox || typeof window.matchMedia !== 'function') {
      return;
    }
    const mq = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    const handler = (): void => {
      if (disposed) return;
      measureFallback();
      mq.removeEventListener('change', handler);
      watchDprFallback();
    };
    mq.addEventListener('change', handler);
    removeDprListener = () => mq.removeEventListener('change', handler);
  };

  if (!supportsDevicePixelBox) {
    watchDprFallback();
  }

  // Immediate initial measurement so first frame is never 300x150 default canvas size
  measureFallback();

  return () => {
    disposed = true;
    ro.disconnect();
    if (removeDprListener) {
      removeDprListener();
      removeDprListener = null;
    }
  };
}
