//! Machines and fighting: patrol, pursuit, EMP stuns, damage, salvage, hit volumes and saves.

#![allow(clippy::expect_used)]

use cw_core::consts::VOXEL_SIZE_M;
use cw_core::coords::VoxelPos;
use cw_sim::Subsystem;
use cw_sim_animals::{AnimalId, Animals, AnimalsConfig, AnimalsSave, BehaviorState, CombatView};
use cw_voxel::Voxel;
use glam::DVec3;

mod common;
use common::*;

const HOUND: &str = "stalker_hound";
/// Ticks per second.
const HZ: u32 = 20;

/// One machine at the origin of a bare plain.
fn hound() -> Scene {
    scene(
        &Opts {
            meadow: 0,
            ..Opts::default()
        },
        |a, reg| vec![spawn_at(a, reg, HOUND, 0.0, 0.0)],
    )
}

fn combat(s: &Scene, id: AnimalId) -> Option<CombatView> {
    let snap = s.animals.snapshot();
    snap.combat.iter().find(|c| c.hitbox.id == id).copied()
}

#[test]
fn a_machine_patrols_its_post_for_many_days_without_food_or_water() {
    let opts = Opts {
        meadow: 0,
        needs_water: true,
        ..Opts::default()
    };
    let mut s = scene(&opts, |a, reg| vec![spawn_at(a, reg, HOUND, 2.0, -3.0)]);
    let id = s.ids[0];
    let radius = f64::from(
        s.reg
            .get(species(&s.reg, HOUND))
            .expect("hound")
            .patrol_radius_m,
    );
    let post = DVec3::new(2.0, 0.0, -3.0);
    let (mut travelled, mut farthest) = (0.0, 0.0f64);
    s.run(1);
    let mut last = s.view(id).expect("hound").pos_m;
    // 20 game days; the reserves of an animal last 2 to 3.
    for _ in 0..400 {
        s.run(10);
        let v = s.view(id).expect("still running");
        assert_eq!(v.state, BehaviorState::Wander);
        travelled += v.pos_m.distance(last);
        farthest = farthest.max(v.pos_m.distance(post));
        last = v.pos_m;
    }
    assert!(travelled > 100.0, "patrolled {travelled} m");
    assert!((5.0..=radius + 0.5).contains(&farthest), "{farthest}");
    let snap = s.animals.snapshot();
    assert_eq!((snap.stats.births, snap.living_ug), (0, [0; 4]));
    assert!((f64::from(snap.animals[0].mass_kg) - 48.0).abs() < 1.0e-6);
    s.assert_exact();
}

#[test]
fn a_hostile_machine_runs_at_the_player_and_strikes_at_its_interval() {
    let mut s = hound();
    let id = s.ids[0];
    // Out of sight: it patrols on.
    s.animals.set_player(Some(DVec3::new(31.0, 40.0, 0.0)));
    s.run(20);
    assert_eq!(s.view(id).expect("hound").state, BehaviorState::Wander);
    let from = s.view(id).expect("hound").pos_m;
    let player = from + DVec3::new(-15.0, 0.0, 4.0);
    s.animals.set_player(Some(player));
    s.run(10);
    let v = s.view(id).expect("hound");
    assert_eq!(v.state, BehaviorState::Hunt);
    assert!(v.pos_m.distance(player) < from.distance(player) - 2.0);
    assert!(s.animals.take_attacks().is_empty(), "not in range yet");
    s.run(HZ * 10);
    let spec = s.reg.get(species(&s.reg, HOUND)).expect("hound").clone();
    let v = s.view(id).expect("hound");
    let d = v.pos_m.distance(player);
    let range = f64::from(spec.attack_range_m);
    assert!(d <= range && d > 0.5 * range, "engagement distance {d}");
    let to = player - v.pos_m;
    let facing = to.x.atan2(to.z) - f64::from(v.yaw_rad);
    assert!(
        facing.sin().abs() < 0.01 && facing.cos() > 0.0,
        "faces the player"
    );
    let hits = s.animals.take_attacks();
    assert!(hits.len() >= 5, "{}", hits.len());
    let interval = (spec.attack_interval_s * HZ as f32).round() as u64;
    for w in hits.windows(2) {
        assert_eq!(w[1].tick - w[0].tick, interval);
    }
    assert!(
        hits.iter().all(|h| {
            h.attacker == id && h.damage == spec.attack_damage && h.target_m == player
        })
    );
    assert!(s.animals.take_attacks().is_empty(), "taken once");
    // The player is gone from sight: it keeps going to where they stood for its memory (4 s),
    // striking at nobody, and then goes back to the patrol.
    s.animals.set_player(None);
    s.run(1);
    assert_eq!(s.view(id).expect("hound").state, BehaviorState::Hunt);
    s.run(HZ * 4);
    assert!(
        s.animals.take_attacks().is_empty(),
        "nobody there to strike"
    );
    s.run(HZ);
    assert_eq!(s.view(id).expect("hound").state, BehaviorState::Wander);
    s.run(40);
    assert!(s.animals.take_attacks().is_empty());
}

#[test]
fn wildlife_ignores_the_player_and_the_machines_and_wolves_leave_machines_alone() {
    let mut s = scene(
        &Opts {
            meadow: 0,
            ..Opts::default()
        },
        |a, reg| {
            let wolf = spawn_at(a, reg, "wolf", 3.0, 0.0);
            a.animal_mut(wolf).expect("wolf").energy_frac = 0.5;
            vec![wolf, spawn_at(a, reg, HOUND, 0.0, 0.0)]
        },
    );
    s.animals.set_player(Some(DVec3::new(3.0, 0.0, 1.0)));
    for _ in 0..20 {
        s.run(5);
        let wolf = s.view(s.ids[0]).expect("wolf");
        assert_ne!(wolf.state, BehaviorState::Hunt, "a machine is no prey");
    }
    assert!(
        s.animals
            .take_attacks()
            .iter()
            .all(|h| h.attacker == s.ids[1])
    );
    assert!(s.view(s.ids[1]).is_some());
}

#[test]
fn an_emp_hit_freezes_a_machine_for_its_stun_time_but_not_an_animal() {
    let mut s = hound();
    let id = s.ids[0];
    s.animals.set_player(Some(DVec3::new(20.0, 0.0, 0.0)));
    s.run(10);
    s.animals.apply_damage(id, 5.0, true);
    s.run(1);
    let c = combat(&s, id).expect("hound");
    assert_eq!((c.health, c.max_health), (115.0, 120.0));
    assert!((c.stun_remaining_s - 6.95).abs() < 1.0e-4);
    let frozen = s.view(id).expect("hound");
    assert_eq!(frozen.state, BehaviorState::Idle);
    // Right next to it the player is safe until the 7 s are over.
    s.animals.set_player(Some(frozen.pos_m + DVec3::X));
    s.run(7 * HZ - 1);
    let still = s.view(id).expect("hound");
    assert_eq!((still.pos_m, still.yaw_rad), (frozen.pos_m, frozen.yaw_rad));
    assert_eq!(combat(&s, id).expect("hound").stun_remaining_s, 0.0);
    assert!(s.animals.take_attacks().is_empty());
    s.run(1);
    assert_eq!(s.view(id).expect("hound").state, BehaviorState::Hunt);
    assert_eq!(s.animals.take_attacks().len(), 1);

    let mut s = scene(&Opts::default(), |a, reg| {
        vec![spawn_at(a, reg, "deer", 0.0, 0.0)]
    });
    s.animals.apply_damage(s.ids[0], 0.0, true);
    s.run(1);
    let c = combat(&s, s.ids[0]).expect("deer");
    assert_eq!((c.stun_remaining_s, c.health), (0.0, c.max_health));
}

#[test]
fn an_animal_recovers_from_a_wound_and_a_machine_does_not() {
    for (name, heals) in [("deer", true), (HOUND, false)] {
        let mut s = scene(&Opts::default(), |a, reg| {
            vec![spawn_at(a, reg, name, 0.0, 0.0)]
        });
        let id = s.ids[0];
        s.animals.apply_damage(id, 5.0, false);
        s.run(1);
        let hurt = combat(&s, id).expect("alive");
        assert!(hurt.health < hurt.max_health);
        // A game day.
        s.run(200);
        let later = combat(&s, id).expect("alive");
        assert_eq!(later.health > hurt.health, heals, "{name}");
        assert!(later.health <= later.max_health);
    }
}

#[test]
fn a_destroyed_machine_leaves_exactly_its_salvage() {
    let mut s = hound();
    let id = s.ids[0];
    s.run(3);
    assert!(
        s.animals.harvest_id(id).is_none(),
        "nobody pockets a running machine"
    );
    // Neither of these heals or kills.
    s.animals.apply_damage(id, f32::NAN, false);
    s.animals.apply_damage(id, -50.0, false);
    s.animals.apply_damage(id, 119.0, false);
    s.run(1);
    assert_eq!(combat(&s, id).expect("alive").health, 1.0);
    assert!(s.animals.take_salvage().is_empty());
    let at = s.view(id).expect("alive").pos_m;
    // Two hits in one tick wreck it once.
    s.animals.apply_damage(id, 60.0, false);
    s.animals.apply_damage(id, 60.0, true);
    s.run(1);
    let snap = s.animals.snapshot();
    assert!(snap.animals.is_empty() && snap.combat.is_empty());
    assert_eq!((snap.stats.destroyed, snap.stats.culled), (1, 0));
    let salvage = s.animals.take_salvage();
    assert_eq!(salvage.len(), 1);
    assert_eq!((salvage[0].id, salvage[0].pos_m), (id, at));
    let mat = |n: &str| s.mats.id_of(n).expect("material");
    assert_eq!(
        salvage[0].drops,
        [(mat("iron_ingot"), 1.5), (mat("copper"), 0.6)]
    );
    assert!(s.animals.take_salvage().is_empty(), "taken once");
    s.animals.apply_damage(id, 10.0, false);
    s.run(2);
    s.assert_exact();
}

#[test]
fn a_killed_animal_returns_its_body_to_the_soil_and_leaves_no_salvage() {
    let mut s = scene(&Opts::default(), |a, reg| {
        vec![spawn_at(a, reg, "deer", 0.0, 0.0)]
    });
    s.run(2);
    s.animals.apply_damage(s.ids[0], 100.0, false);
    s.run(1);
    let snap = s.animals.snapshot();
    assert!(snap.animals.is_empty() && snap.stats.destroyed == 1);
    assert!(snap.ledger.deposited_out_ug[1] > 1_000_000_000);
    assert!(s.animals.take_salvage().is_empty());
    s.assert_exact();
}

#[test]
fn hit_volumes_enclose_the_bodies_and_species_spawn_by_name() {
    let mut s = scene(
        &Opts {
            meadow: 0,
            ..Opts::default()
        },
        |a, reg| vec![spawn_at(a, reg, "rabbit", 0.0, 0.0)],
    );
    assert_eq!(s.animals.spawn_species("unicorn", DVec3::ZERO), None);
    let got = s.animals.spawn_species(HOUND, DVec3::new(5.0, 2.0, 5.0));
    assert_eq!(got, s.reg.id_of(HOUND));
    s.run(1);
    let boxes = s.animals.hitboxes();
    let views = s.animals.snapshot().animals.clone();
    assert_eq!(boxes.len(), 2);
    for (b, v) in boxes.iter().zip(&views) {
        let body = &s.reg.get(v.species).expect("species").body;
        assert_eq!(b.id, v.id);
        assert_eq!((b.center_m.x, b.center_m.z), (v.pos_m.x, v.pos_m.z));
        assert!(
            (b.center_m.y - b.half_height_m - v.pos_m.y).abs() < 1.0e-9,
            "on its feet"
        );
        assert!((2.0 * b.half_height_m - f64::from(body.height_m)).abs() < 1.0e-3);
        assert!(b.radius_m > 0.5 * f64::from(body.width_m));
        assert!(b.radius_m < 0.5 * f64::from(body.length_m));
    }
    assert_eq!((boxes[0].mechanical, boxes[1].mechanical), (false, true));
}

fn empty() -> Animals {
    Animals::new(
        &animals_reg(),
        AnimalsConfig::default(),
        cw_sim::ForagePort::new(),
    )
    .0
}

#[test]
fn health_and_stun_survive_a_save_and_older_saves_load_undamaged() {
    let mut s = hound();
    s.run(5);
    s.animals.apply_damage(s.ids[0], 33.5, true);
    s.run(30);
    s.animals.request_save();
    s.run(1);
    let save = s.animals.take_save().expect("save");
    let text = save.to_ron().expect("text");
    let read = AnimalsSave::from_ron(&text).expect("read");
    assert_eq!(read, save);
    let mut a = empty();
    a.restore(&read).expect("restore");
    let (old, new) = (combat(&s, s.ids[0]).expect("hound"), a.animals()[0].clone());
    assert_eq!(
        (new.health, new.stun_remaining_s),
        (86.5, old.stun_remaining_s)
    );
    assert!(new.stun_remaining_s > 5.0);
    assert_eq!(a.to_save(), save);
    assert_eq!(a.hitboxes(), s.animals.hitboxes());

    // A save from before there was health, stun, a post or a count of the destroyed.
    let mut older = text;
    let fields = [
        "health:",
        "stun_remaining_s:",
        "attack_cooldown_s:",
        "home_m:",
        "destroyed:",
    ];
    for field in fields {
        let from = older.find(field).expect(field);
        let value = &older[from..];
        let mut depth = 0;
        let len = value
            .find(|c| {
                depth += i32::from(c == '(') - i32::from(c == ')');
                c == ',' && depth == 0
            })
            .expect("end");
        older.replace_range(from..=from + len, "");
    }
    let mut a = empty();
    a.restore(&AnimalsSave::from_ron(&older).expect("older"))
        .expect("restore");
    let restored = &a.animals()[0];
    assert_eq!((restored.health, restored.stun_remaining_s), (120.0, 0.0));
    assert_eq!(restored.home_m.x, restored.pos_m.x);

    let dead = read
        .to_ron()
        .expect("text")
        .replacen("Some(86.5)", "Some(-1.0)", 1);
    let dead = AnimalsSave::from_ron(&dead).expect("parses");
    assert!(a.restore(&dead).is_err(), "a dead machine cannot be loaded");
}

#[test]
fn a_fight_runs_the_same_way_twice() {
    let run = || {
        let mut s = scene(
            &Opts {
                meadow: 0,
                ..Opts::default()
            },
            |a, reg| {
                (0..4)
                    .map(|k| spawn_at(a, reg, HOUND, 4.0 * f64::from(k), 0.0))
                    .collect()
            },
        );
        let mut log = Vec::new();
        for t in 0..60 {
            s.animals
                .set_player(Some(DVec3::new(f64::from(t) * 0.3 - 9.0, 0.0, 8.0)));
            s.animals
                .apply_damage(s.ids[t as usize % 4], 9.0, t % 7 == 0);
            s.run(4);
            log.extend(s.animals.take_attacks());
        }
        (s.sim.state_hash(&s.world), log, s.animals.take_salvage())
    };
    let first = run();
    assert!(!first.1.is_empty() && !first.2.is_empty());
    assert_eq!(first, run());
}

#[test]
fn unknown_salvage_is_reported_and_attacks_nobody_takes_do_not_pile_up() {
    let mut file = animals_reg().species().to_vec();
    let machine = file.iter_mut().find(|s| s.mechanical).expect("a machine");
    machine.salvage_drops[0].0 = "unobtainium".to_owned();
    machine.attack_interval_s = 0.05;
    let reg = cw_data::AnimalRegistry::from_file_data(cw_data::AnimalsFile { species: file })
        .expect("registry");
    let (mut animals, handle) =
        Animals::new(&reg, AnimalsConfig::default(), cw_sim::ForagePort::new());
    let id = spawn_at(&mut animals, &reg, HOUND, 0.0, 0.0);
    let mats = materials();
    let mut world = world(&mats, false);
    let mut sim = cw_sim::Sim::new(1);
    sim.add_subsystem(Box::new(animals), 1);
    handle.set_player(Some(DVec3::new(1.0, 0.0, 0.0)));
    for _ in 0..400 {
        sim.tick(&mut world, &mats);
    }
    let attacks = handle.take_attacks();
    assert_eq!(attacks.len(), 256);
    assert_eq!(attacks.last().map(|a| a.tick), Some(handle.snapshot().tick));
    assert!(sim.check_invariants(&world).iter().all(|(_, r)| r.is_ok()));
    handle.apply_damage(id, 1.0e3, false);
    sim.tick(&mut world, &mats);
    assert_eq!(handle.take_salvage()[0].drops.len(), 1, "the known part");
    let reports = sim.check_invariants(&world);
    assert!(
        reports
            .iter()
            .any(|(_, r)| r.violations.iter().any(|v| v.contains("unobtainium")))
    );
    let (animals, _) = Animals::new(&reg, AnimalsConfig::default(), cw_sim::ForagePort::new());
    assert!(animals.invariants(&world).is_ok());
}

/// A wall of stone across the whole plain at `at_x_m`, one voxel thick from the ground to 3 m,
/// with the voxel rows `open` left out (a window or a doorway). Nothing gets round it.
fn wall(s: &mut Scene, at_x_m: f64, open: std::ops::Range<i32>) {
    let stone = Voxel::from_material(s.mats.id_of("limestone").expect("stone"));
    let (vx, edge) = ((at_x_m / f64::from(VOXEL_SIZE_M)).floor() as i32, 320);
    for y in 1..=30 {
        if open.contains(&y) {
            continue;
        }
        s.world.fill_box(
            VoxelPos::new(vx, y, -edge),
            VoxelPos::new(vx + 1, y + 1, edge),
            stone,
        );
    }
}

#[test]
fn a_machine_sees_the_player_across_open_ground_and_attacks() {
    let mut s = hound();
    let id = s.ids[0];
    let player = DVec3::new(6.0, 0.1, 0.0);
    s.animals.set_player(Some(player));
    s.run(2);
    assert_eq!(s.view(id).expect("hound").state, BehaviorState::Hunt);
    s.run(HZ * 6);
    let attacks = s.animals.take_attacks();
    assert!(!attacks.is_empty(), "nothing struck across open ground");
    assert!(attacks.iter().all(|a| a.target_m == player));
    s.assert_exact();
}

#[test]
fn a_wall_hides_the_player_from_a_machine() {
    let mut s = hound();
    let id = s.ids[0];
    wall(&mut s, 3.0, 0..0);
    let player = DVec3::new(6.0, 0.1, 0.0);
    s.animals.set_player(Some(player));
    s.run(HZ * 8);
    assert_eq!(s.view(id).expect("hound").state, BehaviorState::Wander);
    assert!(
        s.animals.take_attacks().is_empty(),
        "it struck through a wall"
    );
    let at = s.view(id).expect("hound").pos_m;
    assert!(at.distance(player) > 4.0, "it came through the wall: {at}");
    s.assert_exact();
}

#[test]
fn a_window_in_the_wall_lets_the_machine_see_the_player_through_it() {
    let mut s = hound();
    let id = s.ids[0];
    // The sight line runs from the machine's eyes (0.76 m) to the player's (1.65 m): it crosses
    // the wall at 1.2 m, inside these rows.
    wall(&mut s, 3.0, 10..18);
    let player = DVec3::new(6.0, 0.1, 0.0);
    s.animals.set_player(Some(player));
    s.run(HZ * 8);
    assert_eq!(s.view(id).expect("hound").state, BehaviorState::Hunt);
    assert!(
        !s.animals.take_attacks().is_empty(),
        "nothing struck through the window"
    );
    s.assert_exact();
}

#[test]
fn losing_sight_behind_cover_drops_the_aggro_when_the_memory_is_spent() {
    let mut s = hound();
    let id = s.ids[0];
    let player = DVec3::new(6.0, 0.1, 0.0);
    s.animals.set_player(Some(player));
    s.run(2);
    assert_eq!(s.view(id).expect("hound").state, BehaviorState::Hunt);
    // The player ducks behind a wall that was not there: it may not strike, and it does not know
    // where they are now.
    wall(&mut s, 3.0, 0..0);
    s.run(HZ * 4);
    assert!(
        s.animals.take_attacks().is_empty(),
        "it struck through cover"
    );
    assert_eq!(s.view(id).expect("hound").state, BehaviorState::Hunt);
    let blocked = s.view(id).expect("hound").pos_m;
    assert!(blocked.distance(player) > 1.8, "it walked through the wall");
    // The memory runs out: back to the patrol, still short of where the player stands.
    s.run(HZ * 2);
    assert_eq!(s.view(id).expect("hound").state, BehaviorState::Wander);
    let rest = s.view(id).expect("hound").pos_m;
    assert!(rest.distance(player) > 1.8, "{rest}");
    s.assert_exact();
}
