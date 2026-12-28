// Hydro surface of the smooth renderer (hydro_surface.rs): one compute pass that reads the hydro
// simulation's buffers (read only) and writes, per cell of a window around the camera,
//   r = saturation of the soil store (soil water / capacity; 1 under standing water),
//   g = light scattering (1/m) of the sediment suspended in the water column,
//   b = level of the open water (m above `reference`) times a,
//   a = weight of that level: 1 on a water body, falling to 0 over the two dry cells beside it
//       (which take the mean level of the water next to them), so the banks know their waterline.
// The terrain (wet banks, river bed) and the water (turbidity) sample it with bilinear filtering.

struct Params {
    // x = cells per side of the hydro grid, y, z = slot of local cell (0, 0), w = channels
    grid: vec4<u32>,
    // x, y = local cell of texel (0, 0), z = texels per side, w = 1 when the sediment is bound
    window: vec4<u32>,
    // Scattering per BU per metre of depth, per sediment channel.
    scatter: array<vec4<f32>, 2>,
    // x = height (um) the stored levels count from
    reference: vec4<i32>,
}

@group(0) @binding(0) var<uniform> P: Params;
// Per slot: ground height in um (x) and water depth in HU = um (y).
@group(0) @binding(1) var<storage, read> gd: array<vec2<i32>>;
// Per slot: soil water in HU.
@group(0) @binding(2) var<storage, read> soil_w: array<u32>;
// Per slot: soil capacity (HU), K_s bits, K_b bits, flags.
@group(0) @binding(3) var<storage, read> soil_p: array<vec4<u32>>;
// Both halves of the suspended sediment (BU), vec4 index half * n^2 * 2 + slot * 2 + ch / 4.
@group(0) @binding(4) var<storage, read> sed: array<vec4<u32>>;
@group(0) @binding(5) var surface_out: texture_storage_2d<rgba16float, write>;
// 1 per square of TILE_CELLS cells with open water in or beside it (cleared before the bake).
@group(0) @binding(6) var<storage, read_write> wet_tiles: array<atomic<u32>>;

const TILE_CELLS: u32 = 32u;

// Water thinner than this (m) has no column to be turbid in.
const MIN_DEPTH_M: f32 = 0.003;
// Standing water this deep (m) saturates the soil under it.
const SUBMERGED_M: f32 = 0.01;
// Scattering beyond this (1/m) is opaque mud anyway (keeps the half float in range).
const MAX_SCATTER: f32 = 500.0;

// Water shallower than the first depth (m) is a film of rain, not a body with a waterline; from the
// second on it counts fully.
const BODY_DEPTH_M: vec2<f32> = vec2<f32>(0.02, 0.06);
// Neighbours that lend a dry cell their water level (cells) and the weight of each ring.
const SHORE_CELLS: array<vec2<i32>, 12> = array<vec2<i32>, 12>(
    vec2<i32>(1, 0), vec2<i32>(-1, 0), vec2<i32>(0, 1), vec2<i32>(0, -1),
    vec2<i32>(1, 1), vec2<i32>(-1, 1), vec2<i32>(1, -1), vec2<i32>(-1, -1),
    vec2<i32>(2, 0), vec2<i32>(-2, 0), vec2<i32>(0, 2), vec2<i32>(0, -2),
);
const SHORE_WEIGHTS: vec3<f32> = vec3<f32>(0.9, 0.75, 0.5);

// Level (m above the reference) and weight 0..1 of the open water in a cell.
fn body_level(cell: vec2<i32>, n: u32) -> vec2<f32> {
    if (any(cell < vec2<i32>(0)) || any(cell >= vec2<i32>(i32(n)))) {
        return vec2<f32>(0.0);
    }
    let v = gd[wrap(u32(cell.y) + P.grid.z, n) * n + wrap(u32(cell.x) + P.grid.y, n)];
    let depth_m = f32(v.y) * 1.0e-6;
    return vec2<f32>(f32(v.x - P.reference.x) * 1.0e-6 + depth_m,
        smoothstep(BODY_DEPTH_M.x, BODY_DEPTH_M.y, depth_m));
}

// Level times weight, and weight, of the water in or beside the cell.
fn shore_level(cell: vec2<i32>, n: u32) -> vec2<f32> {
    let own = body_level(cell, n);
    if (own.y >= 1.0) {
        return own;
    }
    var cells = SHORE_CELLS;
    var sum = own.x * own.y;
    var weight = own.y;
    var most = own.y;
    for (var i = 0u; i < 12u; i++) {
        let b = body_level(cell + cells[i], n);
        let w = b.y * SHORE_WEIGHTS[i / 4u];
        sum += b.x * w;
        weight += w;
        most = max(most, w);
    }
    return vec2<f32>(sum / max(weight, 1.0e-6) * most, most);
}

fn wrap(i: u32, n: u32) -> u32 {
    return select(i, i - n, i >= n);
}

@compute @workgroup_size(8, 8, 1)
fn cs_hydro_surface(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = P.window.z;
    if (id.x >= size || id.y >= size) {
        return;
    }
    let n = P.grid.x;
    let lx = P.window.x + id.x;
    let lz = P.window.y + id.y;
    if (lx >= n || lz >= n) {
        // Past the grid (a window wider than the grid): nothing known.
        textureStore(surface_out, vec2<i32>(id.xy), vec4<f32>(0.0, 0.0, 0.0, 0.0));
        return;
    }
    let slot = wrap(lz + P.grid.z, n) * n + wrap(lx + P.grid.y, n);
    let depth_m = f32(gd[slot].y) * 1.0e-6;
    let cap = soil_p[slot].x;
    var sat = 0.0;
    if (cap > 0u) {
        sat = clamp(f32(soil_w[slot]) / f32(cap), 0.0, 1.0);
    }
    sat = select(sat, 1.0, depth_m > SUBMERGED_M);
    var b = 0.0;
    if (P.window.w != 0u && depth_m > MIN_DEPTH_M) {
        let half = n * n * 2u;
        for (var g = 0u; g < 2u; g++) {
            if (g * 4u >= P.grid.w) {
                break;
            }
            let s = max(sed[slot * 2u + g], sed[half + slot * 2u + g]);
            b += dot(vec4<f32>(s), P.scatter[g]);
        }
        b = min(b / depth_m, MAX_SCATTER);
    }
    let level = shore_level(vec2<i32>(i32(lx), i32(lz)), n);
    if (level.y > 0.0) {
        atomicStore(&wet_tiles[id.y / TILE_CELLS * (size / TILE_CELLS) + id.x / TILE_CELLS], 1u);
    }
    textureStore(surface_out, vec2<i32>(id.xy), vec4<f32>(sat, b, level));
}
