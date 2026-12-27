/**
 * OrbitDesk RopeSimulation Adapter (UI-facing facade for RopeWidget)
 *
 * Bridges the core 120Hz Verlet catenary + closed-form Gaussian/erf Fisheye
 * world (`./world.ts`) with `RopeWidget.tsx` using zero-allocation reusable
 * point & pose buffers.
 */

import type { HitShape } from '../../shared/schema';
import {
  RopeSimulation as WorldRopeSimulation,
  type Point2D,
  type RopeIconState,
  type RopeSimulationSnapshot,
} from './world';

export interface RopeNodePose {
  x: number;
  y: number;
  attachX: number;
  attachY: number;
  scale: number;
  /** Pendant pendulum tilt in radians (clamped to ±30°, levels to 0° on hover) */
  angle: number;
  hoverWeight: number;
  isFocused: boolean;
}

export interface RopeWidgetSimulationConfig {
  start: Point2D;
  end?: Point2D;
  sagRatio?: number;
  itemCount: number;
  gravity?: number;
  damping?: number;
  stiffness?: number;
  swayAmplitude?: number;
  hoverScale?: number;
  iconSizePx?: number;
  pendantOffsetPx?: number;
  nodeCount?: number;
  reduceMotion?: boolean;
}

export class RopeSimulation {
  private readonly world: WorldRopeSimulation;
  private readonly ropePoints: Point2D[] = [];
  private readonly itemPoses: RopeNodePose[] = [];
  private clockMs = 1;

  constructor(config: RopeWidgetSimulationConfig) {
    const anchors: Point2D[] = config.end ? [config.start, config.end] : [config.start];
    const itemCount = Math.max(0, config.itemCount | 0);
    const itemIds: string[] = new Array(itemCount);
    for (let i = 0; i < itemCount; i++) {
      itemIds[i] = `item-${i}`;
    }

    this.world = new WorldRopeSimulation({
      anchors,
      itemIds,
      physics: {
        gravity: config.gravity,
        damping: config.damping,
        stiffness: config.stiffness,
        swayAmplitude: config.swayAmplitude,
      },
      morphology: {
        ropeSag: config.sagRatio ?? 0.22,
      },
      hoverScale: config.hoverScale ?? 1.48,
      iconSizePx: config.iconSizePx ?? 46,
      pendantOffsetPx: config.pendantOffsetPx ?? 16,
      nodeCount: config.nodeCount ?? 24,
      reduceMotion: config.reduceMotion ?? false,
    });

    this.syncReusableViews(this.world.getSnapshot());
  }

  public setPointer(x: number, y: number): void {
    this.world.setPointer(x, y, this.clockMs > 0 ? this.clockMs : performance.now());
  }

  public clearPointer(): void {
    this.world.clearPointer();
  }

  public applyImpulse(itemIndex: number, vx: number, vy: number): void {
    this.world.applyItemImpulse(itemIndex, vx, vy);
  }

  /**
   * Steps the 120Hz Verlet rope + Gaussian/erf fisheye + pendant pendulums.
   * Accepts optional wall time in seconds (e.g. `nowMs / 1000`); internally
   * maintains an exact millisecond monotonic clock for the 160ms Schmitt-trigger
   * collapse grace timer.
   */
  public step(dtSec: number, _timeSec?: number): RopeSimulationSnapshot {
    const safeDt = Math.min(0.05, Math.max(0, dtSec));
    this.clockMs += safeDt * 1000;
    const snap = this.world.step(safeDt, this.clockMs);
    this.syncReusableViews(snap);
    return snap;
  }

  public getRopePoints(): readonly Point2D[] {
    return this.ropePoints;
  }

  public getItemPoses(): RopeNodePose[] {
    return this.itemPoses;
  }

  public getSnapshot(): RopeSimulationSnapshot {
    return this.world.getSnapshot();
  }

  public computeHitShapes(paddingPx?: number): HitShape[] {
    return this.world.computeHitShapes(paddingPx);
  }

  public hitTestIcon(x: number, y: number, extraPaddingPx?: number): RopeIconState | null {
    return this.world.hitTestIcon(x, y, extraPaddingPx);
  }

  public isSleeping(): boolean {
    return this.world.isSleeping();
  }

  public wake(): void {
    this.world.wake();
  }

  private syncReusableViews(snap: RopeSimulationSnapshot): void {
    const poly = snap.polyline;
    const nodeCount = snap.nodeCount;
    if (this.ropePoints.length !== nodeCount) {
      this.ropePoints.length = nodeCount;
      for (let i = 0; i < nodeCount; i++) {
        this.ropePoints[i] = { x: poly[i * 2], y: poly[i * 2 + 1] };
      }
    } else {
      for (let i = 0; i < nodeCount; i++) {
        this.ropePoints[i].x = poly[i * 2];
        this.ropePoints[i].y = poly[i * 2 + 1];
      }
    }

    const icons = snap.icons;
    const n = icons.length;
    if (this.itemPoses.length !== n) {
      this.itemPoses.length = n;
      for (let i = 0; i < n; i++) {
        const ic = icons[i];
        this.itemPoses[i] = {
          x: ic.x,
          y: ic.y,
          attachX: ic.attachX,
          attachY: ic.attachY,
          scale: ic.scale,
          angle: ic.rotationRad,
          hoverWeight: ic.hoverWeight,
          isFocused: ic.isFocused,
        };
      }
    } else {
      for (let i = 0; i < n; i++) {
        const ic = icons[i];
        const pose = this.itemPoses[i];
        pose.x = ic.x;
        pose.y = ic.y;
        pose.attachX = ic.attachX;
        pose.attachY = ic.attachY;
        pose.scale = ic.scale;
        pose.angle = ic.rotationRad;
        pose.hoverWeight = ic.hoverWeight;
        pose.isFocused = ic.isFocused;
      }
    }
  }
}
