//! Procedural armoured quadruped: the mesh of a `mechanical` species on the same [`Rig`] and
//! bones as the animals.
//!
//! Every part is a closed loft of chamfered (eight-sided) sections with flat shading: each
//! triangle has its own vertices and its face normal, so plates keep hard edges. Parts are bound
//! rigidly to one bone, like the segments of a real machine; only the waist bends. The chamfers
//! carry the accent colour (bare metal where the paint wore off). All surfaces but the visor are
//! marked as metal; the visor glows in the species' optics colour.

use super::mesh::{Detail, FaunaMesh, FaunaVertex, GLOW_BIT, METAL_BIT, pack_skin, ss};
use super::{Rig, bone, is_front, side};
use cw_core::glam::Vec3;

/// Corners of a section.
const CORNERS: usize = 8;

/// A chamfered rectangle: centre, unit axes, half sizes along them and the chamfer as a share of
/// the smaller half size.
#[derive(Clone, Copy, Debug)]
struct Section {
    c: Vec3,
    x: Vec3,
    y: Vec3,
    a: f32,
    b: f32,
    chamfer: f32,
}

impl Section {
    /// The corners, counter-clockwise seen along `x` cross `y`; the edge from an odd corner to
    /// the next is a chamfer.
    fn corners(&self) -> [Vec3; CORNERS] {
        let k = self.chamfer * self.a.min(self.b);
        let (a, b) = (self.a, self.b);
        [
            (a, k - b),
            (a, b - k),
            (a - k, b),
            (k - a, b),
            (-a, b - k),
            (-a, k - b),
            (k - a, -b),
            (a - k, -b),
        ]
        .map(|(u, v)| self.c + self.x * u + self.y * v)
    }
}

/// How the faces of a part look and move.
#[derive(Clone, Copy, Debug)]
struct Plate {
    color: Vec3,
    /// Colour of the chamfers.
    edge: Vec3,
    ao: f32,
    bone: usize,
    /// Second bone and the `z` range over which it takes over.
    blend: Option<(usize, f32, f32)>,
    glow: bool,
}

/// Appends a closed part through `sections` (at least two).
fn loft(m: &mut FaunaMesh, sections: &[Section], plate: Plate) {
    let rings: Vec<[Vec3; CORNERS]> = sections.iter().map(Section::corners).collect();
    let (Some(first), Some(last)) = (rings.first(), rings.last()) else {
        return;
    };
    let mut tris: Vec<([Vec3; 3], bool)> = Vec::new();
    for w in rings.windows(2) {
        for k in 0..CORNERS {
            let n = (k + 1) % CORNERS;
            let chamfer = k % 2 == 1;
            tris.push(([w[0][k], w[0][n], w[1][n]], chamfer));
            tris.push(([w[0][k], w[1][n], w[1][k]], chamfer));
        }
    }
    for k in 1..CORNERS - 1 {
        tris.push(([first[0], first[k + 1], first[k]], false));
        tris.push(([last[0], last[k], last[k + 1]], false));
    }
    let volume: f32 = tris.iter().map(|([a, b, c], _)| a.dot(b.cross(*c))).sum();
    let start = m.indices.len() as u32;
    for ([a, b, c], chamfer) in tris {
        let (b, c) = if volume < 0.0 { (c, b) } else { (b, c) };
        let normal = (b - a).cross(c - a).normalize_or(Vec3::Y).to_array();
        let col = if chamfer { plate.edge } else { plate.color };
        let flags = if plate.glow { GLOW_BIT } else { METAL_BIT };
        for p in [a, b, c] {
            let (b1, w1) = plate
                .blend
                .map_or((plate.bone, 0.0), |(b1, z0, z1)| (b1, ss(z0, z1, p.z)));
            m.indices.push(m.vertices.len() as u32);
            m.vertices.push(FaunaVertex {
                pos: p.to_array(),
                normal,
                color: [col.x, col.y, col.z, plate.ao],
                skin: pack_skin(plate.bone, b1, w1, 0.0) | flags,
            });
        }
    }
    m.parts.push((start, m.indices.len() as u32));
}

/// Builds the machine on `rig`.
pub(super) fn build(rig: &Rig, detail: Detail) -> FaunaMesh {
    let mut m = FaunaMesh::default();
    let near = detail == Detail::Near;
    trunk(&mut m, rig, near);
    head(&mut m, rig, near);
    tail(&mut m, rig);
    for leg in 0..4 {
        limb(&mut m, rig, near, leg);
    }
    m
}

fn armour(rig: &Rig, bone: usize) -> Plate {
    Plate {
        color: rig.colors.coat,
        edge: rig.colors.accent,
        ao: 1.0,
        bone,
        blend: None,
        glow: false,
    }
}

/// Unpainted joints and the undercarriage between the plates.
fn joint(rig: &Rig, bone: usize) -> Plate {
    Plate {
        color: rig.colors.belly,
        edge: rig.colors.belly,
        ao: 0.8,
        ..armour(rig, bone)
    }
}

/// Sections across the trunk from `(z, top, bottom, half width)`.
fn across(profile: &[(f32, f32, f32, f32)], chamfer: f32) -> Vec<Section> {
    profile
        .iter()
        .map(|&(z, top, bottom, a)| Section {
            c: Vec3::new(0.0, 0.5 * (top + bottom), z),
            x: Vec3::X,
            y: Vec3::Y,
            a,
            b: 0.5 * (top - bottom),
            chamfer,
        })
        .collect()
}

fn trunk(m: &mut FaunaMesh, rig: &Rig, near: bool) {
    let (l, h, r, d) = (rig.length_m, rig.shoulder_m, rig.torso_r_m, rig.chest_d_m);
    let (yc, top, dr, yr) = (rig.chest_y_m, rig.rump_top_m, rig.rump_d_m, rig.rump_y_m);
    // The chest block, a wedge at the front.
    let chest = [
        (-0.03 * l, h - 0.12 * d, yc - 0.55 * d, 0.8 * r),
        (0.08 * l, h, yc - 0.8 * d, r),
        (0.35 * l, h, yc - d, r),
        (0.47 * l, h - 0.4 * d, yc - 0.75 * d, 0.7 * r),
        (0.54 * l, h - 0.75 * d, yc - 0.45 * d, 0.42 * r),
    ];
    loft(m, &across(&chest, 0.45), armour(rig, bone::CHEST));
    let pelvis = [
        (-0.53 * l, top - 0.5 * dr, yr - 0.2 * dr, 0.5 * r),
        (-0.45 * l, top - 0.08 * dr, yr - 0.7 * dr, 0.85 * r),
        (-0.24 * l, top, yr - 0.95 * dr, 0.92 * r),
        (-0.15 * l, top - 0.14 * dr, yr - 0.6 * dr, 0.75 * r),
    ];
    loft(m, &across(&pelvis, 0.45), armour(rig, bone::PELVIS));
    // The flexible waist runs from inside the one block to inside the other.
    let (lo, hi) = (yc - 0.4 * d, h - 0.35 * d);
    let waist = [
        (-0.22 * l, hi, lo, 0.62 * r),
        (-0.09 * l, hi, lo, 0.6 * r),
        (0.04 * l, hi, lo, 0.62 * r),
    ];
    let bend = Plate {
        blend: Some((bone::CHEST, -0.16 * l, -0.02 * l)),
        ..joint(rig, bone::PELVIS)
    };
    loft(m, &across(&waist, 0.5), bend);
    if !near {
        return;
    }
    // Overlapping dorsal plates, each rising towards its rear edge.
    for (z, y, bone) in [
        (0.24 * l, h, bone::CHEST),
        (0.06 * l, h, bone::CHEST),
        (-0.32 * l, top, bone::PELVIS),
    ] {
        let t = 0.09 * d;
        let plate = [
            (z - 0.1 * l, y + 2.2 * t, y - t, 0.5 * r),
            (z + 0.1 * l, y + 0.6 * t, y - t, 0.6 * r),
        ];
        loft(m, &across(&plate, 0.4), armour(rig, bone));
    }
}

fn head(m: &mut FaunaMesh, rig: &Rig, near: bool) {
    let (base, top) = (rig.joints[bone::NECK], rig.joints[bone::HEAD]);
    let (r, d, cr, hl) = (
        rig.torso_r_m,
        rig.chest_d_m,
        rig.cranium_r_m,
        rig.head_len_m,
    );
    let dir = (top - base).normalize_or(Vec3::Z);
    let neck = |c: Vec3, a: f32, b: f32| Section {
        c,
        x: Vec3::X,
        y: dir.cross(Vec3::X),
        a,
        b,
        chamfer: 0.55,
    };
    let neck = [
        neck(base - dir * (0.3 * d), 0.5 * r, 0.5 * d),
        neck(top + dir * (0.2 * cr), 0.55 * cr, 0.6 * cr),
    ];
    loft(m, &neck, joint(rig, bone::NECK));
    // Along the head from the neck joint (0) to the tip (1); heights in skull radii.
    let at = |t: f32, up: f32, a: f32, b: f32, chamfer: f32| Section {
        c: top + rig.head_dir * (t * hl) + rig.head_up * (up * cr),
        x: Vec3::X,
        y: rig.head_up,
        a: a * cr,
        b: b * cr,
        chamfer,
    };
    let skull = [
        at(-0.3, 0.05, 0.62, 0.6, 0.45),
        at(-0.08, 0.0, 1.0, 0.95, 0.45),
        at(0.3, -0.08, 0.95, 0.85, 0.45),
        at(0.62, -0.3, 0.7, 0.55, 0.45),
        at(0.95, -0.45, 0.4, 0.32, 0.45),
    ];
    loft(m, &skull, armour(rig, bone::HEAD));
    // The visor: a band across the brow that wraps around to both sides.
    let visor = |s: f32| Section {
        c: top + rig.head_dir * (0.44 * hl) + rig.head_up * (0.4 * cr) + Vec3::X * (s * 0.9 * cr),
        x: rig.head_dir,
        y: rig.head_up,
        a: 0.13 * hl,
        b: 0.17 * cr,
        chamfer: 0.5,
    };
    let glow = rig.eye_glow;
    let color = glow.unwrap_or(rig.colors.extremity);
    let lens = Plate {
        color,
        edge: color,
        glow: glow.is_some(),
        ..armour(rig, bone::HEAD)
    };
    loft(m, &[visor(-1.0), visor(1.0)], lens);
    if !near {
        return;
    }
    let jaw = [
        at(0.0, -0.95, 0.55, 0.2, 0.4),
        at(0.78, -0.85, 0.34, 0.14, 0.4),
    ];
    loft(m, &jaw, joint(rig, bone::HEAD));
    // Sensor fins where an animal has ears.
    for s in [1.0, -1.0] {
        let (axis, width) = rig.ear_axes(s);
        let root = rig.ear_base(s) - axis * (0.15 * rig.ear_len_m);
        let fin = |t: f32, w: f32| Section {
            c: root + axis * (t * rig.ear_len_m),
            x: width,
            y: axis.cross(width),
            a: 0.5 * w * rig.ear_w_m,
            b: 0.09 * w * rig.ear_w_m,
            chamfer: 0.5,
        };
        let fin = [fin(0.0, 1.0), fin(0.55, 0.8), fin(1.1, 0.25)];
        loft(m, &fin, armour(rig, bone::HEAD));
    }
}

/// A whip antenna in two rigid pieces.
fn tail(m: &mut FaunaMesh, rig: &Rig) {
    let (root, mid) = (rig.joints[bone::TAIL], rig.joints[bone::TAIL_TIP]);
    let dir = (mid - root).normalize_or(Vec3::NEG_Z);
    let tip = root + dir * rig.tail_len_m;
    let rod = |c: Vec3, r: f32| Section {
        c,
        x: Vec3::X,
        y: dir.cross(Vec3::X),
        a: r * rig.tail_r_m,
        b: r * rig.tail_r_m,
        chamfer: 0.58,
    };
    let into = dir * (1.5 * rig.tail_r_m);
    let base = [rod(root - into, 1.0), rod(mid, 0.7)];
    loft(m, &base, joint(rig, bone::TAIL));
    let whip = [rod(mid - into, 0.5), rod(tip, 0.22)];
    loft(m, &whip, joint(rig, bone::TAIL_TIP));
}

fn limb(m: &mut FaunaMesh, rig: &Rig, near: bool, leg: usize) {
    let (hip, knee, ankle) = (
        rig.joints[bone::UPPER + leg],
        rig.joints[bone::LOWER + leg],
        rig.joints[bone::FOOT + leg],
    );
    let (t, r, sd) = (rig.leg_t_m, rig.torso_r_m, side(leg));
    let width = rig.leg_top_r_m[leg];
    // The legs hang outside the hull, so that the blocks do not swallow them.
    let out = Vec3::X * (sd * 0.35 * r);
    let across = |c: Vec3, a: f32, b: f32| Section {
        c,
        x: Vec3::X,
        y: Vec3::Z,
        a,
        b,
        chamfer: 0.45,
    };
    let upper = [
        across(
            hip + out + Vec3::Y * (0.5 * width),
            0.5 * width,
            0.9 * width,
        ),
        across(
            hip + out - Vec3::Y * (0.4 * width),
            0.55 * width,
            1.1 * width,
        ),
        across(knee + out * 0.5, 0.55 * t, 0.7 * t),
    ];
    loft(m, &upper, armour(rig, bone::UPPER + leg));
    // The shin bulges backwards on the front legs and forwards on the hind ones.
    let bulge = Vec3::Z * if is_front(leg) { -0.25 * t } else { 0.25 * t };
    let shin = [
        across(knee + out * 0.5, 0.5 * t, 0.6 * t),
        across(
            knee.lerp(ankle, 0.25) + out * 0.35 + bulge,
            0.55 * t,
            0.85 * t,
        ),
        across(ankle, 0.34 * t, 0.4 * t),
    ];
    loft(m, &shin, armour(rig, bone::LOWER + leg));
    let (af, fl) = (rig.ankle_m[leg], rig.foot_len_m[leg]);
    // Heights above the ground, which lies `af` below the ankle joint.
    let sole = |y: f32, a: f32, b: f32| across(ankle + Vec3::new(0.0, y - af, 0.2 * fl), a, b);
    let foot = [
        sole(0.0, 0.62 * t, 0.62 * fl),
        sole(0.6 * af, 0.6 * t, 0.58 * fl),
        sole(1.3 * af, 0.34 * t, 0.3 * fl),
    ];
    let rubber = Plate {
        color: rig.colors.extremity,
        edge: rig.colors.extremity,
        ..armour(rig, bone::FOOT + leg)
    };
    loft(m, &foot, rubber);
    if !near {
        return;
    }
    // Joint drums across the hip and the knee.
    let mut drum = |c: Vec3, half: f32, rad: f32, bone: usize| {
        let disc = |s: f32| Section {
            c: c + Vec3::X * (s * half),
            x: Vec3::Z,
            y: Vec3::Y,
            a: rad,
            b: rad,
            chamfer: 0.58,
        };
        loft(m, &[disc(-1.0), disc(1.0)], joint(rig, bone));
    };
    drum(hip + out, 0.7 * width, 0.5 * width, bone::UPPER + leg);
    drum(knee + out * 0.5, 0.75 * t, 0.6 * t, bone::LOWER + leg);
}
