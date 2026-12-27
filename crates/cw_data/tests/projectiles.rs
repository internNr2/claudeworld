//! `projectiles.ron`: the bundled presets and what the loader refuses.
#![allow(clippy::expect_used)] // test helpers, not `#[test]` functions

use cw_data::{MaterialRegistry, ProjectileKind, ProjectileRegistry, ProjectilesError};
use std::path::Path;

fn materials() -> MaterialRegistry {
    MaterialRegistry::load_bundled().expect("materials")
}

#[test]
fn the_bundled_presets_load_and_differ_as_they_should() {
    let reg = ProjectileRegistry::load_bundled(&materials()).expect("projectiles");
    assert!(reg.len() >= 3 && !reg.is_empty());
    let get = |name: &str| {
        reg.get(reg.index_of(name).expect("defined"))
            .expect("there")
    };
    let (stone, slug, emp) = (get("slung_stone"), get("kinetic_slug"), get("emp_bolt"));
    assert_eq!(stone.ammo_tag.as_deref(), Some("stone"));
    assert!(slug.ammo_tag.is_none() && emp.ammo_tag.is_none());
    assert_eq!(stone.kind, ProjectileKind::Kinetic);
    assert_eq!(emp.kind, ProjectileKind::Emp);
    assert!(slug.muzzle_speed_m_s > emp.muzzle_speed_m_s);
    assert!(emp.muzzle_speed_m_s > stone.muzzle_speed_m_s);
    assert!(slug.crater_radius_m > stone.crater_radius_m);
    assert!(emp.damage < slug.damage && emp.gravity_scale < 0.5);
    assert_eq!(reg.index_of("nothing"), None);
}

const GOOD: &str = r#"(projectiles: [(
    name: "dart", display_name: "Dart", kind: Kinetic, mass_kg: 0.1, muzzle_speed_m_s: 20.0,
    drag_coeff: 0.01, gravity_scale: 1.0, damage: 5.0, penetration_mohs: 2.0,
    crater_radius_m: 0.1, tracer_color_srgb: (1, 2, 3), emissive_intensity: 1.0,
    ammo_tag: Some("wood"), cooldown_s: 0.5,
)])"#;

#[test]
fn invalid_parameters_are_rejected_by_name() {
    let materials = materials();
    let parse = |text: &str| ProjectileRegistry::parse(text, Path::new("test.ron"), &materials);
    assert_eq!(parse(GOOD).expect("valid").len(), 1);
    for (from, to, field) in [
        ("\"dart\"", "\"Big Dart\"", "snake_case"),
        ("\"Dart\"", "\" \"", "display_name"),
        ("mass_kg: 0.1", "mass_kg: 0.0", "mass_kg"),
        ("s: 20.0", "s: -1.0", "muzzle_speed_m_s"),
        ("s: 20.0", "s: 1.0e6", "muzzle_speed_m_s"),
        ("drag_coeff: 0.01", "drag_coeff: -0.01", "drag_coeff"),
        ("scale: 1.0", "scale: NaN", "gravity_scale"),
        ("damage: 5.0", "damage: -5.0", "damage"),
        ("mohs: 2.0", "mohs: 10.0", "penetration_mohs"),
        ("radius_m: 0.1", "radius_m: 50.0", "crater_radius_m"),
        ("intensity: 1.0", "intensity: inf", "emissive_intensity"),
        ("cooldown_s: 0.5", "cooldown_s: -0.5", "cooldown_s"),
        ("\"wood\"", "\"unobtainium\"", "ammo_tag"),
    ] {
        let text = GOOD.replace(from, to);
        assert_ne!(text, GOOD, "{from}");
        match parse(&text) {
            Err(ProjectilesError::Invalid { message, .. }) => {
                assert!(message.contains(field), "{message}");
            }
            other => panic!("{to}: {other:?}"),
        }
    }
    let twice = GOOD.replace(
        ")])",
        &format!("), {}", GOOD.trim_start_matches("(projectiles: [")),
    );
    let message = parse(&twice).expect_err("twice").to_string();
    assert!(message.contains("twice"), "{message}");
    assert!(parse("(projectiles: [])").is_err(), "none at all");
    assert!(matches!(
        parse(&GOOD.replace("damage", "harm")),
        Err(ProjectilesError::Data(_))
    ));
}
