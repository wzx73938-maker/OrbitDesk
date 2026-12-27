/**
 * OrbitDesk Relativistic Black Hole WebGL2 GLSL ES 3.00 Shaders
 *
 * Stored as pure TypeScript string constants so Vite bundles them cleanly with
 * zero custom loader plugins.
 *
 * Pass 1: Fullscreen triangle (3 vertices via gl_VertexID) — analytic Gargantua
 *         relativistic field:
 *         - Pure black Schwarzschild event horizon void (alphaCore)
 *         - Razor-sharp anti-aliased photon ring (fwidth) + inner lensed sub-ring
 *         - Tilted equatorial accretion disk (front-crossing + occluded back)
 *         - Upper & lower gravitationally lensed Einstein arches
 *         - Seam-free Keplerian differential-shear 3-octave Simplex fBM driven
 *           by monotonically integrated uPhase (zero phase jump on speed changes!)
 *         - Relativistic Doppler beaming asymmetry
 *         - Drag-approach inward gravitational ripples & directional tidal pull
 *         - Hawking radiation flash + expanding relativistic shockwave ring
 *         - Adaptive subtle dark veil (uContrastBackdrop) for bright wallpapers
 *         - ACES Filmic tonemapping + strict Windows DWM valid premultiplied
 *           alpha (0 <= R,G,B <= A <= 1) with circular edge falloff to 0.0.
 *
 * Pass 2: Instanced oriented particle quads (up to 192 quads) — ambient
 *         infalling stardust, spaghettification ribbon shards (SWALLOWING),
 *         and counter-spiral white-hole ejection bursts (SPIT_OUT).
 */

export const BLACK_HOLE_PASS1_VERT = `#version 300 es
precision highp float;

out vec2 vUv;

void main() {
  const vec2 POS[3] = vec2[3](
    vec2(-1.0, -1.0),
    vec2( 3.0, -1.0),
    vec2(-1.0,  3.0)
  );
  vec2 pos = POS[gl_VertexID];
  gl_Position = vec4(pos, 0.0, 1.0);
  vUv = pos * 0.5 + 0.5;
}
`;

export const BLACK_HOLE_PASS1_FRAG = `#version 300 es
precision highp float;

in vec2 vUv;
out vec4 fragColor;

uniform vec2  uResolution;
uniform float uPhase;            // Monotonically integrated swirl phase (seam-free, jump-free)
uniform float uRipplePhase;      // Monotonically integrated inward wave phase
uniform float uHorizonScale;     // Event horizon breathing / state scale
uniform float uEnergy;           // Accretion brightness/activity [0.7 .. 2.2]
uniform float uDragProximity;    // Drag approach factor [0 .. 1]
uniform vec2  uDragDir;          // Normalized direction toward dragged file in [-1, 1] space
uniform float uFlash;            // Hawking / White-hole flash intensity [0 .. 1.5]
uniform float uShockRadius;      // Expanding shockwave ring radius [0 .. 1.1]
uniform float uShockStrength;    // Shockwave visibility [0 .. 1]
uniform float uSpitMix;          // 0 = Hawking gold-white, 1 = White-hole cyan-white
uniform float uContrastBackdrop; // Adaptive dark veil strength for bright wallpapers [0 .. 1]

uniform vec3  uColorInner;       // Theme inner plasma linear RGB
uniform vec3  uColorOuter;       // Theme outer plasma linear RGB
uniform vec3  uColorPhoton;      // Theme photon ring linear RGB

// ---------------------------------------------------------------------------
// Fast 2D Simplex Noise (Ashima / Gustavson) + 3-octave fBM
// ---------------------------------------------------------------------------
vec3 mod289(vec3 x) { return x - floor(x * (1.0 / 289.0)) * 289.0; }
vec2 mod289(vec2 x) { return x - floor(x * (1.0 / 289.0)) * 289.0; }
vec3 permute(vec3 x) { return mod289(((x * 34.0) + 1.0) * x); }

float snoise(vec2 v) {
  const vec4 C = vec4(
    0.211324865405187,   // (3.0 - sqrt(3.0)) / 6.0
    0.366025403784439,   // 0.5 * (sqrt(3.0) - 1.0)
   -0.577350269189626,   // -1.0 + 2.0 * C.x
    0.024390243902439    // 1.0 / 41.0
  );
  vec2 i  = floor(v + dot(v, C.yy));
  vec2 x0 = v - i + dot(i, C.xx);

  vec2 i1 = (x0.x > x0.y) ? vec2(1.0, 0.0) : vec2(0.0, 1.0);
  vec4 x12 = x0.xyxy + C.xxzz;
  x12.xy -= i1;

  i = mod289(i);
  vec3 p = permute(permute(i.y + vec3(0.0, i1.y, 1.0)) + i.x + vec3(0.0, i1.x, 1.0));

  vec3 m = max(0.5 - vec3(dot(x0, x0), dot(x12.xy, x12.xy), dot(x12.zw, x12.zw)), 0.0);
  m = m * m;
  m = m * m;

  vec3 x = 2.0 * fract(p * C.www) - 1.0;
  vec3 h = abs(x) - 0.5;
  vec3 ox = floor(x + 0.5);
  vec3 a0 = x - ox;

  m *= 1.79284291400159 - 0.85373472095314 * (a0 * a0 + h * h);

  vec3 g;
  g.x = a0.x * x0.x + h.x * x0.y;
  g.yz = a0.yz * x12.xz + h.yz * x12.yw;
  return 130.0 * dot(m, g);
}

float fbm3(vec2 p) {
  float sum = 0.0;
  float amp = 0.55;
  mat2 rot = mat2(0.80, -0.60, 0.60, 0.80);
  sum += amp * snoise(p);
  p = rot * p * 2.07 + vec2(13.1, 7.7);
  amp *= 0.50;
  sum += amp * snoise(p);
  p = rot * p * 2.11 + vec2(4.3, 19.4);
  amp *= 0.50;
  sum += amp * snoise(p);
  return sum;
}

mat2 rot2(float a) {
  float c = cos(a);
  float s = sin(a);
  return mat2(c, -s, s, c);
}

float sq(float x) {
  return x * x;
}

// Seam-free Keplerian differential-shear plasma texture:
// Rotates Cartesian coordinates continuously by angular offset omega(r) * phase
// so there is ZERO atan() branch-cut seam anywhere on the disk!
float keplerianPlasma(vec2 pos, float r, float phase) {
  float rClamped = max(r, 0.20);
  float keplerAngle = phase * (1.28 / pow(rClamped, 1.25));
  vec2 sheared = rot2(keplerAngle) * pos;

  // Radial spiral compression gives filamentous magnetic-flux rings
  float n1 = fbm3(sheared * 4.2 + vec2(r * 2.4, -r * 1.9));
  vec2 sheared2 = rot2(keplerAngle * 1.45 + 1.7) * pos;
  float n2 = fbm3(sheared2 * 7.8);

  // Subtle concentric Keplerian striations
  float rings = 0.5 + 0.5 * sin(r * 34.0 - phase * 1.6 + n1 * 3.2);
  float filament = clamp(0.55 + 0.45 * n1 + 0.25 * n2, 0.0, 1.35);
  return filament * mix(0.74, 1.18, rings);
}

vec3 acesFilmic(vec3 x) {
  const float a = 2.51;
  const float b = 0.03;
  const float c = 2.43;
  const float d = 0.59;
  const float e = 0.14;
  return clamp((x * (a * x + b)) / (x * (c * x + d) + e), 0.0, 1.0);
}

void main() {
  // Aspect-corrected normalized space where the inscribed circle has radius 1.0
  vec2 p = vUv * 2.0 - 1.0;
  float aspect = uResolution.x / max(uResolution.y, 1.0);
  if (aspect > 1.0) {
    p.x *= aspect;
  } else {
    p.y /= max(aspect, 0.001);
  }

  float rawR = length(p);
  // Smooth circular boundary falloff well inside canvas edge -> ZERO hard square clipping
  float edgeMask = 1.0 - smoothstep(0.73, 0.96, rawR);
  if (edgeMask <= 0.0005) {
    fragColor = vec4(0.0);
    return;
  }

  // Subtle shockwave gravitational lensing refraction
  float shockDelta = rawR - uShockRadius;
  float shockEnv = exp(-(shockDelta * shockDelta) / 0.0011) * uShockStrength;
  vec2 pLensed = p;
  if (rawR > 0.001) {
    vec2 radialDir = p / rawR;
    // Outward shockwave distortion
    pLensed -= radialDir * shockEnv * 0.028;

    // Directional tidal pull toward dragged file (strongest in outer corona)
    float dragLen = length(uDragDir);
    if (uDragProximity > 0.001 && dragLen > 0.001) {
      vec2 dHat = uDragDir / dragLen;
      float align = max(0.0, dot(radialDir, dHat));
      float tidalZone = smoothstep(0.24, 0.56, rawR) * (1.0 - smoothstep(0.62, 0.94, rawR));
      pLensed -= dHat * (align * align * tidalZone * uDragProximity * 0.085);
    }
  }

  float r = length(pLensed);
  float aa = max(fwidth(r), 0.0028);

  // Event horizon Schwarzschild shadow radius
  float rH = 0.242 * uHorizonScale;
  float alphaCore = 1.0 - smoothstep(rH - aa * 1.15, rH + aa * 1.15, r);

  // Tilt the black hole viewing frame for iconic Gargantua diagonal composition
  vec2 q = rot2(-0.23) * pLensed;

  // Relativistic Doppler beaming: left (-q.x) approaching -> hotter & brighter;
  // right (+q.x) receding -> deeper & redder.
  float betaProj = clamp(-q.x / max(r, rH * 0.8), -1.0, 1.0);
  float doppler = pow(1.0 + 0.24 * betaProj, 2.75); // ~[0.47 .. 1.79]
  float dopplerTemp = clamp(0.5 + 0.55 * betaProj, 0.0, 1.0);

  // -------------------------------------------------------------------------
  // 1) Tilted Equatorial Accretion Disk (front-crossing + occluded far side)
  // -------------------------------------------------------------------------
  float diskInclination = 0.245;
  vec2 diskPos = vec2(q.x, q.y / diskInclination);
  float rDisk = length(diskPos);

  float diskInner = smoothstep(rH * 1.04, rH * 1.24, rDisk);
  float diskOuter = 1.0 - smoothstep(0.50, 0.87, rDisk);
  float diskThickness = exp(-sq(q.y / (0.044 + 0.032 * smoothstep(rH, 0.75, rDisk))));
  float diskProfile = diskInner * diskOuter * diskThickness;

  // Front half (q.y < 0.0) passes IN FRONT of the black hole shadow!
  // Back half (q.y >= 0.0) is occluded behind the Schwarzschild sphere.
  float frontMask = smoothstep(0.018, -0.022, q.y);
  float diskVisibility = mix(1.0 - alphaCore, 1.0, frontMask);

  float diskNoise = keplerianPlasma(diskPos, rDisk, uPhase);
  float diskHeat = clamp(1.0 - smoothstep(rH * 1.08, 0.72, rDisk), 0.0, 1.0);
  float diskIntensity = diskProfile * diskVisibility * diskNoise * (0.85 + 1.15 * diskHeat) * doppler;

  vec3 diskCol = mix(uColorOuter, uColorInner, smoothstep(0.08, 0.72, diskHeat * 0.75 + dopplerTemp * 0.35));
  diskCol = mix(diskCol, uColorPhoton, smoothstep(0.70, 1.0, diskHeat * dopplerTemp));

  // -------------------------------------------------------------------------
  // 2) Gravitationally Lensed Upper & Lower Einstein Arches
  // -------------------------------------------------------------------------
  // Light from the far side of the disk bends over the top (+q.y) and bottom (-q.y)
  float archInner = smoothstep(rH * 0.99, rH * 1.08, r);
  float archOuter = 1.0 - smoothstep(rH * 1.38, rH * 2.15, r);
  float upperWeight = smoothstep(-0.08, 0.42, q.y / max(r, 0.001));
  float lowerWeight = smoothstep(0.10, -0.52, q.y / max(r, 0.001)) * 0.56;
  float archAngular = max(upperWeight, lowerWeight);

  // Curved radial band concentrating brightness tightly around the Einstein ring
  float archRadialPeak = exp(-sq((r - rH * 1.17) / (rH * 0.44)));
  float archMask = archInner * archOuter * archAngular * archRadialPeak * (1.0 - alphaCore);

  // Sample lensed far-disk plasma with slight azimuthal wrap
  vec2 lensedPos = vec2(q.x, abs(q.y) * 1.32);
  float archNoise = keplerianPlasma(lensedPos, r * 1.05, uPhase * 0.92 + 0.6);
  float archHeat = clamp(1.0 - smoothstep(rH * 1.05, rH * 1.85, r), 0.0, 1.0);
  float archIntensity = archMask * archNoise * (0.90 + 0.95 * archHeat) * mix(0.85, doppler, 0.72);

  vec3 archCol = mix(uColorOuter, uColorInner, smoothstep(0.10, 0.78, archHeat * 0.8 + dopplerTemp * 0.25));
  archCol = mix(archCol, uColorPhoton, smoothstep(0.68, 1.0, archHeat));

  // -------------------------------------------------------------------------
  // 3) Sharp Anti-Aliased Photon Ring + Secondary Lensed Sub-Ring
  // -------------------------------------------------------------------------
  float rPhoton = rH * 1.045;
  float ringWidth = max(0.0085, aa * 2.1);
  float photonRing = exp(-sq((r - rPhoton) / ringWidth));

  float rSubRing = rH * 1.145;
  float subRing = exp(-sq((r - rSubRing) / (ringWidth * 2.8))) * 0.34 * (1.0 - alphaCore);

  float photonEnergy = (photonRing * (1.55 + 0.55 * uDragProximity) + subRing) * mix(0.78, doppler, 0.55);
  vec3 photonCol = mix(uColorInner, uColorPhoton, 0.78);

  // -------------------------------------------------------------------------
  // 4) Soft Corona Halo & Drag-Approach Inward Gravitational Ripples
  // -------------------------------------------------------------------------
  float corona = exp(-pow(max(1e-5, r - rH) / 0.26, 1.45)) * (1.0 - alphaCore) * 0.24;
  vec3 coronaCol = mix(uColorOuter, uColorInner, 0.45);

  vec3 rippleLight = vec3(0.0);
  if (uDragProximity > 0.001) {
    float rippleBand = smoothstep(rH * 1.05, rH * 1.45, r) * (1.0 - smoothstep(0.55, 0.90, r));
    // Inward-travelling wave crests (increasing r + uRipplePhase moves inward)
    float wave = 0.5 + 0.5 * sin(r * 34.0 + uRipplePhase);
    wave = wave * wave * wave;

    float dragBias = 1.0;
    float dLen = length(uDragDir);
    if (dLen > 0.001 && r > 0.001) {
      float al = dot(p / r, uDragDir / dLen);
      dragBias = 0.65 + 0.85 * smoothstep(-0.2, 0.95, al);
    }
    float rippleAmp = rippleBand * wave * dragBias * uDragProximity * 0.55;
    rippleLight = mix(uColorInner, uColorPhoton, 0.45) * rippleAmp;
  }

  // -------------------------------------------------------------------------
  // 5) Hawking Radiation Flash & Expanding Shockwave Ring
  // -------------------------------------------------------------------------
  vec3 hawkingTint = mix(vec3(1.0, 0.93, 0.76), vec3(0.76, 0.97, 1.0), uSpitMix);
  float flashCorona = exp(-pow(max(1e-5, r - rH * 0.95) / 0.22, 1.6)) * uFlash;
  float flashRing = exp(-sq((r - rH * 1.06) / 0.032)) * uFlash * 1.85;
  vec3 flashLight = hawkingTint * (flashCorona * 0.85 + flashRing) * mix(1.0 - alphaCore * 0.85, 1.0, uSpitMix);

  vec3 shockLight = mix(uColorPhoton, hawkingTint, 0.68) * shockEnv * 1.65;

  // Combine linear HDR radiance
  vec3 hdr =
    diskCol * diskIntensity * uEnergy +
    archCol * archIntensity * uEnergy +
    photonCol * photonEnergy * (0.85 + 0.35 * uEnergy) +
    coronaCol * corona * uEnergy +
    rippleLight +
    flashLight +
    shockLight;

  // ACES Filmic tonemapping + linear-to-sRGB
  vec3 ldr = acesFilmic(hdr);
  vec3 glowSrgb = pow(max(ldr, vec3(1e-6)), vec3(1.0 / 2.2)) * step(vec3(1e-5), ldr);

  // -------------------------------------------------------------------------
  // 6) Adaptive Dark Veil (Bright Wallpaper Contrast) + DWM Premultiplied Alpha
  // -------------------------------------------------------------------------
  float veilRadius = 1.0 - smoothstep(0.28, 0.84, r);
  float alphaVeil = veilRadius * veilRadius * uContrastBackdrop * 0.56;

  // Subtle plasma optical opacity keeps accretion rings rich on white wallpapers
  float alphaDust = clamp((diskProfile * diskVisibility * 0.34 + archMask * 0.24) * (0.45 + 0.55 * uContrastBackdrop), 0.0, 0.52);
  float alphaDark = clamp(max(alphaCore, alphaVeil + alphaDust * (1.0 - alphaVeil)), 0.0, 1.0);

  // Circular window mask ensures smooth zero-clip falloff well before canvas edges
  glowSrgb *= edgeMask;
  alphaDark *= edgeMask;

  float glowAlpha = max(glowSrgb.r, max(glowSrgb.g, glowSrgb.b));
  float outAlpha = clamp(alphaDark + glowAlpha * (1.0 - alphaDark), 0.0, 1.0);

  // Strict Windows DWM invariant: 0.0 <= R, G, B <= A <= 1.0
  vec3 outRgb = clamp(glowSrgb, vec3(0.0), vec3(outAlpha));
  fragColor = vec4(outRgb, outAlpha);
}
`;

export const BLACK_HOLE_PASS2_VERT = `#version 300 es
precision highp float;

// Base quad vertex in [-1, 1]^2 (divisor 0)
layout(location = 0) in vec2 aQuad;
// Per-instance attributes (divisor 1)
layout(location = 1) in vec2 aPos;     // Aspect-corrected normalized space
layout(location = 2) in vec2 aVelDir;  // Unit tangent/velocity direction
layout(location = 3) in vec2 aSize;    // (halfLength along velDir, halfWidth perpendicular)
layout(location = 4) in vec4 aColor;   // Linear/sRGB tint + alpha

uniform vec2 uResolution;

out vec2 vLocal;
out vec2 vWorldPos;
out vec4 vColor;

void main() {
  vec2 fwd = aVelDir;
  float len = length(fwd);
  fwd = (len > 0.0001) ? (fwd / len) : vec2(1.0, 0.0);
  vec2 side = vec2(-fwd.y, fwd.x);

  vec2 worldPos = aPos + fwd * (aQuad.x * aSize.x) + side * (aQuad.y * aSize.y);

  // Convert back from aspect-corrected space to NDC [-1, 1]
  vec2 ndc = worldPos;
  float aspect = uResolution.x / max(uResolution.y, 1.0);
  if (aspect > 1.0) {
    ndc.x /= aspect;
  } else {
    ndc.y *= aspect;
  }

  gl_Position = vec4(ndc, 0.0, 1.0);
  vLocal = aQuad;
  vWorldPos = worldPos;
  vColor = aColor;
}
`;

export const BLACK_HOLE_PASS2_FRAG = `#version 300 es
precision highp float;

in vec2 vLocal;
in vec2 vWorldPos;
in vec4 vColor;

out vec4 fragColor;

void main() {
  float d2 = dot(vLocal, vLocal);
  if (d2 >= 1.0) {
    discard;
  }

  // Smooth circular edge mask matching Pass 1 so no particle ever clips at canvas edge
  float edgeMask = 1.0 - smoothstep(0.76, 0.96, length(vWorldPos));
  if (edgeMask <= 0.0005) {
    discard;
  }

  // Hot luminous ribbon/stardust core + soft halo
  float core = exp(-d2 * 5.2);
  float rim = 1.0 - d2;
  float halo = rim * rim * 0.62;
  float shape = clamp(core + halo, 0.0, 1.0);

  float outAlpha = clamp(vColor.a * shape * edgeMask, 0.0, 1.0);
  vec3 hotColor = mix(vColor.rgb, vec3(1.0), core * 0.45);
  // Strict Windows DWM premultiplied alpha: 0 <= R, G, B <= A <= 1
  vec3 outRgb = clamp(hotColor * outAlpha, vec3(0.0), vec3(outAlpha));

  fragColor = vec4(outRgb, outAlpha);
}
`;
