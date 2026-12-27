// Procedural quadruped fauna: skinned meshes (two bones per vertex) whose bone palettes come
// from a storage buffer, drawn in instanced batches per species mesh. Appended to
// smooth_terrain.wgsl, so animals write the same G-buffer as the terrain and trees (sun, sky
// SH, cascaded shadows, GTAO, contact shadows and aerial perspective all apply).

// Per animal slot: BONES current 3x4 row-major transforms, then BONES of the previous frame
// (camera relative, for motion vectors).
@group(1) @binding(0) var<storage, read> fauna_bones: array<vec4<f32>>;

const FAUNA_BONES: u32 = 18u;

struct FaunaVs {
    @builtin(position) pos: vec4<f32>,
    @location(0) rel: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // Linear albedo and baked occlusion.
    @location(2) color: vec4<f32>,
    // Bind-pose position (the fur pattern sticks to the body).
    @location(3) obj: vec3<f32>,
    @location(4) prev_clip: vec4<f32>,
    // Coat roughness, individual brightness, fur amount, individual seed.
    @location(5) params: vec4<f32>,
    // Machines: 1 on metal, and the power of the glowing optics (0 elsewhere).
    @location(6) @interpolate(flat) machine: vec2<f32>,
}

// Radiance of optics at full power, in units of their linear colour: a clear light by day and a
// glare that blooms at night.
const FAUNA_OPTICS_RADIANCE: f32 = 9.0;
// Reflection of the painted armour over a dielectric's (see MICRO_METAL_SPEC of smooth_micro.wgsl).
const FAUNA_METAL_SPEC: f32 = 10.0;

fn fauna_apply(bone: u32, p: vec4<f32>) -> vec3<f32> {
    let i = bone * 3u;
    return vec3<f32>(dot(fauna_bones[i], p), dot(fauna_bones[i + 1u], p), dot(fauna_bones[i + 2u], p));
}

// Two-bone blend of `p` (w = 1 for points, 0 for directions) in palette `base`.
fn fauna_skin(base: u32, skin: u32, p: vec4<f32>) -> vec3<f32> {
    let b0 = skin & 31u;
    let b1 = (skin >> 8u) & 255u;
    let w = f32((skin >> 16u) & 255u) / 255.0;
    return mix(fauna_apply(base + b0, p), fauna_apply(base + b1, p), w);
}

// Instance: `slot` = bone palette of the animal, `inst` = (roughness, brightness, seed, optics
// power).
@vertex
fn vs_fauna(
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) skin: u32,
    @location(4) slot: u32,
    @location(5) inst: vec4<f32>,
) -> FaunaVs {
    let base = slot * (2u * FAUNA_BONES);
    let p = vec4<f32>(pos, 1.0);
    let rel = fauna_skin(base, skin, p);
    var out: FaunaVs;
    out.pos = frame.view_proj * vec4<f32>(rel, 1.0);
    out.rel = rel;
    out.normal = fauna_skin(base, skin, vec4<f32>(normal, 0.0));
    out.color = color;
    out.obj = pos;
    out.prev_clip = frame.prev_view_proj * vec4<f32>(fauna_skin(base + FAUNA_BONES, skin, p), 1.0);
    out.params = vec4<f32>(inst.x, inst.y, f32(skin >> 24u) / 255.0, inst.z);
    out.machine = vec2<f32>(f32((skin >> 5u) & 1u), f32((skin >> 6u) & 1u) * inst.w);
    return out;
}

// Armour plates: dark painted metal with fine brushed wear, a tinted highlight and the sky it
// mirrors.
fn fauna_metal(in: FaunaVs, n: vec3<f32>, dist: f32) -> Lit {
    let o = in.obj;
    let near = 1.0 - smoothstep(4.0, 20.0, dist);
    let brushed = vnoise3(vec3<f32>(o.x * 160.0, o.y * 160.0, o.z * 14.0) + vec3<f32>(in.params.w * 11.0));
    let grime = vnoise3(o * 9.0 + vec3<f32>(in.params.w * 31.0));
    let albedo = in.color.rgb * in.params.y * mix(1.0, 0.88 + 0.24 * brushed, near) * (0.8 + 0.3 * grime);
    let rough = clamp(in.params.x + 0.25 * (grime - 0.5) + 0.1 * near * (brushed - 0.5), 0.12, 1.0);
    let ao = in.color.a;
    var l = shade_surface(in.rel, n, n, albedo * 0.5, rough, ao);
    let s = shade_surface(in.rel, n, n, vec3<f32>(0.0), rough, ao);
    let tint = albedo * FAUNA_METAL_SPEC;
    l.direct += s.direct * tint;
    l.ambient += s.ambient * tint;
    let r = reflect(in.rel / max(dist, 1.0e-4), n);
    l.ambient += albedo * ambient_light(r) * ((1.0 - 0.5 * rough) * ao);
    return l;
}

@fragment
fn fs_fauna(in: FaunaVs) -> Opaque {
    g_frag_xy = in.pos.xy;
    let n = normalize(in.normal);
    let vel = motion_vector(in.pos, in.prev_clip);
    let view = frame.misc.x;
    if (view == 2u) {
        return make_flat(n * 0.5 + 0.5, n, vel);
    }
    let dist = length(in.rel);
    let fur = in.params.z;
    let seed = in.params.w;
    // Coat micro-variation: hair-scale streaks along the body plus a fine grain, fading out
    // before they alias; broad individual blotches stay at every distance.
    let o = in.obj;
    let near = fur * (1.0 - smoothstep(5.0, 28.0, dist));
    let streak = vnoise3(vec3<f32>(o.x * 75.0, o.y * 75.0, o.z * 20.0) + vec3<f32>(seed * 13.0));
    let grain = vnoise3(o * 210.0 + vec3<f32>(seed * 7.0));
    let micro = mix(1.0, 0.86 + 0.2 * streak + 0.1 * (grain - 0.5), near);
    let blotch = vnoise3(o * 8.0 + vec3<f32>(seed * 31.0));
    let ao = in.color.a;
    let albedo = in.color.rgb * in.params.y * micro * mix(1.0, 0.92 + 0.16 * blotch, fur)
        * mix(1.0, ao, 0.35);
    if (view == 1u) {
        return make_flat(albedo, n, vel);
    }
    if (in.machine.x > 0.0) {
        return make_opaque(fauna_metal(in, n, dist), n, vel);
    }
    // Glossy parts (eyes, nose, hooves) have no fur.
    let rough = mix(0.3, in.params.x, fur);
    var l = shade_surface(in.rel, n, n, albedo, rough, ao);
    // Velvet sheen of a coat: light scattered by hair tips brightens the silhouette.
    let vdir = -in.rel / max(dist, 1.0e-4);
    let rim = pow(1.0 - clamp(dot(n, vdir), 0.0, 1.0), 3.0) * fur;
    l.direct = l.direct * (1.0 + 0.7 * rim);
    l.ambient = l.ambient + albedo * sky_irr_up() * (0.22 * rim * ao);
    l.direct += in.color.rgb * (FAUNA_OPTICS_RADIANCE * in.machine.y);
    return make_opaque(l, n, vel);
}
