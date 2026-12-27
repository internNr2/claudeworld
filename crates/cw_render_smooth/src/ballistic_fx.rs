//! What one sees of shots: glowing tracers, sparks that fly off an impact and short flashes of
//! light at the muzzle and where something hits (R12 stage 1).
//!
//! [`BallisticFx`] is plain data on the CPU: the application tells it what happened, advances it
//! once per frame and hands the [`Bolt`]s to [`crate::SmoothRenderer::set_bolts`] (drawn as glowing
//! capsules in the ambient particle pass) and the flashes to the point lights. It is for the eye
//! alone and repeats exactly for the same calls.

use crate::micro_devices::srgb_to_linear;
use cw_core::glam::{DVec3, Vec3};
use cw_core::rng::{Pcg32, derive_seed};
use cw_render::PointLight;

/// Most tracers and sparks drawn in a frame.
pub const MAX_BOLTS: usize = 640;
/// Most sparks alive; the oldest go first.
const MAX_SPARKS: usize = 512;
/// Most flashes alive; the oldest go first.
const MAX_FLASHES: usize = 12;
/// Sparks of an impact at strength 1.
const SPARKS_PER_IMPACT: f32 = 70.0;
const SPARK_LIFE_S: (f32, f32) = (0.18, 0.75);
const SPARK_SPEED_M_S: (f32, f32) = (1.5, 9.0);
const SPARK_HALF_WIDTH_M: f32 = 0.006;
/// A spark is drawn as long as it flies in this time, s.
const SPARK_TRAIL_S: f32 = 0.014;
const SPARK_RADIANCE: f32 = 3.0;
/// Air resistance of a spark, 1/s.
const SPARK_DRAG_PER_S: f32 = 2.2;
const GRAVITY_M_S2: f32 = 9.81;
/// A tracer is as long as it flies in this time, s, within these limits, m.
const TRACER_TRAIL_S: f64 = 0.014;
const TRACER_LENGTH_M: (f64, f64) = (0.3, 1.8);
const TRACER_HALF_WIDTH_M: f32 = 0.035;
/// Life of a flash, s, and its light at strength 1.
const MUZZLE_FLASH_S: f32 = 0.07;
const IMPACT_FLASH_S: f32 = 0.16;
const FLASH_INTENSITY: f32 = 9.0;
const FLASH_RADIUS_M: f32 = 8.0;
/// Emissive intensity from which a projectile flashes at full strength.
const FULL_EMISSIVE: f32 = 6.0;

/// A glowing capsule: a tracer or a spark.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bolt {
    /// Its middle, world metres.
    pub centre_m: DVec3,
    /// Unit vector from the tail to the head.
    pub axis: Vec3,
    /// Half the length between the round ends, m.
    pub half_length_m: f32,
    /// Half width, m.
    pub half_width_m: f32,
    /// Linear colour.
    pub color: [f32; 3],
    /// Brightness (a firefly at full flash is 1).
    pub radiance: f32,
    /// How far it moved since the last frame, m (for the temporal upscaler).
    pub step_m: Vec3,
}

/// A projectile as it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tracer {
    /// Where it is, world metres.
    pub pos_m: DVec3,
    /// How far it has flown, m: the tail does not reach behind the muzzle.
    pub flown_m: f64,
    /// Velocity, m/s.
    pub vel_m_s: DVec3,
    /// Its colour.
    pub color_srgb: (u8, u8, u8),
    /// Its emissive intensity.
    pub emissive: f32,
}

/// A hit as it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImpactLook {
    /// Where, world metres.
    pub pos_m: DVec3,
    /// Unit normal of what was hit.
    pub normal: Vec3,
    /// Velocity of the projectile, m/s.
    pub vel_m_s: DVec3,
    /// Colour of the projectile.
    pub color_srgb: (u8, u8, u8),
    /// Its emissive intensity.
    pub emissive: f32,
    /// How readily the surface sparks, 0 to 1.
    pub sparkle: f32,
    /// Tells the sparks of one impact from those of another.
    pub seed: u64,
}

#[derive(Clone, Copy, Debug)]
struct Spark {
    pos_m: DVec3,
    vel_m_s: Vec3,
    step_m: Vec3,
    left_s: f32,
    life_s: f32,
    color: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
struct Flash {
    pos_m: DVec3,
    color: [f32; 3],
    strength: f32,
    left_s: f32,
    life_s: f32,
}

/// The tracers, sparks and flashes of the moment.
#[derive(Clone, Debug, Default)]
pub struct BallisticFx {
    sparks: Vec<Spark>,
    flashes: Vec<Flash>,
    bolts: Vec<Bolt>,
}

fn linear((r, g, b): (u8, u8, u8)) -> [f32; 3] {
    [r, g, b].map(srgb_to_linear)
}

/// Strength of the flash and the sparks of a projectile, 0 to 1.
fn strength(emissive: f32) -> f32 {
    (emissive / FULL_EMISSIVE).clamp(0.0, 1.0)
}

fn between(rng: &mut Pcg32, (lo, hi): (f32, f32)) -> f32 {
    lo + (hi - lo) * rng.next_f32()
}

/// Appends to a list that forgets the oldest beyond `max`.
fn push_bounded<T>(list: &mut Vec<T>, item: T, max: usize) {
    if list.len() >= max {
        list.remove(0);
    }
    list.push(item);
}

impl BallisticFx {
    /// Lets the sparks fly and the flashes fade for `dt_s`. Call it before what happened in the
    /// frame is added.
    pub fn advance(&mut self, dt_s: f32) {
        let keep = (-SPARK_DRAG_PER_S * dt_s).exp();
        self.sparks.retain_mut(|s| {
            s.left_s -= dt_s;
            s.vel_m_s.y -= GRAVITY_M_S2 * dt_s;
            s.vel_m_s *= keep;
            s.step_m = s.vel_m_s * dt_s;
            s.pos_m += s.step_m.as_dvec3();
            s.left_s > 0.0
        });
        self.flashes.retain_mut(|f| {
            f.left_s -= dt_s;
            f.left_s > 0.0
        });
    }

    /// The flash of a shot at `pos_m`.
    pub fn muzzle(&mut self, pos_m: DVec3, color_srgb: (u8, u8, u8), emissive: f32) {
        self.flash(pos_m, color_srgb, 0.7 * strength(emissive), MUZZLE_FLASH_S);
    }

    /// The sparks and the flash of a hit.
    pub fn impact(&mut self, look: &ImpactLook) {
        let strength = strength(look.emissive);
        // Off the surface, so that it lights what it hit.
        let at_m = look.pos_m + look.normal.as_dvec3() * 0.12;
        self.flash(at_m, look.color_srgb, strength, IMPACT_FLASH_S);
        let color = linear(look.color_srgb);
        let mut rng = Pcg32::from_seed(derive_seed(0x5AB4_2217, &[look.seed]));
        let count = (SPARKS_PER_IMPACT * look.sparkle.clamp(0.0, 1.0) * (0.15 + 0.85 * strength))
            .round() as u32;
        // They leave around the mirrored flight direction.
        let flight = look.vel_m_s.as_vec3().normalize_or_zero();
        let mirrored = flight - 2.0 * flight.dot(look.normal) * look.normal;
        for _ in 0..count {
            let mut side = || 2.0 * rng.next_f32() - 1.0;
            let scatter = Vec3::new(side(), side(), side());
            let dir = 0.8 * look.normal + 0.5 * mirrored + 0.9 * scatter;
            // None flies into the surface.
            let dir = dir + look.normal * (0.1 - dir.dot(look.normal)).max(0.0);
            // Many are slow and few are fast.
            let quick = rng.next_f32();
            let speed = SPARK_SPEED_M_S.0 + (SPARK_SPEED_M_S.1 - SPARK_SPEED_M_S.0) * quick * quick;
            let life_s = between(&mut rng, SPARK_LIFE_S);
            let spark = Spark {
                pos_m: look.pos_m + look.normal.as_dvec3() * 0.02,
                vel_m_s: dir.normalize_or(look.normal) * speed,
                step_m: Vec3::ZERO,
                left_s: life_s,
                life_s,
                color,
            };
            push_bounded(&mut self.sparks, spark, MAX_SPARKS);
        }
    }

    fn flash(&mut self, pos_m: DVec3, color_srgb: (u8, u8, u8), strength: f32, life_s: f32) {
        if strength > 0.0 {
            let flash = Flash {
                pos_m,
                color: linear(color_srgb),
                strength,
                left_s: life_s,
                life_s,
            };
            push_bounded(&mut self.flashes, flash, MAX_FLASHES);
        }
    }

    /// Everything that glows: the projectiles in flight (seen `dt_s` after the last frame), then
    /// the sparks; at most [`MAX_BOLTS`].
    pub fn bolts(&mut self, tracers: &[Tracer], dt_s: f32) -> &[Bolt] {
        self.bolts.clear();
        let drawn = tracers.iter().filter_map(|t| tracer_bolt(t, dt_s));
        let sparks = self.sparks.iter().map(spark_bolt);
        self.bolts.extend(drawn.chain(sparks).take(MAX_BOLTS));
        &self.bolts
    }

    /// Appends the light of the flashes, and of the projectiles in flight.
    pub fn append_lights(&self, tracers: &[Tracer], out: &mut Vec<PointLight>) {
        out.extend(self.flashes.iter().map(|f| {
            let left = f.left_s / f.life_s;
            PointLight {
                position_m: f.pos_m.to_array(),
                radius_m: FLASH_RADIUS_M,
                color: f.color,
                intensity: FLASH_INTENSITY * f.strength * left * left,
                flicker: 0.0,
            }
        }));
        out.extend(
            tracers
                .iter()
                .filter(|t| t.emissive > 0.0)
                .map(|t| PointLight {
                    position_m: t.pos_m.to_array(),
                    radius_m: 0.6 * FLASH_RADIUS_M,
                    color: linear(t.color_srgb),
                    intensity: 0.25 * FLASH_INTENSITY * strength(t.emissive),
                    flicker: 0.0,
                }),
        );
    }

    /// Sparks in the air.
    pub fn spark_count(&self) -> usize {
        self.sparks.len()
    }
}

/// The capsule of a projectile, its head where the projectile is.
fn tracer_bolt(t: &Tracer, dt_s: f32) -> Option<Bolt> {
    let axis = t.vel_m_s.try_normalize()?;
    let length_m = (t.vel_m_s.length() * TRACER_TRAIL_S)
        .clamp(TRACER_LENGTH_M.0, TRACER_LENGTH_M.1)
        .min(t.flown_m.max(0.0));
    Some(Bolt {
        centre_m: t.pos_m - axis * (0.5 * length_m),
        axis: axis.as_vec3(),
        half_length_m: 0.5 * length_m as f32,
        half_width_m: TRACER_HALF_WIDTH_M,
        color: linear(t.color_srgb),
        radiance: t.emissive,
        step_m: t.vel_m_s.as_vec3() * dt_s,
    })
}

/// The streak of a spark: it dims as it cools.
fn spark_bolt(s: &Spark) -> Bolt {
    let speed = s.vel_m_s.length();
    let left = s.left_s / s.life_s;
    Bolt {
        centre_m: s.pos_m,
        axis: s.vel_m_s.normalize_or(Vec3::Y),
        half_length_m: 0.5 * speed * SPARK_TRAIL_S,
        half_width_m: SPARK_HALF_WIDTH_M,
        color: s.color,
        radiance: SPARK_RADIANCE * left,
        step_m: s.step_m,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOK: ImpactLook = ImpactLook {
        pos_m: DVec3::new(5000.0, 40.0, 3000.0),
        normal: Vec3::NEG_X,
        vel_m_s: DVec3::new(140.0, 0.0, 0.0),
        color_srgb: (255, 200, 120),
        emissive: 6.0,
        sparkle: 1.0,
        seed: 9,
    };

    #[test]
    fn sparks_leave_the_surface_glow_and_die() {
        let mut fx = BallisticFx::default();
        fx.impact(&LOOK);
        assert_eq!(fx.spark_count(), SPARKS_PER_IMPACT as usize);
        fx.advance(1.0 / 60.0);
        let bolts = fx.bolts(&[], 1.0 / 60.0).to_vec();
        assert_eq!(bolts.len(), fx.spark_count());
        for b in &bolts {
            assert!(b.centre_m.x < LOOK.pos_m.x, "none in the wall");
            assert!((b.axis.length() - 1.0).abs() < 1e-4 && b.radiance > 0.0);
        }
        let mut lights = Vec::new();
        fx.append_lights(&[], &mut lights);
        assert_eq!(lights.len(), 1);
        for _ in 0..60 {
            fx.advance(1.0 / 60.0);
        }
        lights.clear();
        fx.append_lights(&[], &mut lights);
        assert!(lights.is_empty() && fx.spark_count() == 0);
        assert!(fx.bolts(&[], 0.0).is_empty());
    }

    #[test]
    fn the_same_impact_looks_the_same_and_a_dull_one_sparks_less() {
        let sparks = |look: &ImpactLook| {
            let mut fx = BallisticFx::default();
            fx.impact(look);
            fx.bolts(&[], 0.0).to_vec()
        };
        let bright = sparks(&LOOK);
        assert_eq!(bright, sparks(&LOOK));
        assert_ne!(bright, sparks(&ImpactLook { seed: 10, ..LOOK }));
        let stone = ImpactLook {
            emissive: 0.5,
            ..LOOK
        };
        assert!((1..bright.len() / 2).contains(&sparks(&stone).len()));
        let earth = ImpactLook {
            sparkle: 0.0,
            ..LOOK
        };
        assert!(sparks(&earth).is_empty());
    }

    #[test]
    fn a_tracer_trails_its_projectile_but_not_through_the_muzzle() {
        let mut fx = BallisticFx::default();
        let tracer = |flown_m| Tracer {
            pos_m: DVec3::new(10.0, 2.0, 0.0),
            flown_m,
            vel_m_s: DVec3::new(100.0, 0.0, 0.0),
            color_srgb: (80, 180, 255),
            emissive: 8.0,
        };
        let b = fx.bolts(&[tracer(50.0)], 0.01)[0];
        let head = b.centre_m.x + f64::from(b.half_length_m);
        assert!((head - 10.0).abs() < 1e-6 && b.half_length_m > 0.6);
        assert_eq!(b.step_m, Vec3::new(1.0, 0.0, 0.0));
        let young = fx.bolts(&[tracer(0.2)], 0.01)[0];
        assert!((young.half_length_m - 0.1).abs() < 1e-6);
        let mut lights = Vec::new();
        fx.append_lights(&[tracer(1.0)], &mut lights);
        assert!(lights[0].color[2] > lights[0].color[0]);
    }

    #[test]
    fn a_long_fight_stays_within_bounds() {
        let mut fx = BallisticFx::default();
        for seed in 0..100 {
            fx.impact(&ImpactLook { seed, ..LOOK });
        }
        assert_eq!(fx.spark_count(), MAX_SPARKS);
        let mut lights = Vec::new();
        fx.append_lights(&[], &mut lights);
        assert_eq!(lights.len(), MAX_FLASHES);
    }
}
