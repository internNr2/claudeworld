//! Extreme events: multi-day heatwaves, superstorms and droughts that act on the whole window,
//! drawn deterministically from the world seed, plus events forced by hand.
//!
//! An event has a strength (0 to 1) and an envelope: a raised-cosine ramp in, a plateau and a
//! ramp out. Their product is the `intensity`, and every effect is linear in it, so nothing ever
//! jumps. The effects at full intensity are data ([`ExtremeEffects`] in [`ExtremesConfig`]).
//!
//! The events move no water themselves: they scale the rates of the climate's own transfers
//! (which the ledger books as always), and the rain a superstorm brings is an import like that
//! of any storm.

use crate::config::{ClimateConfig, ExtremeEffects, ExtremesConfig};
use crate::events::exponential_gap_s;
use cw_core::rng::{Pcg32, derive_seed};

/// Stream id of the schedule of extreme events.
const EXTREME_STREAM: u64 = 0x434c_4d54_4558_5452;
/// Shortest scheduled event in seconds (keeps the schedule finite for any configuration).
const MIN_DURATION_S: f64 = 60.0;

/// The kinds of extreme events.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExtremeKind {
    /// Ordinary weather.
    #[default]
    None,
    /// Days of hot, stagnant air with a high evaporation demand.
    Heatwave,
    /// Days of gales and heavy rain in cool air.
    Superstorm,
    /// Days of warm air with hardly any rain and a high evaporation demand.
    Drought,
}

/// What the extreme events do to the weather at one moment. The default is ordinary weather.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtremeEventState {
    /// The strongest active event.
    pub kind: ExtremeKind,
    /// Its intensity, 0 to 1 (strength times the smooth envelope).
    pub intensity: f32,
    /// Game days until it is over.
    pub remaining_days: f32,
    /// Departure of the air temperature in K (0 while the climate is held constant with
    /// [`crate::Climate::set_fixed_sea_level_temperature_k`]).
    pub temp_anomaly_k: f32,
    /// Factor on the synoptic wind.
    pub wind_multiplier: f32,
    /// Factor on the evaporation demand.
    pub evap_multiplier: f32,
    /// Factor on the rain of events and on the rate at which cloud rains out.
    pub precip_multiplier: f32,
    /// Rain the event itself brings, in mm/h, before `precip_multiplier` and the wetness of the
    /// place.
    pub rain_mm_h: f32,
}

impl Default for ExtremeEventState {
    fn default() -> Self {
        Self {
            kind: ExtremeKind::None,
            intensity: 0.0,
            remaining_days: 0.0,
            temp_anomaly_k: 0.0,
            wind_multiplier: 1.0,
            evap_multiplier: 1.0,
            precip_multiplier: 1.0,
            rain_mm_h: 0.0,
        }
    }
}

/// One extreme event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtremeEvent {
    /// What it is.
    pub kind: ExtremeKind,
    /// Start in simulated seconds.
    pub start_s: f64,
    /// Duration in seconds, ramps included.
    pub duration_s: f64,
    /// Intensity on the plateau, 0 to 1.
    pub strength: f64,
}

impl ExtremeEvent {
    /// End in simulated seconds.
    pub fn end_s(&self) -> f64 {
        self.start_s + self.duration_s
    }

    /// Intensity at `t_s` with ramps of `ramp_s` (at most half the event each).
    pub fn intensity(&self, t_s: f64, ramp_s: f64) -> f64 {
        if t_s <= self.start_s || t_s >= self.end_s() {
            return 0.0;
        }
        let edge_s = (t_s - self.start_s).min(self.end_s() - t_s);
        let ramp_s = ramp_s.min(0.5 * self.duration_s);
        if edge_s >= ramp_s {
            return self.strength;
        }
        self.strength * 0.5 * (1.0 - (std::f64::consts::PI * edge_s / ramp_s).cos())
    }
}

/// The largest rise and the deepest fall of a quantity among overlapping events: two heatwaves
/// are no hotter than the stronger one, a heatwave and a superstorm offset each other. Unlike
/// letting the strongest event win, the sum stays continuous when the strongest one changes.
#[derive(Clone, Copy, Default)]
struct Departure {
    rise: f64,
    fall: f64,
}

impl Departure {
    fn add(&mut self, v: f64) {
        self.rise = self.rise.max(v);
        self.fall = self.fall.min(v);
    }
    fn sum(self) -> f64 {
        self.rise + self.fall
    }
    fn factor(self) -> f64 {
        (1.0 + self.rise) * (1.0 + self.fall)
    }
}

/// The deterministic schedule of extreme events plus the events forced by hand.
#[derive(Clone, Debug)]
pub struct ExtremeSchedule {
    cfg: ExtremesConfig,
    day_length_s: f64,
    seed: u64,
    scheduled: Vec<ExtremeEvent>,
    forced: Vec<ExtremeEvent>,
}

impl ExtremeSchedule {
    /// The schedule of a world seed.
    pub fn new(cfg: &ClimateConfig, seed: u64) -> Self {
        Self {
            cfg: cfg.extremes.clone(),
            day_length_s: cfg.day_length_s,
            seed,
            scheduled: Vec::new(),
            forced: Vec::new(),
        }
    }

    /// Scheduled event number `k` given the end of the previous one. The draws do not depend on
    /// the severity, so a more severe world has the same sequence of kinds, denser and stronger.
    fn draw(&self, k: u64, previous_end_s: f64) -> ExtremeEvent {
        let c = &self.cfg;
        let mut rng = Pcg32::from_seed(derive_seed(self.seed, &[EXTREME_STREAM, k]));
        let mean_gap_s = c.interval_mean_days * self.day_length_s / c.severity_scale;
        let gap_s = c.cooldown_days * self.day_length_s + exponential_gap_s(&mut rng, mean_gap_s);
        let weights = [
            (ExtremeKind::Heatwave, c.heatwave.weight),
            (ExtremeKind::Superstorm, c.superstorm.weight),
            (ExtremeKind::Drought, c.drought.weight),
        ];
        let mut pick = f64::from(rng.next_f32()) * weights.iter().map(|w| w.1).sum::<f64>();
        let mut kind = ExtremeKind::None;
        for (candidate, weight) in weights {
            if weight > 0.0 {
                kind = candidate;
                if pick < weight {
                    break;
                }
                pick -= weight;
            }
        }
        let mut between = |lo: f64, hi: f64| lo + (hi - lo) * f64::from(rng.next_f32());
        let duration_s = between(c.duration_min_days, c.duration_max_days) * self.day_length_s;
        let strength = between(c.strength_min, 1.0) * c.severity_scale;
        ExtremeEvent {
            kind,
            start_s: previous_end_s + gap_s,
            duration_s: duration_s.max(MIN_DURATION_S),
            strength: strength.clamp(0.0, 1.0),
        }
    }

    /// The scheduled events up to and including the first one that ends after `t_s`.
    pub fn scheduled_until(&mut self, t_s: f64) -> &[ExtremeEvent] {
        if self.cfg.enabled && self.cfg.severity_scale > 0.0 {
            loop {
                let end_s = self.scheduled.last().map_or(0.0, ExtremeEvent::end_s);
                if end_s > t_s || self.scheduled.len() >= 1_000_000 {
                    break;
                }
                let e = self.draw(self.scheduled.len() as u64, end_s);
                self.scheduled.push(e);
            }
        }
        &self.scheduled
    }

    /// Starts an event at `now_s` whatever the schedule says (also when it is disabled). The
    /// intensity is limited to 0 to 1; [`ExtremeKind::None`] and durations that are not positive
    /// and finite start nothing.
    pub fn force(&mut self, now_s: f64, kind: ExtremeKind, intensity: f32, duration_days: f32) {
        let valid = intensity.is_finite() && duration_days.is_finite() && duration_days > 0.0;
        if kind == ExtremeKind::None || !valid {
            return;
        }
        self.forced.push(ExtremeEvent {
            kind,
            start_s: now_s,
            duration_s: f64::from(duration_days) * self.day_length_s,
            strength: f64::from(intensity.clamp(0.0, 1.0)),
        });
    }

    /// Like [`ExtremeSchedule::force`], but the event is past its ramp in and at full intensity at
    /// `now_s`: the weather jumps (scripted scenes).
    pub fn force_underway(
        &mut self,
        now_s: f64,
        kind: ExtremeKind,
        intensity: f32,
        duration_days: f32,
    ) {
        let before = self.forced.len();
        self.force(now_s, kind, intensity, duration_days);
        let ramp_s = self.cfg.ramp_days * self.day_length_s;
        if let Some(e) = self.forced.get_mut(before) {
            // At most half of an event is its ramp in.
            let past_s = ramp_s.min(e.duration_s);
            e.start_s -= past_s;
            e.duration_s += past_s;
        }
    }

    /// The state at `t_s`. Forced events that are over are forgotten, so `t_s` must not go back.
    pub fn sample(&mut self, t_s: f64) -> ExtremeEventState {
        self.forced.retain(|e| e.end_s() > t_s);
        self.scheduled_until(t_s);
        let first = self.scheduled.partition_point(|e| e.end_s() <= t_s);
        let ramp_s = self.cfg.ramp_days * self.day_length_s;
        let mut out = ExtremeEventState::default();
        let mut strongest = 0.0;
        let [mut temp, mut wind, mut evap, mut precip, mut rain] = [Departure::default(); 5];
        for e in self
            .scheduled
            .iter()
            .skip(first)
            .take(1)
            .chain(&self.forced)
        {
            let Some(full) = self.cfg.effects(e.kind) else {
                continue;
            };
            let i = e.intensity(t_s, ramp_s);
            if i > strongest {
                strongest = i;
                out.kind = e.kind;
                out.intensity = i as f32;
                out.remaining_days = ((e.end_s() - t_s) / self.day_length_s) as f32;
            }
            temp.add(i * full.temp_anomaly_k);
            wind.add(i * (full.wind_multiplier - 1.0));
            evap.add(i * (full.evap_multiplier - 1.0));
            precip.add(i * (full.precip_multiplier - 1.0));
            rain.add(i * full.rain_mm_h);
        }
        out.temp_anomaly_k = temp.sum() as f32;
        out.wind_multiplier = wind.factor() as f32;
        out.evap_multiplier = evap.factor() as f32;
        out.precip_multiplier = precip.factor() as f32;
        out.rain_mm_h = rain.sum() as f32;
        out
    }

    /// The forced events that are not over (to save).
    pub fn forced(&self) -> &[ExtremeEvent] {
        &self.forced
    }

    /// Replaces the forced events (from a save).
    pub fn set_forced(&mut self, forced: Vec<ExtremeEvent>) {
        self.forced = forced;
    }
}

impl ExtremesConfig {
    /// The effects of a kind at full intensity (`None` for ordinary weather).
    pub fn effects(&self, kind: ExtremeKind) -> Option<&ExtremeEffects> {
        match kind {
            ExtremeKind::None => None,
            ExtremeKind::Heatwave => Some(&self.heatwave),
            ExtremeKind::Superstorm => Some(&self.superstorm),
            ExtremeKind::Drought => Some(&self.drought),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [ExtremeKind; 3] = [
        ExtremeKind::Heatwave,
        ExtremeKind::Superstorm,
        ExtremeKind::Drought,
    ];

    fn cfg() -> ClimateConfig {
        ClimateConfig::bundled().expect("data")
    }

    /// Only what the test forces.
    fn unscheduled() -> ClimateConfig {
        let mut c = cfg();
        c.extremes.enabled = false;
        c
    }

    #[test]
    fn the_schedule_is_deterministic_and_keeps_its_bounds() {
        let c = cfg();
        let x = &c.extremes;
        let t = 40.0 * c.year_s();
        let events = |seed| ExtremeSchedule::new(&c, seed).scheduled_until(t).to_vec();
        let a = events(5);
        assert_eq!(a, events(5));
        assert_ne!(a, events(6));
        // Asking in small steps gives the same events as asking once.
        let mut stepped = ExtremeSchedule::new(&c, 5);
        for i in 0..=1000 {
            stepped.scheduled_until(t * f64::from(i) / 1000.0);
        }
        assert_eq!(stepped.scheduled, a);
        let mut previous_end_s = 0.0;
        for e in &a {
            let days = e.duration_s / c.day_length_s;
            assert!((x.duration_min_days..=x.duration_max_days).contains(&days));
            assert!((x.strength_min..=1.0).contains(&e.strength));
            let gap_days = (e.start_s - previous_end_s) / c.day_length_s;
            assert!(gap_days >= x.cooldown_days - 1.0e-6, "{gap_days}");
            previous_end_s = e.end_s();
        }
        for kind in KINDS {
            assert!(a.iter().any(|e| e.kind == kind), "{kind:?} happens");
        }
        // Rare: one or two a year on average.
        let per_year = a.len() as f64 / 40.0;
        assert!((0.8..2.5).contains(&per_year), "{per_year} per year");
    }

    #[test]
    fn severity_makes_events_more_frequent_and_stronger() {
        let run = |severity: f64| {
            let mut c = cfg();
            c.extremes.severity_scale = severity;
            let t = 40.0 * c.year_s();
            let e = ExtremeSchedule::new(&c, 5).scheduled_until(t).to_vec();
            let mean = e.iter().map(|e| e.strength).sum::<f64>() / e.len().max(1) as f64;
            (e, mean)
        };
        let (now, now_mean) = run(1.0);
        let (later, later_mean) = run(1.5);
        assert!(later.len() > now.len() + 5);
        assert!(later_mean > now_mean + 0.05);
        assert!(now.iter().zip(&later).all(|(a, b)| a.kind == b.kind));
        assert!(run(0.0).0.is_empty());
    }

    #[test]
    fn a_disabled_schedule_is_ordinary_weather_but_can_be_forced() {
        let c = unscheduled();
        let mut s = ExtremeSchedule::new(&c, 5);
        for d in 0..500 {
            let state = s.sample(f64::from(d) * c.day_length_s);
            assert_eq!(state, ExtremeEventState::default());
        }
        let now_s = 500.0 * c.day_length_s;
        s.force(now_s, ExtremeKind::None, 1.0, 3.0);
        s.force(now_s, ExtremeKind::Drought, f32::NAN, 3.0);
        s.force(now_s, ExtremeKind::Drought, 1.0, 0.0);
        assert!(s.forced().is_empty(), "nonsense starts nothing");
        s.force(now_s, ExtremeKind::Heatwave, 7.0, 3.0);
        let state = s.sample(now_s + 1.5 * c.day_length_s);
        assert_eq!((state.kind, state.intensity), (ExtremeKind::Heatwave, 1.0));
        assert!((state.remaining_days - 1.5).abs() < 1.0e-5);
        assert_eq!(
            s.sample(now_s + 3.0 * c.day_length_s),
            ExtremeEventState::default()
        );
        assert!(s.forced().is_empty(), "forgotten when over");
    }

    #[test]
    fn effects_of_scheduled_strengths_are_in_their_ranges() {
        let c = unscheduled();
        for (kind, temp, wind, evap, precip) in [
            (
                ExtremeKind::Heatwave,
                (8.0, 14.0),
                (0.7, 0.85),
                (1.6, 2.2),
                (1.0, 1.0),
            ),
            (
                ExtremeKind::Superstorm,
                (-4.0, -2.0),
                (2.2, 3.2),
                (1.0, 1.0),
                (2.0, 2.8),
            ),
            (
                ExtremeKind::Drought,
                (3.0, 6.0),
                (1.0, 1.0),
                (1.6, 2.2),
                (0.15, 0.5),
            ),
        ] {
            for strength in [c.extremes.strength_min as f32, 1.0] {
                let mut s = ExtremeSchedule::new(&c, 1);
                s.force(0.0, kind, strength, 4.0);
                let e = s.sample(2.0 * c.day_length_s);
                for (v, (lo, hi)) in [
                    (e.temp_anomaly_k, temp),
                    (e.wind_multiplier, wind),
                    (e.evap_multiplier, evap),
                    (e.precip_multiplier, precip),
                ] {
                    assert!((lo - 1.0e-4..=hi + 1.0e-4).contains(&v), "{e:?}");
                }
            }
        }
    }

    #[test]
    fn nothing_jumps_at_onset_at_the_end_or_when_events_overlap() {
        let c = unscheduled();
        let mut s = ExtremeSchedule::new(&c, 1);
        // Every kind over the others, and two of the same kind.
        for (day, kind, strength, days) in [
            (0.5, ExtremeKind::Heatwave, 1.0, 4.0),
            (1.5, ExtremeKind::Superstorm, 0.9, 3.0),
            (3.0, ExtremeKind::Heatwave, 0.8, 2.0),
            (4.2, ExtremeKind::Drought, 1.0, 3.0),
        ] {
            s.force(day * c.day_length_s, kind, strength, days);
        }
        // One update of the climate at a time.
        let step_s = 1.0;
        let max_step = std::f64::consts::PI * step_s / (2.0 * c.extremes.ramp_days * 2400.0);
        let mut last = ExtremeEventState::default();
        let mut peak = 0.0f32;
        for i in 0..(9.0 * c.day_length_s / step_s) as u32 {
            let e = s.sample(f64::from(i) * step_s);
            let near = |a: f32, b: f32, scale: f64| {
                let d = f64::from((a - b).abs());
                assert!(d <= scale * max_step + 1.0e-5, "{last:?} -> {e:?}");
            };
            near(e.intensity, last.intensity, 1.0);
            // Opposite effects may both move at once.
            near(e.temp_anomaly_k, last.temp_anomaly_k, 14.0 + 4.0);
            near(e.wind_multiplier, last.wind_multiplier, 2.2 + 3.2 * 0.3);
            near(e.evap_multiplier, last.evap_multiplier, 1.2);
            near(e.precip_multiplier, last.precip_multiplier, 1.8 + 2.8);
            near(e.rain_mm_h, last.rain_mm_h, 10.0);
            peak = peak.max(e.temp_anomaly_k);
            last = e;
        }
        assert!(
            peak > 10.0 && peak <= 14.0,
            "heatwaves do not add up: {peak}"
        );
        assert_eq!(last, ExtremeEventState::default());
    }
}
