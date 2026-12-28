//! Thunder: which sound a lightning strike makes at a distance, and when it arrives. Light is
//! there at once, sound takes about three seconds per kilometre, so a [`ThunderQueue`] holds the
//! thunder back until it has crossed the distance.

use crate::synth::SfxKind;
use cw_core::glam::DVec3;

/// Speed of sound in air at 20 deg C, m/s.
pub const SOUND_SPEED_M_S: f64 = 343.0;
/// A strike nearer than this cracks; from farther away the air has taken the highs and only the
/// rumble arrives, m.
pub const CRACK_RANGE_M: f64 = 180.0;
/// Loudness of a strike overhead, and the distance over which it falls to half, m.
const GAIN: f64 = 1.5;
const HALF_GAIN_M: f64 = 400.0;

/// The thunder of one strike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thunder {
    /// The sound.
    pub kind: SfxKind,
    /// Where the lightning struck, world metres.
    pub from_m: DVec3,
    /// Loudness, 1 for the plain sound.
    pub gain: f32,
    /// When it is heard, on the clock the strike was given in, s.
    pub heard_at_s: f64,
}

/// How long the thunder of a strike `distance_m` away is on its way, s.
pub fn thunder_delay_s(distance_m: f64) -> f64 {
    distance_m.max(0.0) / SOUND_SPEED_M_S
}

impl Thunder {
    /// The thunder of lightning that struck `from_m` at `struck_at_s`, heard at `ears_m`.
    pub fn of_strike(from_m: DVec3, ears_m: DVec3, struck_at_s: f64) -> Self {
        let distance_m = from_m.distance(ears_m);
        Self {
            kind: if distance_m < CRACK_RANGE_M {
                SfxKind::ThunderCrack
            } else {
                SfxKind::ThunderRumble
            },
            from_m,
            gain: (GAIN / (1.0 + distance_m / HALF_GAIN_M)) as f32,
            heard_at_s: struck_at_s + thunder_delay_s(distance_m),
        }
    }
}

/// The thunder that is still on its way.
#[derive(Clone, Debug, Default)]
pub struct ThunderQueue {
    coming: Vec<Thunder>,
}

impl ThunderQueue {
    /// Adds the thunder of a strike.
    pub fn push(&mut self, thunder: Thunder) {
        self.coming.push(thunder);
    }

    /// Takes what has arrived by `now_s`, in the order it arrived.
    pub fn arrived(&mut self, now_s: f64) -> Vec<Thunder> {
        let (mut here, coming): (Vec<_>, Vec<_>) =
            self.coming.drain(..).partition(|t| t.heard_at_s <= now_s);
        self.coming = coming;
        here.sort_by(|a, b| a.heard_at_s.total_cmp(&b.heard_at_s));
        here
    }

    /// How many are still on their way.
    pub fn len(&self) -> usize {
        self.coming.len()
    }

    /// Whether none is on its way.
    pub fn is_empty(&self) -> bool {
        self.coming.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_takes_its_time_and_loses_its_crack_on_the_way() {
        assert_eq!(thunder_delay_s(343.0), 1.0);
        assert_eq!(thunder_delay_s(171.5), 0.5);
        assert_eq!(thunder_delay_s(0.0), 0.0);
        let at = |d: f64| Thunder::of_strike(DVec3::new(d, 0.0, 0.0), DVec3::ZERO, 10.0);
        for d in [80.0, 179.0, 181.0, 350.0] {
            assert!((at(d).heard_at_s - 10.0 - d / 343.0).abs() < 1e-12);
        }
        assert_eq!(at(179.0).kind, SfxKind::ThunderCrack);
        assert_eq!(at(181.0).kind, SfxKind::ThunderRumble);
        assert!(at(80.0).gain > at(200.0).gain && at(200.0).gain > at(350.0).gain);
        assert!(at(350.0).gain > 0.5, "still loud");
    }

    #[test]
    fn the_queue_gives_every_thunder_once_and_the_nearer_first() {
        let mut q = ThunderQueue::default();
        // The farther one struck first and is overtaken by the nearer one.
        let far = Thunder::of_strike(DVec3::X * 343.0, DVec3::ZERO, 0.0);
        let near = Thunder::of_strike(DVec3::X * 85.75, DVec3::ZERO, 0.5);
        q.push(far);
        q.push(near);
        assert!(q.arrived(0.7).is_empty());
        assert_eq!(q.len(), 2);
        assert_eq!(q.arrived(2.0), [near, far]);
        assert!(q.is_empty() && q.arrived(9.0).is_empty());
    }
}
