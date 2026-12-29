//! The salvage caches: the bundled file, its resolved masses, the kind a ruin gets and bad data.
#![allow(clippy::expect_used)] // test helpers, not `#[test]` functions

use cw_data::{DataPack, MaterialRegistry, SalvageCacheError, SalvageCacheRegistry, kind_for_key};
use std::path::Path;

fn materials() -> MaterialRegistry {
    MaterialRegistry::load_bundled().expect("materials")
}

fn bundled() -> SalvageCacheRegistry {
    SalvageCacheRegistry::load_bundled().expect("caches")
}

#[test]
fn every_bundled_cache_names_a_solid_crate_and_gives_mass() {
    let mats = materials();
    let reg = bundled();
    let caches = reg.resolve(&mats).expect("resolved");
    assert_eq!(caches.len(), reg.len());
    assert!(caches.len() >= 3, "a few kinds of crate: {}", caches.len());
    for cache in &caches {
        let material = mats.get(cache.crate_material).expect("crate material");
        assert_eq!(
            material.phase,
            cw_data::Phase::Solid,
            "{} is drawn of a solid",
            cache.def.name
        );
        assert!(!cache.drops.is_empty());
        assert!(cache.total_mg() > 0);
        for &(id, mg) in &cache.drops {
            assert!(
                mats.get(id).is_some(),
                "{}: a known material",
                cache.def.name
            );
            assert!(mg > 0, "{}: a mass of its own", cache.def.name);
        }
        // The masses are the file's kilograms, exactly.
        for ((name, kg), &(id, mg)) in cache.def.drops.iter().zip(&cache.drops) {
            assert_eq!(mats.id_of(name), Some(id));
            assert_eq!(mg, (f64::from(*kg) * 1.0e6).round() as u64);
        }
    }
}

#[test]
fn a_ruin_always_gets_the_same_kind_of_crate() {
    let kinds = bundled().len();
    assert_eq!(kind_for_key(7, kinds), kind_for_key(7, kinds));
    // The ruins of a world spread over the kinds they were counted in.
    let seen: std::collections::BTreeSet<usize> = (0..64).map(|k| kind_for_key(k, kinds)).collect();
    assert_eq!(seen.len(), kinds, "{seen:?}");
    assert!(seen.iter().all(|k| *k < kinds));
    assert_eq!(kind_for_key(1234, 0), 0, "a world without caches");
}

#[test]
fn a_pack_brings_its_own_caches() {
    let dir = std::env::temp_dir().join(format!("cw_caches_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let text = r#"(caches: [(name: "tin_box", display_name: "Tin box",
        crate_material: "copper", drops: [("iron_ingot", 0.25)])])"#;
    std::fs::write(dir.join("salvage_caches.ron"), text).expect("write");
    let pack = DataPack::open(Some(&dir)).expect("pack");
    let reg = SalvageCacheRegistry::load_file(&pack.resolve("salvage_caches.ron")).expect("caches");
    assert_eq!((reg.len(), reg.is_empty()), (1, false));
    let resolved = reg.resolve(&materials()).expect("resolved");
    assert_eq!(resolved[0].total_mg(), 250_000);
    assert_eq!(resolved[0].def.display_name, "Tin box");
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn bad_caches_are_refused_by_name() {
    let reg = bundled();
    let good = reg.get(0).expect("a cache").clone();
    let error = |change: &dyn Fn(&mut cw_data::SalvageCacheDef)| {
        let mut def = good.clone();
        change(&mut def);
        let text = format!("(caches: [{}])", ron::to_string(&def).expect("text"));
        SalvageCacheRegistry::parse(&text, Path::new("test.ron"))
            .expect_err("refused")
            .to_string()
    };
    assert!(error(&|d| d.name = "Tin Box".into()).contains("snake_case"));
    assert!(error(&|d| d.display_name = " ".into()).contains("display_name"));
    assert!(error(&|d| d.drops.clear()).contains("holds nothing"));
    assert!(error(&|d| d.drops[0].1 = 0.0).contains("above 0"));
    assert!(error(&|d| d.drops[0].1 = 1.0e3).contains("at most"));
    // An unknown material is refused when the file is resolved against the registry.
    let mut def = good.clone();
    def.drops = vec![("unobtainium".to_owned(), 1.0)];
    let text = format!("(caches: [{}])", ron::to_string(&def).expect("text"));
    let parsed = SalvageCacheRegistry::parse(&text, Path::new("t.ron")).expect("parses");
    let e = parsed.resolve(&materials()).expect_err("refused");
    assert!(matches!(e, SalvageCacheError::Invalid { .. }), "{e}");
    assert!(e.to_string().contains("unobtainium"));
    // And a crate of something that is not solid cannot be drawn.
    let mut def = good.clone();
    def.crate_material = "water".to_owned();
    let text = format!("(caches: [{}])", ron::to_string(&def).expect("text"));
    let parsed = SalvageCacheRegistry::parse(&text, Path::new("t.ron")).expect("parses");
    let e = parsed.resolve(&materials()).expect_err("refused");
    assert!(e.to_string().contains("no solid"), "{e}");
    assert!(SalvageCacheRegistry::parse("(caches: [])", Path::new("t")).is_err());
}
