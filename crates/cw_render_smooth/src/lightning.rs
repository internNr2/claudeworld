//! Lightning as it is drawn: the forked channel of a strike, the flicker of its light and the
//! flash it throws on the storm clouds, the rain and the ground.
//!
//! The application decides when and where lightning strikes and hands the renderer one
//! [`LightningStrike`] per frame ([`crate::SmoothRenderer::set_lightning`]). The channel is a pure
//! function of the strike's seed ([`channel`]), drawn as glowing strips in the ambient particle
//! pass; the flash is one `vec4` of the `Env` uniform. Without a strike neither costs anything.

use cw_core::glam::{DVec3, Vec3};
use cw_core::rng::{Pcg32, derive_seed};

/// How long a strike is seen, s.
pub const STRIKE_S: f32 = 0.18;
/// Most pieces of a channel with its branches.
pub const MAX_PIECES: usize = MAIN_PIECES + BRANCHES * (BRANCH_PIECES + TWIG_PIECES);
/// Pieces of the main channel, of each branch and of the twig on it (powers of two: every level
/// of detail halves the pieces).
const MAIN_PIECES: usize = 256;
const BRANCH_PIECES: usize = 32;
const TWIG_PIECES: usize = 8;
const BRANCHES: usize = 11;
/// Sideways displacement of the middle of a piece when it is halved, as a share of its length: for
/// pieces shorter than the length below, m. Longer ones bend less, so that the channel as a whole
/// comes down fairly straight.
const JAGGEDNESS: f32 = 0.2;
const JAGGED_BELOW_M: f32 = 90.0;
/// The channel is at least this long, m (a strike on a peak near the cloud base).
const MIN_HEIGHT_M: f64 = 300.0;
/// The top of the channel lies up to this share of its height to the side of its foot.
const SLANT: f32 = 0.18;
/// Half width of the glowing strip, m, and of that of a branch and a twig as a share of it.
const HALF_WIDTH_M: f32 = 1.2;
const BRANCH_WIDTH: f32 = 0.7;
const TWIG_WIDTH: f32 = 0.5;
/// Brightness of a branch and of a twig as a share of the channel's.
const BRANCH_RADIANCE: f32 = 0.45;
const TWIG_RADIANCE: f32 = 0.22;
/// The flash lights the scene from this share of the channel's height.
const LIGHT_HEIGHT: f64 = 0.2;
const CHANNEL_STREAM: u64 = 0x4c49_4748;

/// A strike at one moment of its short life.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightningStrike {
    /// Gives the shape of the channel.
    pub seed: u64,
    /// Where it meets the ground, world metres.
    pub ground_m: DVec3,
    /// Time since it struck, s.
    pub age_s: f32,
}

/// A straight piece of a channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelPiece {
    /// Upper end, m from the foot of the channel.
    pub from_m: Vec3,
    /// Lower end, m from the foot of the channel.
    pub to_m: Vec3,
    /// Half width of the glowing strip, m.
    pub half_width_m: f32,
    /// Brightness, 1 for the main channel.
    pub radiance: f32,
}

/// Brightness of a strike `age_s` after it began, 0 to 1: the first stroke at full strength, a
/// lull, a second stroke down the same channel, and dark again after [`STRIKE_S`].
pub fn flicker(age_s: f32) -> f32 {
    /// Start of the second stroke, s, its strength, and the time constant of both, s.
    const SECOND_S: f32 = 0.085;
    const SECOND: f32 = 0.8;
    const DECAY_S: f32 = 0.028;
    if !(0.0..STRIKE_S).contains(&age_s) {
        return 0.0;
    }
    let stroke = |since_s: f32| {
        if since_s < 0.0 {
            0.0
        } else {
            (-since_s / DECAY_S).exp()
        }
    };
    let light = stroke(age_s).max(SECOND * stroke(age_s - SECOND_S));
    // The glow runs out before the strike ends.
    light * ((STRIKE_S - age_s) / 0.02).min(1.0)
}

/// The pieces of the jagged line from `a` to `b` in `2^levels` pieces (midpoint displacement).
fn jagged(rng: &mut Pcg32, a: Vec3, b: Vec3, levels: u32) -> Vec<Vec3> {
    let mut points = vec![a, b];
    for _ in 0..levels {
        let mut finer = Vec::with_capacity(2 * points.len());
        for w in points.windows(2) {
            let along = w[1] - w[0];
            let mut side = || 2.0 * rng.next_f32() - 1.0;
            let off = Vec3::new(side(), side(), side());
            // Square to the piece, so that the line never doubles back.
            let dir = along.normalize_or(Vec3::NEG_Y);
            let reach = JAGGEDNESS * along.length().min(JAGGED_BELOW_M);
            let off = (off - dir * off.dot(dir)) * reach;
            finer.extend([w[0], 0.5 * (w[0] + w[1]) + off]);
        }
        finer.push(b);
        points = finer;
    }
    points
}

/// The forked channel of a strike from `height_m` over its foot: the main channel first, then the
/// branches, which leave it downwards and end in the air. The same seed gives the same channel.
pub fn channel(seed: u64, height_m: f32) -> Vec<ChannelPiece> {
    let mut rng = Pcg32::from_seed(derive_seed(seed, &[CHANNEL_STREAM]));
    let mut out = Vec::with_capacity(MAX_PIECES);
    let mut add = |points: &[Vec3], width: f32, radiance: (f32, f32)| {
        let n = points.len().saturating_sub(1).max(1) as f32;
        out.extend(points.windows(2).enumerate().map(|(i, w)| ChannelPiece {
            from_m: w[0],
            to_m: w[1],
            half_width_m: HALF_WIDTH_M * width,
            radiance: radiance.0 + (radiance.1 - radiance.0) * i as f32 / n,
        }));
    };
    let turn = rng.next_f32() * std::f32::consts::TAU;
    let slant = SLANT * height_m * rng.next_f32();
    let top = Vec3::new(slant * turn.cos(), height_m, slant * turn.sin());
    let main = jagged(&mut rng, top, Vec3::ZERO, MAIN_PIECES.ilog2());
    add(&main, 1.0, (1.0, 1.0));
    for k in 0..BRANCHES {
        // One in each stretch of the channel, closer together near the ground, where it is seen.
        let share = (k as f32 + 0.2 + 0.6 * rng.next_f32()) / BRANCHES as f32;
        let height = share * share * 0.9 + 0.05;
        let at = main[((1.0 - height) * MAIN_PIECES as f32) as usize];
        let limb = |rng: &mut Pcg32, from: Vec3, length: f32| {
            let turn = rng.next_f32() * std::f32::consts::TAU;
            let lean = 0.5 + 0.6 * rng.next_f32();
            let dir = Vec3::new(
                lean.sin() * turn.cos(),
                -lean.cos(),
                lean.sin() * turn.sin(),
            );
            from + dir * length
        };
        let length = at.y * (0.35 + 0.35 * rng.next_f32());
        let tip = limb(&mut rng, at, length);
        let branch = jagged(&mut rng, at, tip, BRANCH_PIECES.ilog2());
        add(&branch, BRANCH_WIDTH, (BRANCH_RADIANCE, 0.0));
        let fork = branch[BRANCH_PIECES / 4 + (rng.next_f32() * 12.0) as usize];
        let tip = limb(&mut rng, fork, 0.4 * length);
        let twig = jagged(&mut rng, fork, tip, TWIG_PIECES.ilog2());
        add(&twig, TWIG_WIDTH, (TWIG_RADIANCE, 0.0));
    }
    out
}

/// The strike of the moment with its channel, which is computed once per strike.
#[derive(Clone, Debug, Default)]
pub(crate) struct Lightning {
    strike: Option<LightningStrike>,
    /// What `pieces` was made for: seed and height.
    made_for: Option<(u64, f32)>,
    pieces: Vec<ChannelPiece>,
}

impl Lightning {
    pub(crate) fn set(&mut self, strike: Option<LightningStrike>) {
        self.strike = strike.filter(|s| s.ground_m.is_finite() && flicker(s.age_s) > 0.0);
    }

    /// Makes the channel up to the cloud base at `base_y_m` and returns the flash as seen from
    /// `cam`: camera-relative place of the light, m, and its strength, 0 to 1.
    pub(crate) fn prepare(&mut self, base_y_m: f32, cam: DVec3) -> [f32; 4] {
        let Some(s) = self.strike else {
            return [0.0; 4];
        };
        let height_m = (f64::from(base_y_m) - s.ground_m.y).max(MIN_HEIGHT_M);
        let key = (s.seed, height_m as f32);
        if self.made_for != Some(key) {
            self.pieces = channel(s.seed, height_m as f32);
            self.made_for = Some(key);
        }
        let light = s.ground_m + DVec3::Y * (LIGHT_HEIGHT * height_m) - cam;
        light.as_vec3().extend(flicker(s.age_s)).to_array()
    }

    /// The foot of the channel, its brightness and its pieces, while there is a strike.
    pub(crate) fn drawn(&self) -> Option<(DVec3, f32, &[ChannelPiece])> {
        self.strike
            .map(|s| (s.ground_m, flicker(s.age_s), &self.pieces[..]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strike_flickers_twice_and_goes_dark() {
        assert_eq!(flicker(0.0), 1.0);
        assert_eq!(flicker(-0.01), 0.0);
        assert_eq!(flicker(STRIKE_S), 0.0);
        assert_eq!(flicker(f32::NAN), 0.0);
        let light: Vec<f32> = (0..180).map(|ms| flicker(ms as f32 * 0.001)).collect();
        assert!(light.iter().all(|l| (0.0..=1.0).contains(l)));
        let peaks = (1..light.len() - 1)
            .filter(|&i| light[i] > light[i - 1] && light[i] >= light[i + 1])
            .count();
        assert_eq!(peaks, 1, "one more stroke after the first");
        let (lull, second) = (light[80], light[86]);
        assert!(second > 5.0 * lull, "{lull} {second}");
    }

    #[test]
    fn the_channel_joins_cloud_and_ground_and_forks() {
        for seed in 0..40 {
            let c = channel(seed, 1100.0);
            assert_eq!(c.len(), MAX_PIECES);
            assert_eq!(c, channel(seed, 1100.0), "the same seed, the same channel");
            let main = &c[..MAIN_PIECES];
            assert!((main[0].from_m.y - 1100.0).abs() < 1e-3);
            assert_eq!(main[MAIN_PIECES - 1].to_m, Vec3::ZERO);
            assert!(main.windows(2).all(|w| w[0].to_m == w[1].from_m), "no gaps");
            for p in &c {
                assert!(p.from_m.is_finite() && p.to_m.is_finite() && p.half_width_m > 0.0);
                assert!((0.0..=1.0).contains(&p.radiance));
            }
            // Every branch starts on the main channel, some low enough to be seen from nearby.
            let step = BRANCH_PIECES + TWIG_PIECES;
            let feet: Vec<Vec3> = c[MAIN_PIECES..]
                .iter()
                .step_by(step)
                .map(|p| p.from_m)
                .collect();
            assert_eq!(feet.len(), BRANCHES);
            assert!(feet.iter().all(|f| main.iter().any(|p| p.from_m == *f)));
            assert!(feet.iter().any(|f| f.y < 250.0));
        }
        assert_ne!(channel(1, 1100.0), channel(2, 1100.0));
    }

    #[test]
    fn the_flash_follows_the_strike() {
        let mut l = Lightning::default();
        assert_eq!(l.prepare(1200.0, DVec3::ZERO), [0.0; 4]);
        let strike = LightningStrike {
            seed: 3,
            ground_m: DVec3::new(100.0, 200.0, 0.0),
            age_s: 0.0,
        };
        l.set(Some(strike));
        let [x, y, z, w] = l.prepare(1200.0, DVec3::new(0.0, 200.0, 0.0));
        assert_eq!((x, y, z, w), (100.0, 200.0, 0.0, 1.0));
        assert!(l.drawn().is_some_and(|d| d.2.len() == MAX_PIECES));
        l.set(Some(LightningStrike {
            age_s: 1.0,
            ..strike
        }));
        assert_eq!(l.prepare(1200.0, DVec3::ZERO)[3], 0.0);
        assert!(l.drawn().is_none());
    }
}
