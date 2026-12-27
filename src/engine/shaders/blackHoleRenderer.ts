/**
 * OrbitDesk Relativistic Black Hole WebGL2 Renderer
 *
 * Pure custom WebGL2 (zero external 3D engine overhead):
 *  - Pass 1: Analytic Relativistic Black Hole Field (fullscreen triangle via gl_VertexID)
 *  - Pass 2: Instanced Particle System (gl.drawArraysInstanced, max 192 quads)
 *            supporting ambient stardust, SWALLOWING spaghettification ribbons,
 *            and SPIT_OUT White-Hole counter-spiral burst!
 *
 * Features:
 *  - Strict Windows DWM valid premultiplied alpha (0 <= R,G,B <= A <= 1)
 *  - Integrated phase accumulation (zero phase jump when speed transitions)
 *  - PowerGovernor 5-tier adaptive frame pacing + physical DPI ResizeObserver
 *  - Clean webglcontextlost & webglcontextrestored recovery
 */

import { THEMES, type ThemePalette } from '../../shared/themes';
import {
  observePhysicalCanvasSize,
  PowerGovernor,
  type PhysicalCanvasSize,
  type PowerTier,
} from '../powerGovernor';
import {
  BLACK_HOLE_PASS1_FRAG,
  BLACK_HOLE_PASS1_VERT,
  BLACK_HOLE_PASS2_FRAG,
  BLACK_HOLE_PASS2_VERT,
} from './blackHoleShaders';

export type BlackHoleVisualState =
  | 'IDLE'
  | 'HOVER_PEEK'
  | 'DRAG_APPROACH'
  | 'GRAVITY_CAPTURE';

export type BlackHoleTransientState = 'NONE' | 'SWALLOWING' | 'SPIT_OUT';

export interface BlackHoleRendererOptions {
  /** Initial visual theme palette (default: THEMES['deep-space']) */
  theme?: ThemePalette;
  /** Initial power tier (default: 'AMBIENT_IDLE') */
  initialPowerTier?: PowerTier;
  /** Override contrast backdrop veil [0..1] (undefined = auto from theme.isLight) */
  contrastBackdrop?: number;
  /** Reduce motion accessibility flag */
  reduceMotion?: boolean;
  /** Interactive frame cap (60 or 90; default 60) */
  interactiveFps?: 60 | 90;
}

const MAX_PARTICLES = 192;
/** 10 floats per instance: pos(2), velDir(2), size(2), color(4) */
const INSTANCE_FLOATS = 10;
const INSTANCE_STRIDE_BYTES = INSTANCE_FLOATS * Float32Array.BYTES_PER_ELEMENT;

const SWALLOW_DURATION_SEC = 0.68; // 680ms
const SWALLOW_FLASH_AT_SEC = 0.43; // Hawking flash triggers as core shards plunge into horizon
const SWALLOW_SHARD_COUNT = 44;

const SPIT_DURATION_SEC = 0.56; // 560ms
const SPIT_PARTICLE_COUNT = 32;

const HORIZON_BASE_R = 0.242;

const enum ParticleKind {
  Inactive = 0,
  Ambient = 1,
  SwallowRibbon = 2,
  SpitOut = 3,
}

interface ParticlePool {
  kind: Uint8Array;
  age: Float32Array;
  life: Float32Array;
  delay: Float32Array;
  r0: Float32Array;
  r: Float32Array;
  theta: Float32Array;
  omegaBase: Float32Array;
  sizeLen: Float32Array;
  sizeWid: Float32Array;
  posX: Float32Array;
  posY: Float32Array;
  velX: Float32Array;
  velY: Float32Array;
  colorMix: Float32Array;
  alphaScale: Float32Array;
}

interface Pass1Uniforms {
  uResolution: WebGLUniformLocation | null;
  uPhase: WebGLUniformLocation | null;
  uRipplePhase: WebGLUniformLocation | null;
  uHorizonScale: WebGLUniformLocation | null;
  uEnergy: WebGLUniformLocation | null;
  uDragProximity: WebGLUniformLocation | null;
  uDragDir: WebGLUniformLocation | null;
  uFlash: WebGLUniformLocation | null;
  uShockRadius: WebGLUniformLocation | null;
  uShockStrength: WebGLUniformLocation | null;
  uSpitMix: WebGLUniformLocation | null;
  uContrastBackdrop: WebGLUniformLocation | null;
  uColorInner: WebGLUniformLocation | null;
  uColorOuter: WebGLUniformLocation | null;
  uColorPhoton: WebGLUniformLocation | null;
}

interface Pass2Uniforms {
  uResolution: WebGLUniformLocation | null;
}

function clamp(v: number, min: number, max: number): number {
  return v < min ? min : v > max ? max : v;
}

function lerp(a: number, b: number, t: number): number {
  return a + (b - a) * t;
}

function smoothExp(current: number, target: number, rate: number, dt: number): number {
  return current + (target - current) * (1 - Math.exp(-rate * dt));
}

function createParticlePool(capacity: number): ParticlePool {
  return {
    kind: new Uint8Array(capacity),
    age: new Float32Array(capacity),
    life: new Float32Array(capacity),
    delay: new Float32Array(capacity),
    r0: new Float32Array(capacity),
    r: new Float32Array(capacity),
    theta: new Float32Array(capacity),
    omegaBase: new Float32Array(capacity),
    sizeLen: new Float32Array(capacity),
    sizeWid: new Float32Array(capacity),
    posX: new Float32Array(capacity),
    posY: new Float32Array(capacity),
    velX: new Float32Array(capacity),
    velY: new Float32Array(capacity),
    colorMix: new Float32Array(capacity),
    alphaScale: new Float32Array(capacity),
  };
}

export class BlackHoleRenderer {
  private readonly canvas: HTMLCanvasElement;
  private gl: WebGL2RenderingContext | null = null;
  private contextLost = false;
  private disposed = false;

  // GL resources
  private pass1Program: WebGLProgram | null = null;
  private pass1Vao: WebGLVertexArrayObject | null = null;
  private pass1Uniforms: Pass1Uniforms | null = null;

  private pass2Program: WebGLProgram | null = null;
  private pass2Vao: WebGLVertexArrayObject | null = null;
  private pass2QuadVbo: WebGLBuffer | null = null;
  private pass2InstanceVbo: WebGLBuffer | null = null;
  private pass2Uniforms: Pass2Uniforms | null = null;

  // Physical pixel dimensions
  private physicalWidth = 256;
  private physicalHeight = 256;

  // Power & DPI observers
  private readonly governor: PowerGovernor;
  private readonly stopResizeObserver: () => void;
  private requestedPowerTier: PowerTier;

  // Visual FSM & smooth animated parameters
  private state: BlackHoleVisualState = 'IDLE';
  private transientState: BlackHoleTransientState = 'NONE';
  private transientElapsed = 0;
  private swallowFlashTriggered = false;

  private theme: ThemePalette;
  private contrastBackdropOverride: number | null;
  private reduceMotion: boolean;

  // Smooth current colors (linear RGB) so theme swaps glide silkily
  private curInner: [number, number, number];
  private curOuter: [number, number, number];
  private curPhoton: [number, number, number];
  private curContrastBackdrop: number;

  // Monotonically integrated phases (ZERO phase jump on speed changes!)
  private phase = 0;
  private ripplePhase = 0;
  private curOmega = 0.55;
  private curHorizonScale = 1.0;
  private curEnergy = 1.0;

  // Drag pointer interaction
  private targetDragDirX = 0;
  private targetDragDirY = 0;
  private targetDragProximity = 0;
  private curDragDirX = 0;
  private curDragDirY = 0;
  private curDragProximity = 0;

  // Hawking flash & expanding relativistic shockwave
  private flashIntensity = 0;
  private shockRadius = 0;
  private shockStrength = 0;
  private shockActive = false;
  private spitMix = 0;

  // Particle system (zero per-frame heap allocation)
  private readonly pool: ParticlePool = createParticlePool(MAX_PARTICLES);
  private readonly instanceData = new Float32Array(MAX_PARTICLES * INSTANCE_FLOATS);
  private ambientSpawnAccum = 0;
  private rngState = 0x9e3779b9;

  constructor(canvas: HTMLCanvasElement, options: BlackHoleRendererOptions = {}) {
    this.canvas = canvas;
    this.theme = options.theme ?? THEMES['deep-space'];
    this.contrastBackdropOverride = options.contrastBackdrop ?? null;
    this.reduceMotion = options.reduceMotion ?? false;
    this.requestedPowerTier = options.initialPowerTier ?? 'AMBIENT_IDLE';

    this.curInner = [...this.theme.bhInner];
    this.curOuter = [...this.theme.bhOuter];
    this.curPhoton = [...this.theme.bhPhoton];
    this.curContrastBackdrop = this.resolveTargetContrastBackdrop();

    this.canvas.addEventListener('webglcontextlost', this.handleContextLost, false);
    this.canvas.addEventListener('webglcontextrestored', this.handleContextRestored, false);

    this.initWebGL2();
    this.seedAmbientParticles(20);

    this.governor = new PowerGovernor(this.handleTick, {
      initialTier: this.requestedPowerTier,
      ambientFps: 20,
      interactiveFps: options.interactiveFps ?? 60,
      maxDtSec: 0.05,
      reduceMotion: this.reduceMotion,
    });

    this.stopResizeObserver = observePhysicalCanvasSize(canvas, this.handleResize);
    this.governor.start();
    this.governor.requestSingleFrame();
  }

  // -------------------------------------------------------------------------
  // Public API
  // -------------------------------------------------------------------------

  public isWebGL2Ready(): boolean {
    return !this.disposed && !this.contextLost && this.gl !== null && this.pass1Program !== null;
  }

  public setTheme(palette: ThemePalette): void {
    this.theme = palette;
    this.governor.requestSingleFrame();
  }

  public setState(state: BlackHoleVisualState): void {
    if (this.state === state) return;
    this.state = state;
    if (state === 'IDLE' || state === 'HOVER_PEEK') {
      this.targetDragProximity = 0;
    }
    this.governor.requestSingleFrame();
  }

  public getState(): BlackHoleVisualState {
    return this.state;
  }

  public getTransientState(): BlackHoleTransientState {
    return this.transientState;
  }

  /**
   * Updates approaching drag vector in normalized coordinates:
   *  - `nx`, `ny`: pointer offset relative to black hole center (roughly `[-1, 1]`, Y-up or screen Y-down —
   *    note: WebGL Y is up, so screen-space `ny` (positive down) is automatically negated if needed?
   *    We expect standard normalized screen coordinates `nx ∈ [-1, 1]` right, `ny ∈ [-1, 1]` down,
   *    and internally flip Y into WebGL coordinates!).
   *  - `proximity`: clamped `[0, 1]` gravitational approach intensity.
   */
  public setDragPointer(nx: number, ny: number, proximity: number): void {
    const clampedProx = clamp(proximity, 0, 1);
    const len = Math.hypot(nx, ny);
    if (len > 1e-4) {
      this.targetDragDirX = nx / len;
      // Convert standard screen-space Y-down to WebGL Y-up
      this.targetDragDirY = -ny / len;
    }
    this.targetDragProximity = clampedProx;
  }

  public setContrastBackdrop(strength: number | null): void {
    this.contrastBackdropOverride = strength === null ? null : clamp(strength, 0, 1);
    this.governor.requestSingleFrame();
  }

  public setReduceMotion(reduce: boolean): void {
    this.reduceMotion = reduce;
    this.governor.setReduceMotion(reduce);
  }

  /**
   * Triggers the 680ms SWALLOWING sequence:
   * Spawns 44 glowing spaghettification ribbon shards pulled along logarithmic
   * spirals `r(u) = r0 * (1 - u)^1.65`, stretching along tangent velocity,
   * narrowing transversely, flashing incandescent white-gold into the horizon,
   * and igniting the Hawking radiation flash + expanding shockwave ring.
   */
  public triggerSwallow(originNx?: number, originNy?: number): void {
    if (this.disposed) return;

    this.transientState = 'SWALLOWING';
    this.transientElapsed = 0;
    this.swallowFlashTriggered = false;
    this.spitMix = 0;

    // Determine primary infall angle from optional normalized screen origin
    const hasOrigin =
      typeof originNx === 'number' &&
      typeof originNy === 'number' &&
      Number.isFinite(originNx) &&
      Number.isFinite(originNy) &&
      Math.hypot(originNx, originNy) > 0.04;

    const baseAngle = hasOrigin ? Math.atan2(-originNy!, originNx!) : this.nextRand() * Math.PI * 2;
    const originDist = hasOrigin ? clamp(Math.hypot(originNx!, originNy!), 0.56, 0.88) : 0.78;

    this.spawnSwallowShards(SWALLOW_SHARD_COUNT, baseAngle, originDist, hasOrigin);
    this.syncEffectivePowerTier();
    this.governor.requestSingleFrame();
  }

  /**
   * Triggers the 560ms SPIT_OUT (White Hole Undo) sequence:
   * Bright white/cyan flash + 32 particles ejecting radially in a
   * counter-spiral burst with an expanding shockwave ring.
   */
  public triggerSpitOut(): void {
    if (this.disposed) return;

    this.transientState = 'SPIT_OUT';
    this.transientElapsed = 0;
    this.spitMix = 1.0;

    // Immediate white-hole flash + expanding shockwave
    this.flashIntensity = 1.45;
    this.shockActive = true;
    this.shockRadius = HORIZON_BASE_R * this.curHorizonScale * 1.02;
    this.shockStrength = 1.0;

    this.spawnSpitOutParticles(SPIT_PARTICLE_COUNT);
    this.syncEffectivePowerTier();
    this.governor.requestSingleFrame();
  }

  public setPowerTier(tier: PowerTier): void {
    this.requestedPowerTier = tier;
    this.syncEffectivePowerTier();
  }

  public getPowerTier(): PowerTier {
    return this.governor.getTier();
  }

  public renderNow(): void {
    if (this.disposed || !this.isWebGL2Ready()) return;
    this.renderFrame();
  }

  public dispose(): void {
    if (this.disposed) return;
    this.disposed = true;

    this.governor.dispose();
    this.stopResizeObserver();

    this.canvas.removeEventListener('webglcontextlost', this.handleContextLost, false);
    this.canvas.removeEventListener('webglcontextrestored', this.handleContextRestored, false);

    const gl = this.gl;
    const wasLost = this.contextLost;

    this.releaseGLResources();

    if (gl && !wasLost) {
      try {
        gl.getExtension('WEBGL_lose_context')?.loseContext();
      } catch {
        // Ignore extension errors during forced context teardown
      }
    }

    this.gl = null;
    this.canvas.width = 1;
    this.canvas.height = 1;
  }

  // -------------------------------------------------------------------------
  // Internal Lifecycle & Context Management
  // -------------------------------------------------------------------------

  private syncEffectivePowerTier(): void {
    if (this.requestedPowerTier === 'SUSPENDED') {
      this.governor.setTier('SUSPENDED');
      return;
    }
    if (this.transientState !== 'NONE' || this.shockActive || this.flashIntensity > 0.02) {
      this.governor.setTier('BURST_ABSORB');
      return;
    }
    this.governor.setTier(this.requestedPowerTier);
  }

  private resolveTargetContrastBackdrop(): number {
    if (this.contrastBackdropOverride !== null) {
      return this.contrastBackdropOverride;
    }
    return this.theme.isLight ? 0.85 : 0.24;
  }

  private readonly handleResize = (size: PhysicalCanvasSize): void => {
    this.physicalWidth = size.physicalWidth;
    this.physicalHeight = size.physicalHeight;

    if (
      this.canvas.width !== size.physicalWidth ||
      this.canvas.height !== size.physicalHeight
    ) {
      this.canvas.width = size.physicalWidth;
      this.canvas.height = size.physicalHeight;
    }

    if (this.gl && !this.contextLost) {
      this.gl.viewport(0, 0, this.physicalWidth, this.physicalHeight);
      this.governor.requestSingleFrame();
    }
  };

  private readonly handleContextLost = (event: Event): void => {
    event.preventDefault();
    this.contextLost = true;
    this.governor.stop();
    this.clearGLHandlesOnly();
  };

  private readonly handleContextRestored = (): void => {
    if (this.disposed) return;
    this.contextLost = false;
    this.initWebGL2();
    if (this.gl) {
      this.gl.viewport(0, 0, this.physicalWidth, this.physicalHeight);
    }
    this.governor.start();
    this.syncEffectivePowerTier();
    this.governor.requestSingleFrame();
  };

  private initWebGL2(): void {
    const gl = this.canvas.getContext('webgl2', {
      alpha: true,
      premultipliedAlpha: true,
      antialias: false,
      depth: false,
      stencil: false,
      powerPreference: 'low-power',
      preserveDrawingBuffer: false,
    });

    if (!gl) {
      this.gl = null;
      return;
    }

    this.gl = gl;

    // Pass 1 program (fullscreen triangle via gl_VertexID)
    const p1 = this.compileProgram(gl, BLACK_HOLE_PASS1_VERT, BLACK_HOLE_PASS1_FRAG);
    const p2 = this.compileProgram(gl, BLACK_HOLE_PASS2_VERT, BLACK_HOLE_PASS2_FRAG);
    if (!p1 || !p2) {
      this.releaseGLResources();
      this.gl = null;
      return;
    }

    this.pass1Program = p1;
    this.pass1Vao = gl.createVertexArray();
    this.pass1Uniforms = {
      uResolution: gl.getUniformLocation(p1, 'uResolution'),
      uPhase: gl.getUniformLocation(p1, 'uPhase'),
      uRipplePhase: gl.getUniformLocation(p1, 'uRipplePhase'),
      uHorizonScale: gl.getUniformLocation(p1, 'uHorizonScale'),
      uEnergy: gl.getUniformLocation(p1, 'uEnergy'),
      uDragProximity: gl.getUniformLocation(p1, 'uDragProximity'),
      uDragDir: gl.getUniformLocation(p1, 'uDragDir'),
      uFlash: gl.getUniformLocation(p1, 'uFlash'),
      uShockRadius: gl.getUniformLocation(p1, 'uShockRadius'),
      uShockStrength: gl.getUniformLocation(p1, 'uShockStrength'),
      uSpitMix: gl.getUniformLocation(p1, 'uSpitMix'),
      uContrastBackdrop: gl.getUniformLocation(p1, 'uContrastBackdrop'),
      uColorInner: gl.getUniformLocation(p1, 'uColorInner'),
      uColorOuter: gl.getUniformLocation(p1, 'uColorOuter'),
      uColorPhoton: gl.getUniformLocation(p1, 'uColorPhoton'),
    };

    // Pass 2 program & instanced quad VAO
    this.pass2Program = p2;
    this.pass2Uniforms = {
      uResolution: gl.getUniformLocation(p2, 'uResolution'),
    };

    const vao2 = gl.createVertexArray();
    const quadVbo = gl.createBuffer();
    const instVbo = gl.createBuffer();

    gl.bindVertexArray(vao2);

    // Base quad strip vertices (divisor 0)
    gl.bindBuffer(gl.ARRAY_BUFFER, quadVbo);
    gl.bufferData(
      gl.ARRAY_BUFFER,
      new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]),
      gl.STATIC_DRAW,
    );
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
    gl.vertexAttribDivisor(0, 0);

    // Dynamic interleaved instance buffer (divisor 1)
    gl.bindBuffer(gl.ARRAY_BUFFER, instVbo);
    gl.bufferData(gl.ARRAY_BUFFER, this.instanceData.byteLength, gl.DYNAMIC_DRAW);

    // location 1: aPos (vec2)
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, INSTANCE_STRIDE_BYTES, 0);
    gl.vertexAttribDivisor(1, 1);

    // location 2: aVelDir (vec2)
    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 2, gl.FLOAT, false, INSTANCE_STRIDE_BYTES, 8);
    gl.vertexAttribDivisor(2, 1);

    // location 3: aSize (vec2)
    gl.enableVertexAttribArray(3);
    gl.vertexAttribPointer(3, 2, gl.FLOAT, false, INSTANCE_STRIDE_BYTES, 16);
    gl.vertexAttribDivisor(3, 1);

    // location 4: aColor (vec4)
    gl.enableVertexAttribArray(4);
    gl.vertexAttribPointer(4, 4, gl.FLOAT, false, INSTANCE_STRIDE_BYTES, 24);
    gl.vertexAttribDivisor(4, 1);

    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);

    this.pass2Vao = vao2;
    this.pass2QuadVbo = quadVbo;
    this.pass2InstanceVbo = instVbo;

    gl.disable(gl.DEPTH_TEST);
    gl.disable(gl.STENCIL_TEST);
    gl.disable(gl.CULL_FACE);
    gl.clearColor(0, 0, 0, 0);
  }

  private compileProgram(
    gl: WebGL2RenderingContext,
    vertSrc: string,
    fragSrc: string,
  ): WebGLProgram | null {
    const vs = this.compileShader(gl, gl.VERTEX_SHADER, vertSrc);
    if (!vs) return null;

    const fs = this.compileShader(gl, gl.FRAGMENT_SHADER, fragSrc);
    if (!fs) {
      gl.deleteShader(vs);
      return null;
    }

    const prog = gl.createProgram();
    if (!prog) {
      gl.deleteShader(vs);
      gl.deleteShader(fs);
      return null;
    }

    gl.attachShader(prog, vs);
    gl.attachShader(prog, fs);
    gl.linkProgram(prog);
    gl.deleteShader(vs);
    gl.deleteShader(fs);

    if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
      console.error('[OrbitDesk BlackHole] Program link error:', gl.getProgramInfoLog(prog));
      gl.deleteProgram(prog);
      return null;
    }
    return prog;
  }

  private compileShader(
    gl: WebGL2RenderingContext,
    type: number,
    src: string,
  ): WebGLShader | null {
    const shader = gl.createShader(type);
    if (!shader) return null;
    gl.shaderSource(shader, src);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
      console.error('[OrbitDesk BlackHole] Shader compile error:', gl.getShaderInfoLog(shader));
      gl.deleteShader(shader);
      return null;
    }
    return shader;
  }

  private clearGLHandlesOnly(): void {
    this.pass1Program = null;
    this.pass1Vao = null;
    this.pass1Uniforms = null;
    this.pass2Program = null;
    this.pass2Vao = null;
    this.pass2QuadVbo = null;
    this.pass2InstanceVbo = null;
    this.pass2Uniforms = null;
  }

  private releaseGLResources(): void {
    const gl = this.gl;
    if (gl && !this.contextLost) {
      gl.bindVertexArray(null);
      gl.bindBuffer(gl.ARRAY_BUFFER, null);
      gl.useProgram(null);
      if (this.pass1Program) gl.deleteProgram(this.pass1Program);
      if (this.pass1Vao) gl.deleteVertexArray(this.pass1Vao);
      if (this.pass2Program) gl.deleteProgram(this.pass2Program);
      if (this.pass2Vao) gl.deleteVertexArray(this.pass2Vao);
      if (this.pass2QuadVbo) gl.deleteBuffer(this.pass2QuadVbo);
      if (this.pass2InstanceVbo) gl.deleteBuffer(this.pass2InstanceVbo);
    }
    this.clearGLHandlesOnly();
  }

  // -------------------------------------------------------------------------
  // Simulation & Rendering Loop
  // -------------------------------------------------------------------------

  private readonly handleTick = (dtSec: number): void => {
    if (this.disposed || this.contextLost) return;
    this.updateSimulation(dtSec);
    this.renderFrame();
  };

  private updateSimulation(dt: number): void {
    const motionMul = this.reduceMotion ? 0.35 : 1.0;

    // 1) Target visual state parameters
    let targetOmega = 0.52;
    let targetHorizon = 1.0;
    let targetEnergy = 1.0;
    let targetAmbientCount = 20;

    switch (this.state) {
      case 'IDLE':
        targetOmega = 0.52;
        targetHorizon = 1.0;
        targetEnergy = 1.0;
        targetAmbientCount = 20;
        break;
      case 'HOVER_PEEK':
        targetOmega = 0.88;
        targetHorizon = 1.05;
        targetEnergy = 1.24;
        targetAmbientCount = 24;
        break;
      case 'DRAG_APPROACH':
        targetOmega = 1.38 + 0.42 * this.targetDragProximity;
        targetHorizon = 1.08 + 0.06 * this.targetDragProximity;
        targetEnergy = 1.36 + 0.32 * this.targetDragProximity;
        targetAmbientCount = 72;
        break;
      case 'GRAVITY_CAPTURE':
        targetOmega = 2.15;
        targetHorizon = 1.15;
        targetEnergy = 1.72;
        targetAmbientCount = 72;
        break;
    }

    // 2) Transient state overrides (SWALLOWING / SPIT_OUT)
    if (this.transientState === 'SWALLOWING') {
      this.transientElapsed += dt;
      const u = clamp(this.transientElapsed / SWALLOW_DURATION_SEC, 0, 1);

      // Dramatic spin-up & horizon pulse as matter collapses inward
      targetOmega = lerp(2.85, 1.1, u * u);
      targetEnergy = 1.85 + 0.35 * Math.sin(u * Math.PI);
      targetHorizon = 1.14 - 0.14 * Math.sin(Math.min(1, u * 1.4) * Math.PI);
      targetAmbientCount = 72;

      if (!this.swallowFlashTriggered && this.transientElapsed >= SWALLOW_FLASH_AT_SEC) {
        this.swallowFlashTriggered = true;
        this.flashIntensity = 1.35;
        this.spitMix = 0.0;
        this.shockActive = true;
        this.shockRadius = HORIZON_BASE_R * this.curHorizonScale * 1.04;
        this.shockStrength = 1.0;
      }

      if (this.transientElapsed >= SWALLOW_DURATION_SEC) {
        this.transientState = 'NONE';
        this.transientElapsed = 0;
        this.syncEffectivePowerTier();
      }
    } else if (this.transientState === 'SPIT_OUT') {
      this.transientElapsed += dt;
      const u = clamp(this.transientElapsed / SPIT_DURATION_SEC, 0, 1);

      // Brief counter-spin impulse and white-hole decompression
      targetOmega = lerp(-1.35, 0.55, u);
      targetEnergy = lerp(1.9, 1.05, u);
      targetHorizon = 1.0 + 0.12 * Math.sin(u * Math.PI);
      this.spitMix = 1.0 - u * u;

      if (this.transientElapsed >= SPIT_DURATION_SEC) {
        this.transientState = 'NONE';
        this.transientElapsed = 0;
        this.spitMix = 0;
        this.syncEffectivePowerTier();
      }
    } else {
      this.spitMix = smoothExp(this.spitMix, 0, 8.0, dt);
    }

    // 3) Smoothly integrate angular phase (ZERO phase jump!)
    this.curOmega = smoothExp(this.curOmega, targetOmega, 6.5, dt);
    this.phase += this.curOmega * motionMul * dt;
    // Keep float precision healthy over multi-day desktop sessions without snapping
    if (this.phase > 10000) this.phase -= 10000;
    if (this.phase < -10000) this.phase += 10000;

    const rippleSpeed = (2.6 + 3.8 * this.curDragProximity) * motionMul;
    this.ripplePhase += rippleSpeed * dt;
    if (this.ripplePhase > 10000) this.ripplePhase -= 10000;

    this.curHorizonScale = smoothExp(this.curHorizonScale, targetHorizon, 8.0, dt);
    this.curEnergy = smoothExp(this.curEnergy, targetEnergy, 6.0, dt);

    // Smooth drag pointer & proximity
    let effectiveTargetProx = 0;
    if (this.state === 'GRAVITY_CAPTURE') {
      effectiveTargetProx = Math.max(this.targetDragProximity, 0.92);
    } else if (this.state === 'DRAG_APPROACH') {
      effectiveTargetProx = Math.max(this.targetDragProximity, 0.35);
    } else if (this.state === 'HOVER_PEEK') {
      effectiveTargetProx = this.targetDragProximity * 0.45;
    }
    this.curDragProximity = smoothExp(this.curDragProximity, effectiveTargetProx, 8.5, dt);
    this.curDragDirX = smoothExp(this.curDragDirX, this.targetDragDirX, 10.0, dt);
    this.curDragDirY = smoothExp(this.curDragDirY, this.targetDragDirY, 10.0, dt);

    // Smooth theme palette interpolation
    for (let c = 0; c < 3; c++) {
      this.curInner[c] = smoothExp(this.curInner[c], this.theme.bhInner[c], 7.0, dt);
      this.curOuter[c] = smoothExp(this.curOuter[c], this.theme.bhOuter[c], 7.0, dt);
      this.curPhoton[c] = smoothExp(this.curPhoton[c], this.theme.bhPhoton[c], 7.0, dt);
    }
    this.curContrastBackdrop = smoothExp(
      this.curContrastBackdrop,
      this.resolveTargetContrastBackdrop(),
      6.0,
      dt,
    );

    // 4) Hawking flash decay & expanding relativistic shockwave ring
    if (this.flashIntensity > 0.001) {
      this.flashIntensity *= Math.exp(-5.4 * dt);
      if (this.flashIntensity < 0.002) {
        this.flashIntensity = 0;
        if (this.transientState === 'NONE' && !this.shockActive) {
          this.syncEffectivePowerTier();
        }
      }
    }

    if (this.shockActive) {
      this.shockRadius += 1.42 * dt;
      const progress = clamp((this.shockRadius - HORIZON_BASE_R) / (0.92 - HORIZON_BASE_R), 0, 1);
      this.shockStrength = Math.pow(1 - progress, 1.55);
      if (this.shockRadius >= 0.92 || this.shockStrength <= 0.005) {
        this.shockActive = false;
        this.shockStrength = 0;
        if (this.transientState === 'NONE' && this.flashIntensity <= 0.002) {
          this.syncEffectivePowerTier();
        }
      }
    }

    // 5) Update instanced particle simulation
    this.updateParticles(dt, targetAmbientCount, motionMul);
  }

  private updateParticles(dt: number, targetAmbientCount: number, motionMul: number): void {
    const pool = this.pool;
    const rH = HORIZON_BASE_R * this.curHorizonScale;
    let ambientCount = 0;

    for (let i = 0; i < MAX_PARTICLES; i++) {
      const kind = pool.kind[i];
      if (kind === ParticleKind.Inactive) continue;

      if (kind === ParticleKind.Ambient) {
        ambientCount++;
        pool.age[i] += dt;
        const life = pool.life[i];
        if (pool.age[i] >= life) {
          pool.kind[i] = ParticleKind.Inactive;
          ambientCount--;
          continue;
        }

        const rPrev = pool.r[i];
        const infallSpeed = (0.045 + 0.095 * this.curDragProximity) * motionMul / Math.max(0.28, rPrev);
        const rNext = rPrev - infallSpeed * dt;
        if (rNext <= rH * 1.02) {
          pool.kind[i] = ParticleKind.Inactive;
          ambientCount--;
          continue;
        }

        const omega = pool.omegaBase[i] * (0.65 + 0.65 * Math.abs(this.curOmega)) * motionMul / Math.pow(Math.max(0.22, rNext), 1.15);
        const thetaNext = pool.theta[i] + omega * dt;

        const prevX = pool.posX[i];
        const prevY = pool.posY[i];
        const nx = Math.cos(thetaNext) * rNext;
        const ny = Math.sin(thetaNext) * rNext;

        pool.r[i] = rNext;
        pool.theta[i] = thetaNext;
        pool.posX[i] = nx;
        pool.posY[i] = ny;
        pool.velX[i] = nx - prevX;
        pool.velY[i] = ny - prevY;
      } else if (kind === ParticleKind.SwallowRibbon) {
        if (pool.delay[i] > 0) {
          pool.delay[i] -= dt;
          continue;
        }
        pool.age[i] += dt;
        const u = pool.age[i] / pool.life[i];
        if (u >= 1.0) {
          pool.kind[i] = ParticleKind.Inactive;
          continue;
        }

        // Exact logarithmic-power spaghettification spiral: r(u) = r0 * (1 - u)^1.65
        const rTarget = rH * 0.90 + (pool.r0[i] - rH * 0.90) * Math.pow(1 - u, 1.65);
        const tidalAngularVel = pool.omegaBase[i] * (1.8 + 4.4 / Math.max(0.24, rTarget));
        const thetaNext = pool.theta[i] + tidalAngularVel * dt;

        const prevX = pool.posX[i];
        const prevY = pool.posY[i];
        const nx = Math.cos(thetaNext) * rTarget;
        const ny = Math.sin(thetaNext) * rTarget;

        pool.r[i] = rTarget;
        pool.theta[i] = thetaNext;
        pool.posX[i] = nx;
        pool.posY[i] = ny;
        pool.velX[i] = nx - prevX;
        pool.velY[i] = ny - prevY;
      } else if (kind === ParticleKind.SpitOut) {
        if (pool.delay[i] > 0) {
          pool.delay[i] -= dt;
          continue;
        }
        pool.age[i] += dt;
        const u = pool.age[i] / pool.life[i];
        if (u >= 1.0) {
          pool.kind[i] = ParticleKind.Inactive;
          continue;
        }

        // Counter-spiral radial ejection burst with cubic ease-out deceleration
        const easeOut = 1 - Math.pow(1 - u, 3);
        const rStart = rH * 1.04;
        const rTarget = lerp(rStart, pool.r0[i], easeOut);
        // Counter-rotating spiral (negative angular velocity!)
        const thetaNext = pool.theta[i] - pool.omegaBase[i] * (1.0 - 0.65 * u) * dt;

        const prevX = pool.posX[i];
        const prevY = pool.posY[i];
        const nx = Math.cos(thetaNext) * rTarget;
        const ny = Math.sin(thetaNext) * rTarget;

        pool.r[i] = rTarget;
        pool.theta[i] = thetaNext;
        pool.posX[i] = nx;
        pool.posY[i] = ny;
        pool.velX[i] = nx - prevX;
        pool.velY[i] = ny - prevY;
      }
    }

    // Spawn ambient infalling stardust up to target count
    const deficit = targetAmbientCount - ambientCount;
    if (deficit > 0) {
      const spawnRate = deficit > 16 ? 120 : 24;
      this.ambientSpawnAccum += spawnRate * dt;
      const toSpawn = Math.min(deficit, Math.floor(this.ambientSpawnAccum));
      if (toSpawn > 0) {
        this.ambientSpawnAccum -= toSpawn;
        for (let s = 0; s < toSpawn; s++) {
          this.spawnOneAmbientParticle(false);
        }
      }
    } else {
      this.ambientSpawnAccum = 0;
    }
  }

  private renderFrame(): void {
    const gl = this.gl;
    if (!gl || this.contextLost || !this.pass1Program || !this.pass1Uniforms) return;

    gl.viewport(0, 0, this.physicalWidth, this.physicalHeight);
    gl.clear(gl.COLOR_BUFFER_BIT);

    // -----------------------------------------------------------------------
    // Pass 1: Analytic Relativistic Black Hole Field (Fullscreen Triangle)
    // -----------------------------------------------------------------------
    gl.disable(gl.BLEND);
    gl.useProgram(this.pass1Program);
    gl.bindVertexArray(this.pass1Vao);

    const u1 = this.pass1Uniforms;
    gl.uniform2f(u1.uResolution, this.physicalWidth, this.physicalHeight);
    gl.uniform1f(u1.uPhase, this.phase);
    gl.uniform1f(u1.uRipplePhase, this.ripplePhase);
    gl.uniform1f(u1.uHorizonScale, this.curHorizonScale);
    gl.uniform1f(u1.uEnergy, this.curEnergy);
    gl.uniform1f(u1.uDragProximity, this.curDragProximity);
    gl.uniform2f(u1.uDragDir, this.curDragDirX, this.curDragDirY);
    gl.uniform1f(u1.uFlash, this.flashIntensity);
    gl.uniform1f(u1.uShockRadius, this.shockRadius);
    gl.uniform1f(u1.uShockStrength, this.shockStrength);
    gl.uniform1f(u1.uSpitMix, this.spitMix);
    gl.uniform1f(u1.uContrastBackdrop, this.curContrastBackdrop);

    gl.uniform3f(u1.uColorInner, this.curInner[0], this.curInner[1], this.curInner[2]);
    gl.uniform3f(u1.uColorOuter, this.curOuter[0], this.curOuter[1], this.curOuter[2]);
    gl.uniform3f(u1.uColorPhoton, this.curPhoton[0], this.curPhoton[1], this.curPhoton[2]);

    gl.drawArrays(gl.TRIANGLES, 0, 3);

    // -----------------------------------------------------------------------
    // Pass 2: Instanced Particle System (Premultiplied Alpha Over Blending)
    // -----------------------------------------------------------------------
    if (!this.pass2Program || !this.pass2Vao || !this.pass2InstanceVbo || !this.pass2Uniforms) {
      return;
    }

    const activeCount = this.packInstanceBuffer();
    if (activeCount === 0) return;

    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);

    gl.useProgram(this.pass2Program);
    gl.bindVertexArray(this.pass2Vao);
    gl.uniform2f(this.pass2Uniforms.uResolution, this.physicalWidth, this.physicalHeight);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.pass2InstanceVbo);
    gl.bufferSubData(
      gl.ARRAY_BUFFER,
      0,
      this.instanceData.subarray(0, activeCount * INSTANCE_FLOATS),
    );

    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, activeCount);
    gl.bindVertexArray(null);
  }

  private packInstanceBuffer(): number {
    const pool = this.pool;
    const data = this.instanceData;
    const rH = HORIZON_BASE_R * this.curHorizonScale;
    let count = 0;

    for (let i = 0; i < MAX_PARTICLES; i++) {
      const kind = pool.kind[i];
      if (kind === ParticleKind.Inactive || pool.delay[i] > 0) continue;

      const u = clamp(pool.age[i] / Math.max(0.001, pool.life[i]), 0, 1);
      const px = pool.posX[i];
      const py = pool.posY[i];
      let vx = pool.velX[i];
      let vy = pool.velY[i];
      const vLen = Math.hypot(vx, vy);
      if (vLen > 1e-5) {
        vx /= vLen;
        vy /= vLen;
      } else {
        vx = -Math.sin(pool.theta[i]);
        vy = Math.cos(pool.theta[i]);
      }

      let halfLen = pool.sizeLen[i];
      let halfWid = pool.sizeWid[i];
      let rCol = this.curInner[0];
      let gCol = this.curInner[1];
      let bCol = this.curInner[2];
      let alpha = 0;

      if (kind === ParticleKind.Ambient) {
        const fadeIn = clamp(u * 4.5, 0, 1);
        const fadeOut = clamp((1 - u) * 3.5, 0, 1);
        const horizonFade = clamp((pool.r[i] - rH * 1.02) / 0.14, 0, 1);
        alpha = fadeIn * fadeOut * horizonFade * pool.alphaScale[i];

        // Subtle longitudinal elongation during drag capture
        const stretch = 1.0 + 1.8 * this.curDragProximity;
        halfLen *= stretch;

        const mixT = pool.colorMix[i];
        rCol = lerp(this.curInner[0], this.curPhoton[0], mixT);
        gCol = lerp(this.curInner[1], this.curPhoton[1], mixT);
        bCol = lerp(this.curInner[2], this.curPhoton[2], mixT);
      } else if (kind === ParticleKind.SwallowRibbon) {
        // Spaghettification: stretches longitudinally along tangent velocity & narrows transversely!
        const tidalFactor = clamp((0.88 - pool.r[i]) / 0.60, 0, 1);
        halfLen = pool.sizeLen[i] * (1.4 + 4.8 * tidalFactor);
        halfWid = pool.sizeWid[i] * lerp(1.0, 0.34, tidalFactor);

        // Flashes incandescent white-gold right as it plunges into the horizon
        const incand = Math.pow(u, 1.8);
        rCol = lerp(this.curInner[0], 1.0, incand);
        gCol = lerp(this.curInner[1], 0.94, incand);
        bCol = lerp(this.curInner[2], 0.78, incand);

        const fadeIn = clamp(u * 6.0, 0, 1);
        const plungeFade = clamp((1 - u) * 5.0, 0, 1);
        alpha = fadeIn * plungeFade * (0.72 + 0.28 * incand) * pool.alphaScale[i];
      } else if (kind === ParticleKind.SpitOut) {
        // White-hole counter-spiral burst: bright white-cyan -> theme photon/inner
        const speedDecay = 1 - u;
        halfLen = pool.sizeLen[i] * (1.2 + 2.6 * speedDecay);
        halfWid = pool.sizeWid[i] * lerp(0.85, 1.15, u);

        const cyanMix = Math.pow(1 - u, 1.2);
        rCol = lerp(this.curPhoton[0], 0.80, cyanMix);
        gCol = lerp(this.curPhoton[1], 0.98, cyanMix);
        bCol = lerp(this.curPhoton[2], 1.0, cyanMix);

        const fadeIn = clamp(u * 10.0, 0, 1);
        const fadeOut = Math.pow(1 - u, 1.35);
        alpha = fadeIn * fadeOut * pool.alphaScale[i];
      }

      if (alpha <= 0.004) continue;

      const o = count * INSTANCE_FLOATS;
      data[o] = px;
      data[o + 1] = py;
      data[o + 2] = vx;
      data[o + 3] = vy;
      data[o + 4] = halfLen;
      data[o + 5] = halfWid;
      data[o + 6] = rCol;
      data[o + 7] = gCol;
      data[o + 8] = bCol;
      data[o + 9] = clamp(alpha, 0, 1);
      count++;
    }

    return count;
  }

  // -------------------------------------------------------------------------
  // Particle Spawners & Deterministic Fast PRNG
  // -------------------------------------------------------------------------

  private nextRand(): number {
    // Mulberry32 / Xorshift32 fast deterministic PRNG in [0, 1)
    let x = this.rngState | 0;
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    this.rngState = x;
    return ((x >>> 0) & 0x0fffffff) / 0x10000000;
  }

  private allocSlot(allowStealAmbient: boolean): number {
    const kind = this.pool.kind;
    for (let i = 0; i < MAX_PARTICLES; i++) {
      if (kind[i] === ParticleKind.Inactive) return i;
    }
    if (allowStealAmbient) {
      for (let i = 0; i < MAX_PARTICLES; i++) {
        if (kind[i] === ParticleKind.Ambient) return i;
      }
    }
    return -1;
  }

  private seedAmbientParticles(count: number): void {
    for (let i = 0; i < count; i++) {
      this.spawnOneAmbientParticle(true);
    }
  }

  private spawnOneAmbientParticle(randomMidLife: boolean): void {
    const idx = this.allocSlot(false);
    if (idx < 0) return;

    const p = this.pool;
    const r = randomMidLife ? lerp(0.34, 0.86, this.nextRand()) : lerp(0.68, 0.89, this.nextRand());
    const theta = this.nextRand() * Math.PI * 2;

    p.kind[idx] = ParticleKind.Ambient;
    p.life[idx] = lerp(2.2, 4.4, this.nextRand());
    p.age[idx] = randomMidLife ? p.life[idx] * this.nextRand() * 0.7 : 0;
    p.delay[idx] = 0;
    p.r0[idx] = r;
    p.r[idx] = r;
    p.theta[idx] = theta;
    p.omegaBase[idx] = lerp(0.55, 1.05, this.nextRand());

    const baseSize = lerp(0.0085, 0.0175, this.nextRand());
    p.sizeLen[idx] = baseSize * lerp(1.1, 1.8, this.nextRand());
    p.sizeWid[idx] = baseSize;
    p.posX[idx] = Math.cos(theta) * r;
    p.posY[idx] = Math.sin(theta) * r;
    p.velX[idx] = -Math.sin(theta);
    p.velY[idx] = Math.cos(theta);
    p.colorMix[idx] = this.nextRand();
    p.alphaScale[idx] = lerp(0.42, 0.88, this.nextRand());
  }

  private spawnSwallowShards(
    count: number,
    baseAngle: number,
    originDist: number,
    focusedOrigin: boolean,
  ): void {
    const p = this.pool;
    for (let i = 0; i < count; i++) {
      const idx = this.allocSlot(true);
      if (idx < 0) break;

      const spread = focusedOrigin
        ? (this.nextRand() - 0.5) * 1.45
        : this.nextRand() * Math.PI * 2;
      const theta = baseAngle + spread;
      const r0 = clamp(originDist + (this.nextRand() - 0.5) * 0.24, 0.48, 0.90);

      p.kind[idx] = ParticleKind.SwallowRibbon;
      p.delay[idx] = this.nextRand() * 0.14;
      p.life[idx] = lerp(0.42, 0.54, this.nextRand());
      p.age[idx] = 0;
      p.r0[idx] = r0;
      p.r[idx] = r0;
      p.theta[idx] = theta;
      p.omegaBase[idx] = lerp(0.85, 1.45, this.nextRand());
      p.sizeLen[idx] = lerp(0.016, 0.030, this.nextRand());
      p.sizeWid[idx] = lerp(0.008, 0.014, this.nextRand());
      p.posX[idx] = Math.cos(theta) * r0;
      p.posY[idx] = Math.sin(theta) * r0;
      p.velX[idx] = -Math.sin(theta);
      p.velY[idx] = Math.cos(theta);
      p.colorMix[idx] = this.nextRand();
      p.alphaScale[idx] = lerp(0.75, 1.0, this.nextRand());
    }
  }

  private spawnSpitOutParticles(count: number): void {
    const p = this.pool;
    const rStart = HORIZON_BASE_R * this.curHorizonScale * 1.04;

    for (let i = 0; i < count; i++) {
      const idx = this.allocSlot(true);
      if (idx < 0) break;

      const theta = (i / count) * Math.PI * 2 + (this.nextRand() - 0.5) * 0.22;
      const rMax = lerp(0.66, 0.89, this.nextRand());

      p.kind[idx] = ParticleKind.SpitOut;
      p.delay[idx] = this.nextRand() * 0.06;
      p.life[idx] = lerp(0.38, 0.50, this.nextRand());
      p.age[idx] = 0;
      p.r0[idx] = rMax;
      p.r[idx] = rStart;
      p.theta[idx] = theta;
      p.omegaBase[idx] = lerp(2.2, 4.1, this.nextRand());
      p.sizeLen[idx] = lerp(0.016, 0.028, this.nextRand());
      p.sizeWid[idx] = lerp(0.008, 0.013, this.nextRand());
      p.posX[idx] = Math.cos(theta) * rStart;
      p.posY[idx] = Math.sin(theta) * rStart;
      p.velX[idx] = Math.cos(theta);
      p.velY[idx] = Math.sin(theta);
      p.colorMix[idx] = this.nextRand();
      p.alphaScale[idx] = lerp(0.78, 1.0, this.nextRand());
    }
  }
}
