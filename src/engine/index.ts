/**
 * OrbitDesk Rendering & Physics Engine Barrel Export
 */

export {
  PowerGovernor,
  observePhysicalCanvasSize,
  type PhysicalCanvasSize,
  type PowerGovernorOptions,
  type PowerTickCallback,
  type PowerTier,
} from './powerGovernor';

export {
  BlackHoleRenderer,
  type BlackHoleRendererOptions,
  type BlackHoleTransientState,
  type BlackHoleVisualState,
} from './shaders/blackHoleRenderer';

export {
  BLACK_HOLE_PASS1_FRAG,
  BLACK_HOLE_PASS1_VERT,
  BLACK_HOLE_PASS2_FRAG,
  BLACK_HOLE_PASS2_VERT,
} from './shaders/blackHoleShaders';

export {
  FisheyeEngine,
  fastErf,
  stepCriticallyDampedSpring,
  type FisheyeConfig,
  type FisheyePointerInput,
} from './physics/fisheye';

export {
  MAX_PENDANT_ANGLE_RAD,
  ROPE_FIXED_DT,
  ROPE_MAX_FRAME_DT,
  ROPE_MAX_SUBSTEPS,
  ROPE_RELAX_ITERATIONS,
  RopeSolver,
  type CurveProjection,
  type Point2D,
  type RopeSolverConfig,
  type SampledCurvePoint,
} from './physics/ropeSolver';

export {
  RopeSimulation,
  resolveMonitorAnchorCoord,
  type RopeIconState,
  type RopeSimulationOptions,
  type RopeSimulationSnapshot,
  type ViewportOrigin,
} from './physics/world';

export {
  BranchSimulation,
  type BranchIconState,
  type BranchSegment,
  type BranchSimulationOptions,
  type BranchSnapshot,
} from './physics/branchSolver';

export {
  OrbitSimulation,
  type OrbitIconState,
  type OrbitRingTrack,
  type OrbitSimulationOptions,
  type OrbitSnapshot,
} from './physics/orbitSolver';

export {
  RopeSimulation as RopeWidgetSimulation,
  type RopeNodePose,
  type RopeWidgetSimulationConfig,
} from './physics/RopeSimulation';
