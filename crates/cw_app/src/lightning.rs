//! When and where lightning strikes, and when its thunder is heard. In a superstorm of the
//! climate or in heavy rain a strike hits the ground 80 to 350 m from the camera every 6 to 18 s;
//! the renderer draws it ([`cw_render_smooth::lightning`]) and the thunder follows at the speed of
//! sound ([`cw_audio::ThunderQueue`]).
//!
//! It is for the eye and the ear alone and never touches the simulation. Number, gap, place and
//! shape of the strikes come from a fixed seed, whatever the frame rate.
//!
//! `--set lightning_demo=1` holds one strike at its brightest ahead of the camera, in any
//! weather, for screenshots.

use crate::audio::Cue;
use crate::sim_hydro::override_value;
use cw_audio::thunder::{Thunder, ThunderQueue};
use cw_core::glam::{DVec3, Vec3};
use cw_core::rng::{Pcg32, derive_seed};
use cw_render_smooth::LightningStrike;
use cw_render_smooth::lightning::STRIKE_S;
use cw_sim_climate::{ExtremeEventState, ExtremeKind};

/// `--set` key: 1 holds a strike ahead of the camera.
pub const DEMO_KEY: &str = "lightning_demo";
/// All `--set` keys of this module (so the render settings parser skips them).
pub const KEYS: [&str; 1] = [DEMO_KEY];

const SEED: u64 = 0x5354_524d;
/// Rain (0 to 1) above which it thunders without a superstorm.
const HEAVY_RAIN: f32 = 0.65;
/// Intensity of a superstorm from which it thunders.
const STORM_INTENSITY: f32 = 0.2;
/// Time between strikes in the mildest and in the most severe thunderstorm, s, and how much one
/// gap differs from it (a share). No gap is outside these two.
const GAP_S: (f64, f64) = (18.0, 6.0);
const GAP_JITTER: f64 = 0.35;
/// Horizontal distance of a strike from the camera, m.
const DISTANCE_M: (f64, f64) = (80.0, 350.0);
/// Distance of the strike of the demo, m, and how far it stands off the middle of the view.
const DEMO_DISTANCE_M: f64 = 170.0;
const DEMO_OFF_AXIS_RAD: f64 = 0.16;
/// Thunder is played from this far off, towards the strike, m: its loudness already accounts for
/// the real distance.
const HEARD_FROM_M: f64 = 5.0;

/// How severe a thunderstorm the weather is, 0 (it just thunders) to 1; `None` when it does not.
pub fn severity(rain_intensity: f32, extreme: ExtremeEventState) -> Option<f32> {
    let share = |x: f32, from: f32| (x > from).then(|| ((x - from) / (1.0 - from)).min(1.0));
    let storm = match extreme.kind {
        ExtremeKind::Superstorm => share(extreme.intensity, STORM_INTENSITY),
        _ => None,
    };
    let rain = share(rain_intensity, HEAVY_RAIN);
    match (storm, rain) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// A strike: its number gives everything but the place of the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Strike {
    seed: u64,
    /// Place relative to the camera (x, z), m.
    offset_m: [f64; 2],
}

/// Strike number `k`.
fn strike(k: u64) -> Strike {
    let seed = derive_seed(SEED, &[0, k]);
    let mut rng = Pcg32::from_seed(seed);
    let turn = f64::from(rng.next_f32()) * std::f64::consts::TAU;
    let distance = DISTANCE_M.0 + (DISTANCE_M.1 - DISTANCE_M.0) * f64::from(rng.next_f32());
    Strike {
        seed,
        offset_m: [distance * turn.cos(), distance * turn.sin()],
    }
}

/// Time from strike `k` to the next one in a storm of this severity, s.
fn gap_s(k: u64, severity: f32) -> f64 {
    let mut rng = Pcg32::from_seed(derive_seed(SEED, &[1, k]));
    let mean = GAP_S.0 + (GAP_S.1 - GAP_S.0) * f64::from(severity);
    let jitter = 1.0 + GAP_JITTER * (2.0 * f64::from(rng.next_f32()) - 1.0);
    (mean * jitter).clamp(GAP_S.1, GAP_S.0)
}

/// The camera as the strikes need it.
#[derive(Clone, Copy, Debug)]
pub struct Eye {
    /// Where it is, world metres.
    pub pos_m: DVec3,
    /// Where it looks (unit vector).
    pub forward: Vec3,
}

/// The lightning of the game.
#[derive(Debug, Default)]
pub struct LightningTool {
    demo: bool,
    /// Number of the next strike and when it falls, s (`None`: no thunderstorm).
    count: u64,
    next_s: Option<f64>,
    /// The last strike and when it fell, s.
    last: Option<(LightningStrike, f64)>,
    thunder: ThunderQueue,
}

impl LightningTool {
    /// The lightning with the `--set` overrides of [`KEYS`].
    pub fn from_overrides(overrides: &[(String, f32)]) -> Self {
        Self {
            demo: override_value(overrides, DEMO_KEY).is_some_and(|v| v > 0.5),
            ..Self::default()
        }
    }

    /// Once per frame at clock `now_s`: the strike to draw, if any. `severity` is that of the
    /// weather ([`severity`]), `ground_y_m` the height of the ground at a place (x, z).
    pub fn frame(
        &mut self,
        now_s: f64,
        severity: Option<f32>,
        eye: Eye,
        ground_y_m: impl Fn(f64, f64) -> f64,
    ) -> Option<LightningStrike> {
        if self.demo {
            if self.last.is_none() {
                let ahead = f64::from(eye.forward.z).atan2(f64::from(eye.forward.x));
                let (sin, cos) = (ahead + DEMO_OFF_AXIS_RAD).sin_cos();
                let demo = Strike {
                    offset_m: [DEMO_DISTANCE_M * cos, DEMO_DISTANCE_M * sin],
                    ..strike(0)
                };
                self.fall(demo, now_s, eye, ground_y_m);
            }
            // It stays at the brightest moment.
            return self.last.map(|(s, _)| s);
        }
        let Some(severity) = severity else {
            self.next_s = None;
            return self.seen(now_s);
        };
        let next = *self
            .next_s
            .get_or_insert_with(|| now_s + 0.5 * gap_s(self.count, severity));
        if now_s >= next {
            self.fall(strike(self.count), next, eye, ground_y_m);
            self.count += 1;
            // After a long pause the strikes that were missed are not made up for.
            let next = next + gap_s(self.count, severity);
            self.next_s = Some(next.max(now_s));
        }
        self.seen(now_s)
    }

    /// The last strike while it can still be seen.
    fn seen(&self, now_s: f64) -> Option<LightningStrike> {
        let (strike, at_s) = self.last?;
        let age_s = (now_s - at_s) as f32;
        (age_s < STRIKE_S).then_some(LightningStrike { age_s, ..strike })
    }

    fn fall(&mut self, s: Strike, at_s: f64, eye: Eye, ground_y_m: impl Fn(f64, f64) -> f64) {
        let (x, z) = (eye.pos_m.x + s.offset_m[0], eye.pos_m.z + s.offset_m[1]);
        let ground_m = DVec3::new(x, ground_y_m(x, z), z);
        let strike = LightningStrike {
            seed: s.seed,
            ground_m,
            age_s: 0.0,
        };
        self.last = Some((strike, at_s));
        self.thunder
            .push(Thunder::of_strike(ground_m, eye.pos_m, at_s));
    }

    /// The thunder that reaches `ears_m` by `now_s`.
    pub fn cues(&mut self, now_s: f64, ears_m: DVec3) -> impl Iterator<Item = Cue> + use<> {
        self.thunder.arrived(now_s).into_iter().map(move |t| {
            let towards = (t.from_m - ears_m).normalize_or(DVec3::Y);
            Cue {
                gain: t.gain,
                ..Cue::at(t.kind, ears_m + towards * HEARD_FROM_M)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_audio::SfxKind;
    use cw_audio::thunder::CRACK_RANGE_M;

    const EYE: Eye = Eye {
        pos_m: DVec3::new(2000.0, 60.0, 3000.0),
        forward: Vec3::Z,
    };

    /// Strikes (with the time they fell) and thunder (with the time it was heard) of a storm of
    /// `minutes` at `fps`.
    fn storm(fps: f64, minutes: f64, severity: f32) -> (Vec<(LightningStrike, f64)>, Vec<Cue>) {
        let mut tool = LightningTool::default();
        let (mut strikes, mut cues) = (Vec::new(), Vec::new());
        for i in 0..(minutes * 60.0 * fps) as u64 {
            let now_s = 5.0 + i as f64 / fps;
            tool.frame(now_s, Some(severity), EYE, |x, _| {
                40.0 + 0.01 * (x - 2000.0)
            });
            if strikes.last() != tool.last.as_ref() {
                strikes.extend(tool.last);
            }
            cues.extend(tool.cues(now_s, EYE.pos_m));
        }
        (strikes, cues)
    }

    #[test]
    fn strikes_repeat_whatever_the_frame_rate() {
        // Up to a second before the end: a strike in the last frame may fall between two others.
        let strikes = |fps| {
            let mut s = storm(fps, 10.0, 0.7).0;
            s.retain(|(_, at_s)| *at_s < 600.0);
            s
        };
        let a = strikes(60.0);
        assert_eq!(a, strikes(60.0));
        assert_eq!(a, strikes(144.0));
        let mut seeds: Vec<u64> = a.iter().map(|(s, _)| s.seed).collect();
        seeds.dedup();
        assert_eq!(seeds.len(), a.len(), "no two alike");
    }

    #[test]
    fn strikes_keep_their_distance_and_their_pace() {
        let mut counts = Vec::new();
        for severity in [0.0, 1.0] {
            let (strikes, _) = storm(30.0, 20.0, severity);
            for (s, _) in &strikes {
                let d = (s.ground_m - EYE.pos_m).with_y(0.0).length();
                assert!((DISTANCE_M.0..=DISTANCE_M.1).contains(&d), "{d}");
                assert!((s.ground_m.y - 40.0).abs() < 4.0, "on the ground");
            }
            for w in strikes.windows(2) {
                let gap = w[1].1 - w[0].1;
                assert!((GAP_S.1 - 1e-6..=GAP_S.0 + 1e-6).contains(&gap), "{gap}");
            }
            counts.push(strikes.len());
        }
        assert!(counts[1] > 2 * counts[0], "{counts:?}");
    }

    #[test]
    fn thunder_follows_after_the_distance_over_the_speed_of_sound() {
        let mut tool = LightningTool::default();
        let dt = 1.0 / 60.0;
        let mut heard = 0;
        let mut kinds = Vec::new();
        for i in 0..60 * 600 {
            let now_s = f64::from(i) * dt;
            tool.frame(now_s, Some(1.0), EYE, |_, _| 40.0);
            for cue in tool.cues(now_s, EYE.pos_m) {
                // The strikes are farther apart than the longest delay: it is that of the last.
                let (s, at_s) = tool.last.expect("a strike");
                let distance_m = s.ground_m.distance(EYE.pos_m);
                let late_s = now_s - at_s - distance_m / 343.0;
                assert!((0.0..=dt + 1e-9).contains(&late_s), "{late_s}");
                assert_eq!(
                    cue.kind == SfxKind::ThunderCrack,
                    distance_m < CRACK_RANGE_M
                );
                kinds.push(cue.kind);
                heard += 1;
            }
        }
        assert!(heard as u64 + 1 >= tool.count && heard > 30, "{heard}");
        assert!(kinds.contains(&SfxKind::ThunderCrack) && kinds.contains(&SfxKind::ThunderRumble));
    }

    #[test]
    fn it_thunders_in_heavy_rain_and_superstorms_only() {
        let event = |kind, intensity| ExtremeEventState {
            kind,
            intensity,
            ..ExtremeEventState::default()
        };
        let calm = ExtremeEventState::default();
        assert_eq!(severity(0.6, calm), None);
        assert_eq!(severity(1.0, calm), Some(1.0));
        assert_eq!(severity(0.0, event(ExtremeKind::Heatwave, 1.0)), None);
        assert_eq!(
            severity(0.0, event(ExtremeKind::Superstorm, 1.0)),
            Some(1.0)
        );
        assert!(severity(0.7, event(ExtremeKind::Superstorm, 0.6)) > severity(0.7, calm));
        let mut tool = LightningTool::default();
        for i in 0..6000 {
            assert_eq!(tool.frame(f64::from(i) * 0.1, None, EYE, |_, _| 0.0), None);
        }
        assert_eq!(tool.count, 0);
    }

    #[test]
    fn the_demo_holds_a_strike_ahead_of_the_camera() {
        let mut tool = LightningTool::from_overrides(&[(DEMO_KEY.to_owned(), 1.0)]);
        let first = tool.frame(3.0, None, EYE, |_, _| 40.0).expect("a strike");
        assert_eq!(first.age_s, 0.0);
        let ahead = (first.ground_m - EYE.pos_m).normalize();
        assert!(ahead.dot(EYE.forward.as_dvec3()) > 0.9);
        assert_eq!(tool.frame(90.0, None, EYE, |_, _| 0.0), Some(first));
    }
}
