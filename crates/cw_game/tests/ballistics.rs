//! Flight, sweeps, craters and hits of the projectiles.
#![allow(clippy::expect_used)] // test helpers, not `#[test]` functions

use cw_core::coords::VoxelPos;
use cw_core::glam::DVec3;
use cw_data::{MaterialRegistry, ProjectileRegistry};
use cw_game::{
    BALLISTICS_DT_S, ImpactEvent, ImpactKind, ProjectileWorld, TargetHitbox, line_of_fire_m,
};
use cw_voxel::{Voxel, VoxelBounds, VoxelWorld};
use std::path::Path;
use std::sync::Arc;

const SHOOTER: u64 = 7;

fn p(x: i32, y: i32, z: i32) -> VoxelPos {
    VoxelPos::new(x, y, z)
}

struct Range {
    world: VoxelWorld,
    materials: MaterialRegistry,
    shots: ProjectileWorld,
}

impl Range {
    /// An empty world with one projectile made of `fields` over harmless defaults.
    fn new(fields: &[(&str, &str)]) -> Self {
        let materials = MaterialRegistry::load_bundled().expect("materials");
        let mut values = vec![
            ("name", "\"test\""),
            ("display_name", "\"Test\""),
            ("kind", "Kinetic"),
            ("mass_kg", "0.5"),
            ("muzzle_speed_m_s", "150.0"),
            ("drag_coeff", "0.0"),
            ("gravity_scale", "0.0"),
            ("damage", "25.0"),
            ("penetration_mohs", "7.5"),
            ("crater_radius_m", "0.3"),
            ("tracer_color_srgb", "(1, 2, 3)"),
            ("emissive_intensity", "1.0"),
            ("ammo_tag", "None"),
            ("cooldown_s", "0.0"),
        ];
        for (field, value) in fields {
            let at = values.iter().position(|(f, _)| f == field).expect("field");
            values[at].1 = value;
        }
        let body: Vec<String> = values.iter().map(|(f, v)| format!("{f}: {v}")).collect();
        let text = format!("(projectiles: [({})])", body.join(", "));
        let defs = ProjectileRegistry::parse(&text, Path::new("test"), &materials);
        Self {
            world: VoxelWorld::new(VoxelBounds::new(p(-256, 0, -256), p(256, 256, 256))),
            shots: ProjectileWorld::new(Arc::new(defs.expect("valid")), 42),
            materials,
        }
    }

    fn fill(&mut self, min: VoxelPos, max: VoxelPos, material: &str) {
        let v = Voxel::from_material(self.materials.id_of(material).expect("material"));
        self.world.fill_box(min, max, v);
    }

    fn fire(&mut self, from: DVec3, dir: DVec3) {
        let id = self.shots.fire(0, SHOOTER, from, dir);
        id.expect("a shot");
    }

    /// Steps until something is hit (at most two seconds).
    fn until_hit(&mut self, targets: &[TargetHitbox]) -> Option<ImpactEvent> {
        (0..240).find_map(|_| {
            let mut hits = self.shots.step(&mut self.world, &self.materials, targets);
            hits.pop()
        })
    }

    fn solid_voxels(&self) -> usize {
        let mut n = 0;
        for z in -40..40 {
            for y in 0..80 {
                for x in -40..40 {
                    n += usize::from(!self.world.get(p(x, y, z)).is_air());
                }
            }
        }
        n
    }
}

fn carved(e: &ImpactEvent) -> usize {
    match &e.kind {
        ImpactKind::Voxel { carved_voxels, .. } => carved_voxels.len(),
        ImpactKind::Entity { .. } => panic!("{e:?}"),
    }
}

#[test]
fn gravity_bends_the_arc_and_drag_slows_the_flight() {
    let fly = |fields: &[(&str, &str)]| {
        let mut r = Range::new(fields);
        r.fire(DVec3::new(0.0, 20.0, 0.0), DVec3::X);
        for _ in 0..60 {
            assert!(r.shots.step(&mut r.world, &r.materials, &[]).is_empty());
        }
        r.shots.active()[0]
    };
    let slow = ("muzzle_speed_m_s", "30.0");
    let t = 60.0 * BALLISTICS_DT_S;
    let straight = fly(&[slow]);
    assert!((straight.pos_m - DVec3::new(30.0 * t, 20.0, 0.0)).length() < 1e-9);
    let falling = fly(&[slow, ("gravity_scale", "1.0")]);
    let drop_m = 20.0 - falling.pos_m.y;
    assert!((drop_m - 0.5 * 9.81 * t * t).abs() < 0.03, "{drop_m}");
    assert!((falling.pos_m.x - 30.0 * t).abs() < 1e-9);
    let dragged = fly(&[slow, ("drag_coeff", "0.05")]);
    // v = v0 / (1 + k v0 t)
    let expected = 30.0 / (1.0 + 0.05 * 30.0 * t);
    assert!((dragged.vel_m_s.x - expected).abs() < 0.2, "{dragged:?}");
    assert!(dragged.pos_m.x < straight.pos_m.x);
    // However much drag, it never turns around.
    let stopped = fly(&[slow, ("drag_coeff", "1000.0")]);
    assert!(stopped.vel_m_s.x > 0.0 && stopped.vel_m_s.x < 0.01);
}

#[test]
fn nothing_tunnels_through_a_wall_one_voxel_thick() {
    // Straight and slanted, from many distances so that the steps end everywhere around it.
    for k in 0..60 {
        for slant in [0.0, 0.13, 0.9] {
            let mut r = Range::new(&[]);
            r.fill(p(50, 0, -200), p(51, 200, 200), "granite");
            let from = DVec3::new(-1.0 - 0.021 * f64::from(k), 6.03, 0.02);
            r.fire(from, DVec3::new(1.0, 0.0, slant));
            let hit = r.until_hit(&[]).expect("the wall stops it");
            assert!((hit.position_m.x - 5.0).abs() < 1e-3, "{hit:?}");
            assert_eq!(hit.normal.x, -1.0);
            assert!(carved(&hit) > 0);
            assert!(r.shots.active().is_empty());
        }
    }
}

#[test]
fn a_crater_takes_what_is_soft_enough_and_nothing_else() {
    let shoot = |material: &str, mohs: &str| {
        let mut r = Range::new(&[("penetration_mohs", mohs)]);
        r.fill(p(10, 0, -30), p(30, 60, 30), material);
        // A liquid pocket behind the surface stays where it is.
        r.fill(p(12, 30, 0), p(13, 31, 1), "water");
        let before = r.solid_voxels();
        r.fire(DVec3::new(0.0, 3.05, 0.05), DVec3::X);
        let hit = r.until_hit(&[]).expect("a hit");
        assert_eq!(before - r.solid_voxels(), carved(&hit), "{material}");
        let water = r.world.get(p(12, 30, 0)).material();
        assert_eq!(r.materials.id_of("water"), Some(water));
        (carved(&hit), hit)
    };
    let (soft, hit) = shoot("oak_wood", "7.5");
    let (hard, _) = shoot("granite", "7.5");
    assert!(soft > hard && hard > 20, "{soft} {hard}");
    let ImpactKind::Voxel { carved_voxels, .. } = &hit.kind else {
        panic!("{hit:?}");
    };
    let region = hit.carved_region().expect("a crater");
    for c in carved_voxels {
        let far = (c.pos.center_world_m().as_dvec3() - hit.position_m).length();
        assert!(far < 0.33, "{far}");
        assert!(c.pos.0.cmpgt(region.min.0).all() && c.pos.0.cmplt(region.max.0 - 1).all());
        assert!(!c.voxel.is_air());
    }
    let (chipped, spared) = shoot("granite", "4.5");
    assert_eq!(chipped, 0, "granite is too hard");
    assert_eq!(spared.carved_region(), None);
    // Hardness decides for each voxel: the wood around a granite core goes, the core stays.
    let mut r = Range::new(&[("penetration_mohs", "3.0")]);
    r.fill(p(10, 0, -30), p(30, 60, 30), "oak_wood");
    r.fill(p(11, 29, -1), p(12, 32, 2), "granite");
    r.fire(DVec3::new(0.0, 3.05, 0.05), DVec3::X);
    assert!(carved(&r.until_hit(&[]).expect("a hit")) > 0);
    assert_eq!(
        Some(r.world.get(p(11, 30, 0)).material()),
        r.materials.id_of("granite")
    );
    assert!(r.world.get(p(10, 30, 0)).is_air());
}

#[test]
fn even_a_tiny_crater_takes_the_voxel_that_was_hit() {
    for z in [0.001, 0.05, 0.099] {
        let mut r = Range::new(&[("crater_radius_m", "0.01")]);
        r.fill(p(10, 0, -30), p(30, 60, 30), "granite");
        r.fire(DVec3::new(0.0, 3.001, z), DVec3::new(1.0, 0.0, 0.001));
        assert_eq!(carved(&r.until_hit(&[]).expect("a hit")), 1);
        assert!(r.world.get(p(10, 30, 0)).is_air());
    }
}

#[test]
fn hitboxes_are_swept_and_the_nearer_of_wall_and_target_is_hit() {
    let target = TargetHitbox {
        id: 3,
        center_m: DVec3::new(6.0, 3.0, 0.0),
        radius_m: 0.05,
        half_height_m: 0.9,
    };
    let from = DVec3::new(0.0, 3.6, 0.0);
    let mut r = Range::new(&[("kind", "Emp")]);
    // One step is 1.25 m: only a sweep finds something 10 cm wide.
    r.fire(from, DVec3::X);
    let hit = r.until_hit(&[target]).expect("the target");
    let ImpactKind::Entity {
        id,
        damage,
        is_emp,
        impulse_n_s,
    } = hit.kind
    else {
        panic!("{hit:?}");
    };
    assert_eq!((id, damage, is_emp), (3, 25.0, true));
    assert!((impulse_n_s.x - 0.5 * 150.0).abs() < 1e-6);
    assert!((hit.position_m.x - 5.95).abs() < 1e-6 && hit.normal.x < -0.99);
    // Over its head, and by its own shooter, it is not hit.
    r.fire(DVec3::new(0.0, 3.95, 0.0), DVec3::X);
    assert!(r.until_hit(&[target]).is_none());
    r.fire(from, DVec3::X);
    let own = TargetHitbox {
        id: SHOOTER,
        ..target
    };
    assert!(r.until_hit(&[own]).is_none());
    // The cap is round.
    r.fire(DVec3::new(0.0, 3.89, 0.0), DVec3::X);
    let cap = r.until_hit(&[target]).expect("the cap");
    assert!(cap.normal.y > 0.7, "{cap:?}");
    // A wall in front of it takes the hit; one behind it does not.
    r.fill(p(55, 0, -30), p(56, 60, 30), "granite");
    r.fire(from, DVec3::X);
    let hit = r.until_hit(&[target]).expect("the wall");
    assert!(matches!(hit.kind, ImpactKind::Voxel { .. }));
    r.fire(DVec3::new(12.0, 3.6, 0.0), DVec3::NEG_X);
    let hit = r.until_hit(&[target]).expect("the target");
    assert!(matches!(hit.kind, ImpactKind::Entity { .. }));
}

#[test]
fn a_shooter_waits_for_its_cooldown_and_others_do_not() {
    let mut r = Range::new(&[("cooldown_s", "0.1")]);
    let up = |r: &mut Range, who| r.shots.fire(0, who, DVec3::new(0.0, 5.0, 0.0), DVec3::Y);
    assert!(up(&mut r, 1).is_some());
    assert!(up(&mut r, 1).is_none());
    assert!(up(&mut r, 2).is_some());
    for _ in 0..11 {
        r.shots.step(&mut r.world, &r.materials, &[]);
        assert!(!r.shots.is_ready(1));
    }
    r.shots.step(&mut r.world, &r.materials, &[]);
    assert!(up(&mut r, 1).is_some());
    assert!(r.shots.fire(9, 3, DVec3::ZERO, DVec3::X).is_none());
    assert!(r.shots.fire(0, 3, DVec3::ZERO, DVec3::ZERO).is_none());
}

#[test]
fn projectiles_that_hit_nothing_or_leave_the_loaded_world_are_gone() {
    let mut r = Range::new(&[]);
    r.fire(DVec3::new(0.0, 5.0, 0.0), DVec3::X);
    for _ in 0..1300 {
        assert!(r.shots.step(&mut r.world, &r.materials, &[]).is_empty());
    }
    assert!(r.shots.active().is_empty());
    // Nothing is broken where the streamed world is not loaded.
    r.world.set_edits_need_loaded(true);
    r.fire(DVec3::new(0.0, 5.0, 0.0), DVec3::X);
    assert!(r.shots.step(&mut r.world, &r.materials, &[]).is_empty());
    assert!(r.shots.active().is_empty());
    let from = DVec3::new(0.0, 5.0, 0.0);
    let far = line_of_fire_m(&r.world, &r.materials, from, cw_core::glam::Vec3::X, 9.0);
    assert_eq!(far, Some(0.0));
}

#[test]
fn the_same_shots_leave_the_same_world() {
    let run = |seed: u64| {
        let mut r = Range::new(&[("gravity_scale", "1.0"), ("drag_coeff", "0.01")]);
        r.shots = ProjectileWorld::new(Arc::clone(r.shots.registry()), seed);
        r.fill(p(40, 0, -60), p(60, 80, 60), "sandstone");
        let mut events = Vec::new();
        for k in 0..40 {
            r.fire(
                DVec3::new(0.0, 4.0, 0.0),
                DVec3::new(1.0, 0.05, 0.01 * f64::from(k)),
            );
            events.extend(r.shots.step(&mut r.world, &r.materials, &[]));
        }
        for _ in 0..60 {
            events.extend(r.shots.step(&mut r.world, &r.materials, &[]));
        }
        assert_eq!(events.len(), 40);
        (r.world.content_hash(), events)
    };
    let first = run(1);
    assert_eq!(first, run(1));
    assert_ne!(first.0, run(2).0, "the seed shapes the rims");
}
