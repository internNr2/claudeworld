// Caustic tile of the smooth renderer (caustics.rs): one small compute pass per frame that writes a
// square of the river bed, repeating every TILE_M metres in x and z:
//   r, g = focus of the sunlight (1 = even light) times FOCUS_SCALE for the two strengths of
//          FOCUS_G (shallow, deep),
//   b    = still value noise of NOISE_CELLS cells per side, for the patches of the waterline.
// The light is refracted by an analytic ripple field: the bed point is traced back to the surface
// and the light there is spread or focused by the Jacobian of the refraction map,
// 1 / |det(I - g H)|, H the curvature of two layers of three waves. Every wave number is a whole
// number of periods per tile, so the tile has no seams.

struct Params {
    // x = animation time (s)
    time: vec4<f32>,
}

@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var tile_out: texture_storage_2d<rgba8unorm, write>;

// These three also stand in smooth_terrain.wgsl (a test compares them).
const CAUSTIC_TILE_M: f32 = 4.8;
const CAUSTIC_FOCUS_SCALE: f32 = 0.25;
const CAUSTIC_FOCUS_G: vec2<f32> = vec2<f32>(0.7, 1.6);

const TEXELS: f32 = 256.0;
const NOISE_CELLS: i32 = 24;
const TAU: f32 = 6.2831853;
// The two layers (long, short), three waves each: periods per tile along x and z, angular speeds
// (rad/s, slowed down so the web shimmers instead of flickering) and curvatures.
const AX: vec3<f32> = vec3<f32>(7.0, -5.0, -3.0);
const AZ: vec3<f32> = vec3<f32>(1.0, 6.0, -8.0);
const AW: vec3<f32> = vec3<f32>(1.9, 2.3, 2.1);
const AC: vec3<f32> = vec3<f32>(0.42, 0.40, 0.38);
const BX: vec3<f32> = vec3<f32>(4.0, -15.0, 12.0);
const BZ: vec3<f32> = vec3<f32>(13.0, -4.0, -13.0);
const BW: vec3<f32> = vec3<f32>(3.1, 3.6, 3.3);
const BC: vec3<f32> = vec3<f32>(0.26, 0.24, 0.22);

// Focus of the light at tile position `q` (m) for the refraction strength `g`.
fn focus(q: vec2<f32>, g: f32, t: f32) -> f32 {
    let k = TAU / CAUSTIC_TILE_M;
    let ak2 = AX * AX + AZ * AZ;
    let bk2 = BX * BX + BZ * BZ;
    // One step back through the refraction by the slope of the ripples.
    let ca = AC / (k * ak2) * cos(k * (q.x * AX + q.y * AZ) - AW * t);
    let cb = BC / (k * bk2) * cos(k * (q.x * BX + q.y * BZ) - BW * t);
    let p = q - g * vec2<f32>(dot(ca, AX) + dot(cb, BX), dot(ca, AZ) + dot(cb, BZ));
    let ha = g * AC / ak2 * sin(k * (p.x * AX + p.y * AZ) - AW * t);
    let hb = g * BC / bk2 * sin(k * (p.x * BX + p.y * BZ) - BW * t);
    let xx = dot(ha, AX * AX) + dot(hb, BX * BX);
    let zz = dot(ha, AZ * AZ) + dot(hb, BZ * BZ);
    let xz = dot(ha, AX * AZ) + dot(hb, BX * BZ);
    let det = (1.0 - xx) * (1.0 - zz) - xz * xz;
    // The clipped folds leave the mean a little over 1: divide it out.
    return min(inverseSqrt(det * det + 0.02), 5.0) / (1.0 + 0.1 * g);
}

fn hash(p: vec2<i32>) -> f32 {
    let w = (p + NOISE_CELLS) % NOISE_CELLS;
    var x = u32(w.x) * 0x8da6b343u ^ u32(w.y) * 0xd8163841u ^ 0x5bd1e995u;
    x = (x ^ (x >> 16u)) * 0x7feb352du;
    x = (x ^ (x >> 15u)) * 0x846ca68bu;
    x = x ^ (x >> 16u);
    return f32(x) * (1.0 / 4294967295.0);
}

fn noise(x: vec2<f32>) -> f32 {
    let b = vec2<i32>(floor(x));
    let f = fract(x);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash(b), hash(b + vec2<i32>(1, 0)), u.x),
        mix(hash(b + vec2<i32>(0, 1)), hash(b + vec2<i32>(1, 1)), u.x),
        u.y,
    );
}

@compute @workgroup_size(8, 8)
fn cs_caustics(@builtin(global_invocation_id) id: vec3<u32>) {
    let uv = (vec2<f32>(id.xy) + 0.5) / TEXELS;
    let t = P.time.x;
    var q = uv * CAUSTIC_TILE_M;
    // A slow warp bends the straight crests of the waves.
    q += 0.10 * sin(vec2<f32>(TAU * 2.0 * uv.y + 0.6 * t, TAU * uv.x - 0.5 * t + 1.3));
    let f = vec2<f32>(focus(q, CAUSTIC_FOCUS_G.x, t), focus(q, CAUSTIC_FOCUS_G.y, t));
    textureStore(tile_out, vec2<i32>(id.xy),
        vec4<f32>(f * CAUSTIC_FOCUS_SCALE, noise(uv * f32(NOISE_CELLS)), 1.0));
}
