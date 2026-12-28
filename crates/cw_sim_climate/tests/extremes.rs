//! Extreme events in the running climate: each kind against a twin with ordinary weather, smooth
//! onset and decay, determinism, the state round trip and exact books through whole events.

#![allow(clippy::expect_used)]

use cw_sim::climate::{BlockFlow, ClimatePort, ClimateWindow};
use cw_sim_climate::{
    BlockReading, CELLS_PER_BLOCK, Climate, ClimateConfig, ClimateHandle, ExtremeEventState,
    ExtremeKind, UniformClimatology,
};
use std::sync::Arc;

const DAY_TICKS: u64 = 48_000;
const UPDATE_TICKS: u64 = 20;
const KINDS: [ExtremeKind; 3] = [
    ExtremeKind::Heatwave,
    ExtremeKind::Superstorm,
    ExtremeKind::Drought,
];

/// No random events of any sort: only what the tests start.
fn quiet() -> ClimateConfig {
    let mut cfg = ClimateConfig::bundled().expect("bundled data");
    cfg.storm.storm_interval_mean_days = 1.0e9;
    cfg.cloudburst.interval_mean_days = 0.0;
    cfg.drought.interval_mean_days = 0.0;
    cfg.extremes.enabled = false;
    cfg
}

fn climate(cfg: ClimateConfig, seed: u64) -> (Climate, ClimateHandle) {
    let (mut c, h) = Climate::new(cfg, Arc::new(UniformClimatology::default()), seed);
    c.set_window(ClimateWindow {
        origin_cell: (0, 0),
        cells: 64,
    });
    (c, h)
}

fn reading(c: &Climate) -> BlockReading {
    c.reading_at(6.4, 6.4).expect("in the window")
}

/// Two days into a forced four-day event of full intensity (the middle of its plateau), with a
/// storm of an hour at its peak, next to the same climate without the event.
fn twins(kind: ExtremeKind) -> [(BlockReading, [f32; 2]); 2] {
    [None, Some(kind)].map(|kind| {
        let (mut c, h) = climate(quiet(), 7);
        if let Some(kind) = kind {
            h.force_event(kind, 1.0, 4.0);
        }
        c.run_ticks(2 * DAY_TICKS - 36_000);
        c.trigger_storm_now(20.0, 3600.0);
        c.run_ticks(36_001);
        c.check_ledger().expect("closes");
        if let Some(kind) = kind {
            assert_eq!((h.extreme().kind, h.extreme().intensity), (kind, 1.0));
            assert_eq!(h.extreme(), c.extreme());
        }
        (reading(&c), h.snapshot().synoptic_wind_xz)
    })
}

fn speed(w: [f32; 2]) -> f32 {
    w[0].hypot(w[1])
}

#[test]
fn a_heatwave_is_hot_still_and_thirsty() {
    let [(plain, plain_wind), (hot, hot_wind)] = twins(ExtremeKind::Heatwave);
    let warmer = hot.temperature_k - plain.temperature_k;
    assert!((13.0..15.0).contains(&warmer), "{warmer} K");
    assert!(hot.evaporation_mm_day > 2.2 * plain.evaporation_mm_day);
    assert!(plain.evaporation_mm_day > 0.0);
    assert!((speed(hot_wind) / speed(plain_wind) - 0.7).abs() < 1.0e-3);
}

#[test]
fn a_superstorm_blows_and_pours() {
    let [(plain, plain_wind), (wild, wild_wind)] = twins(ExtremeKind::Superstorm);
    assert!(wild.temperature_k < plain.temperature_k - 3.0);
    assert!((speed(wild_wind) / speed(plain_wind) - 3.2).abs() < 1.0e-3);
    assert!(speed(wild.wind_xz) > speed(plain.wind_xz) + 2.0);
    assert!(plain.precipitation_mm_h > 15.0);
    // The storm of the twin and the rain of the superstorm itself, both amplified.
    assert!(wild.precipitation_mm_h > 2.8 * plain.precipitation_mm_h);
}

#[test]
fn a_drought_withholds_the_rain_and_dries_the_ground() {
    let [(plain, _), (dry, _)] = twins(ExtremeKind::Drought);
    let share = dry.precipitation_mm_h / plain.precipitation_mm_h;
    assert!((0.1..0.2).contains(&share), "{share} of the rain");
    let warmer = dry.temperature_k - plain.temperature_k;
    assert!((5.0..7.0).contains(&warmer), "{warmer} K");
    assert!(dry.evaporation_mm_day > 2.0 * plain.evaporation_mm_day);
}

#[test]
fn the_air_temperature_never_jumps() {
    let (mut c, h) = climate(quiet(), 7);
    c.run_ticks(DAY_TICKS / 4);
    let mut last = reading(&c).temperature_k;
    let mut state = h.extreme();
    h.force_event(ExtremeKind::Heatwave, 1.0, 2.0);
    let mut peak = 0.0f32;
    for _ in 0..(5 * DAY_TICKS / 2) / UPDATE_TICKS {
        c.run_ticks(UPDATE_TICKS);
        let (t, e) = (reading(&c).temperature_k, h.extreme());
        // 14 K over half a day of 1200 s, plus the daily cycle.
        assert!((t - last).abs() < 0.05, "{last} K -> {t} K");
        assert!((e.intensity - state.intensity).abs() < 0.002);
        assert!((e.temp_anomaly_k - state.temp_anomaly_k).abs() < 0.02);
        peak = peak.max(e.temp_anomaly_k);
        (last, state) = (t, e);
    }
    assert_eq!(peak, 14.0);
    assert_eq!(state, ExtremeEventState::default(), "over");
}

#[test]
fn an_event_under_way_starts_at_full_intensity_and_fades_out() {
    let (mut c, h) = climate(quiet(), 7);
    h.force_event_underway(ExtremeKind::Heatwave, 0.8, 1.0);
    c.run_ticks(UPDATE_TICKS);
    let state = h.extreme();
    assert_eq!((state.kind, state.intensity), (ExtremeKind::Heatwave, 0.8));
    assert!((state.remaining_days - 1.0).abs() < 0.01, "{state:?}");
    c.run_ticks(DAY_TICKS * 3 / 4);
    let fading = h.extreme().intensity;
    assert!((0.2..0.6).contains(&fading), "{fading}");
    c.run_ticks(DAY_TICKS / 2);
    assert_eq!(h.extreme(), ExtremeEventState::default(), "over");
    // Nothing starts without a kind.
    h.force_event_underway(ExtremeKind::None, 1.0, 1.0);
    c.run_ticks(UPDATE_TICKS);
    assert_eq!(h.extreme(), ExtremeEventState::default());
}

#[test]
fn a_constant_climate_keeps_its_temperature() {
    let (mut c, h) = climate(quiet(), 7);
    c.set_fixed_sea_level_temperature_k(Some(290.0));
    c.force_event(ExtremeKind::Heatwave, 1.0, 2.0);
    c.run_ticks(DAY_TICKS);
    assert_eq!(h.extreme().kind, ExtremeKind::Heatwave);
    assert_eq!(h.extreme().temp_anomaly_k, 0.0);
    assert_eq!(reading(&c).temperature_k, 290.0);
}

#[test]
fn the_same_seed_brings_the_same_extremes() {
    let mut cfg = ClimateConfig::bundled().expect("bundled data");
    cfg.extremes.severity_scale = 3.0;
    let run = |seed: u64| {
        let (mut c, h) = climate(cfg.clone(), seed);
        let mut states = Vec::new();
        for _ in 0..240 {
            c.run_ticks(DAY_TICKS / 4);
            let s = h.snapshot();
            states.push((
                h.extreme(),
                s.synoptic_wind_xz,
                s.readings.clone(),
                s.ledger,
            ));
        }
        c.check_ledger().expect("closes");
        (states, c.state_hash())
    };
    let a = run(5);
    assert!(a.0.iter().any(|s| s.0.kind != ExtremeKind::None));
    assert_eq!(a, run(5));
    assert_ne!(a.1, run(6).1);
}

/// A bottomless lake for a hydro window: takes the rain and evaporates at the full demand, both
/// in whole HU with a carried fraction, and reports them a tick late.
#[derive(Default)]
struct Lake {
    carry: Vec<[f64; 2]>,
    rained_hu: u64,
    evaporated_hu: u64,
}

impl Lake {
    fn step(&mut self, port: &ClimatePort) {
        let field = port.field();
        self.carry.resize(field.liquid_um.len(), [0.0; 2]);
        let mut flows = Vec::new();
        for (i, carry) in self.carry.iter_mut().enumerate() {
            let mut whole = |k: usize, um: f32| {
                let exact = f64::from(um) * CELLS_PER_BLOCK + carry[k];
                carry[k] = exact.fract();
                exact.floor() as u64
            };
            let n = i as i32;
            let flow = BlockFlow {
                block: (
                    field.block0.0 + n % field.blocks.0,
                    field.block0.1 + n / field.blocks.0,
                ),
                liquid_hu: whole(0, field.liquid_um[i]),
                evaporated_hu: whole(1, field.evap_um[i]),
                transpired_hu: 0,
            };
            self.rained_hu += flow.liquid_hu;
            self.evaporated_hu += flow.evaporated_hu;
            flows.push(flow);
        }
        port.post_flows(flows);
    }
}

#[test]
fn the_books_stay_exact_through_every_kind_of_event() {
    // In the warm season and in the frost (the superstorm then snows, the heatwave melts it).
    for start_day in [35.0, 95.0] {
        let mut cfg = quiet();
        cfg.start_day = start_day;
        let (mut c, h) = climate(cfg, 7);
        let port = ClimatePort::new();
        port.attach_hydro();
        port.set_hydro_window(c.window());
        c.set_port(port.clone());
        let mut lake = Lake::default();
        let mut rain_hu = Vec::new();
        for kind in [
            ExtremeKind::Superstorm,
            ExtremeKind::Heatwave,
            ExtremeKind::Drought,
        ] {
            let before = c.ledger().import_event_hu;
            h.force_event(kind, 1.0, 2.0);
            c.trigger_storm_now(20.0, 3600.0);
            // The event and half a day after it.
            for t in 0..5 * DAY_TICKS / 2 {
                c.tick();
                lake.step(&port);
                if t % 1000 == 0 {
                    c.check_ledger().expect("closes during the event");
                }
            }
            assert_eq!(h.extreme(), ExtremeEventState::default());
            rain_hu.push(c.ledger().import_event_hu - before);
        }
        // Let the last flows land: the ledger is what the lake saw.
        c.run_ticks(2 * UPDATE_TICKS);
        c.check_ledger().expect("closes");
        assert_eq!(c.ledger().to_hydro_hu, lake.rained_hu);
        assert_eq!(c.ledger().evaporated_hu, lake.evaporated_hu);
        assert!(lake.evaporated_hu > 0);
        assert!(
            rain_hu[0] > 2 * rain_hu[1] && rain_hu[1] > 2 * rain_hu[2],
            "superstorm, heatwave, drought: {rain_hu:?}"
        );
    }
}

#[test]
fn a_saved_event_goes_on_after_loading() {
    for kind in KINDS {
        let (mut a, ha) = climate(quiet(), 7);
        a.force_event(kind, 0.8, 3.0);
        a.run_ticks(DAY_TICKS / 4);
        let (mut b, hb) = climate(quiet(), 7);
        b.load_state(&a.encode_state()).expect("loads");
        a.run_ticks(DAY_TICKS);
        b.run_ticks(DAY_TICKS);
        assert_eq!(ha.extreme().kind, kind);
        assert_eq!(ha.extreme(), hb.extreme());
        // The water a climate without a hydro still has in the air is not saved, so compare
        // what does not depend on it.
        assert_eq!(reading(&a).temperature_k, reading(&b).temperature_k);
        assert_eq!(reading(&a).wind_xz, reading(&b).wind_xz);
    }
}
