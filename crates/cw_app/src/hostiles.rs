//! The fight between the player and the hostile machines of `cw_sim_animals` (R12): tells them
//! where the player walks, lets their strikes hurt and hands over the scrap of the wrecked ones.
//!
//! All of it happens in the hook after every simulation tick, after the player and the
//! projectiles, so that the same inputs at the same ticks give the same fight. The hits of the
//! projectiles are passed on in [`crate::ballistics`].

use crate::audio::Cue;
use crate::sim_animals::AnimalsTool;
use crate::sim_host::AfterTick;
use crate::survival::SharedPlayer;
use cw_audio::SfxKind;
use cw_core::glam::DVec3;
use cw_data::{AnimalRegistry, MaterialRegistry};
use cw_sim_animals::{AnimalsHandle, HostileAttack, SalvageEvent};
use cw_voxel::VoxelWorld;
use std::sync::Arc;

/// Height above its feet from which a machine strikes, m.
const STRIKE_HEIGHT_M: f64 = 0.6;

/// The hook `inner` (the player and the projectiles) followed by the machines' side of the fight.
pub fn after_tick(
    mut inner: AfterTick,
    player: &SharedPlayer,
    animals: Option<&AnimalsTool>,
    materials: &Arc<MaterialRegistry>,
) -> AfterTick {
    let Some(animals) = animals else {
        return inner;
    };
    let mut fight = Fight {
        player: player.clone(),
        animals: animals.handle.clone(),
        species: Arc::clone(animals.registry()),
        materials: Arc::clone(materials),
        hunted: false,
    };
    Box::new(move |world: &mut VoxelWorld, next_tick: u64| {
        let events = inner(world, next_tick);
        fight.tick();
        events
    })
}

struct Fight {
    player: SharedPlayer,
    animals: AnimalsHandle,
    species: Arc<AnimalRegistry>,
    materials: Arc<MaterialRegistry>,
    /// The machines know of the player.
    hunted: bool,
}

impl Fight {
    fn tick(&mut self) {
        let feet_m = self.player.body_feet_m();
        // Only on the change to nobody: a scripted scene may hold out a target of its own.
        if feet_m.is_some() || self.hunted {
            self.animals.set_player(feet_m);
        }
        self.hunted = feet_m.is_some();
        // Taken in fly mode, too, so that no old strike lands later.
        for attack in self.animals.take_attacks() {
            if feet_m.is_some() {
                self.strike(&attack);
            }
        }
        for wreck in self.animals.take_salvage() {
            self.collect(&wreck);
        }
    }

    fn strike(&self, attack: &HostileAttack) {
        let name = self.name(attack.species);
        let from_m = attack.pos_m + DVec3::Y * STRIKE_HEIGHT_M;
        let cue = Cue::at(SfxKind::ImpactSoft, from_m);
        self.player
            .strike(attack.damage, format!("{name} strikes you"), cue);
    }

    fn collect(&self, wreck: &SalvageEvent) {
        let mut parts = Vec::with_capacity(wreck.drops.len());
        for &(material, mass_kg) in &wreck.drops {
            let mg = (f64::from(mass_kg) * cw_game::MG_PER_KG).round() as u64;
            self.player.receive(material, mg);
            let what = self.materials.get(material);
            let what = what.map_or("scrap", |m| m.display_name.as_str());
            parts.push(format!("{mass_kg:.1} kg {}", what.to_lowercase()));
        }
        let name = self.name(wreck.species);
        let text = if parts.is_empty() {
            format!("{name} destroyed")
        } else {
            format!("Salvaged {}", parts.join(", "))
        };
        tracing::info!(id = wreck.id.0, name, "{text}");
        self.player.tell(text);
    }

    fn name(&self, species: cw_sim_animals::AnimalSpeciesId) -> &str {
        let spec = self.species.get(species);
        spec.map_or("Something", |s| s.display_name.as_str())
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::ballistics::{BallisticsTool, SCRIPTED_SHOOTER, ScriptedShot};
    use crate::micro_world::MicroWorldTool;
    use crate::survival::test_player;
    use cw_core::coords::VoxelPos;
    use cw_data::ProjectileRegistry;
    use cw_sim::Sim;
    use cw_voxel::{Voxel, VoxelBounds};

    const HOUND: &str = "stalker_hound";

    /// A plain with a hound on it and a player who can walk up to it.
    struct Rig {
        world: VoxelWorld,
        materials: Arc<MaterialRegistry>,
        player: SharedPlayer,
        shots: BallisticsTool,
        animals: AnimalsTool,
        sim: Sim,
        hook: AfterTick,
        tick: u64,
    }

    impl Rig {
        fn new(hound_m: DVec3) -> Self {
            let materials = Arc::new(MaterialRegistry::load_bundled().expect("materials"));
            let p = VoxelPos::new;
            let mut world = VoxelWorld::new(VoxelBounds::new(p(-640, -32, -640), p(640, 96, 640)));
            let rock = Voxel::from_material(materials.id_of("granite").expect("granite"));
            world.fill_box(p(-640, -32, -640), p(640, 0, 640), rock);
            let player = SharedPlayer::new(test_player(&materials));
            let defs = ProjectileRegistry::load_bundled(&materials).expect("projectiles");
            let shots = BallisticsTool::new(Arc::new(defs), Arc::clone(&materials), 7);
            let port = cw_sim::ForagePort::new();
            let created = crate::sim_animals::create(&[], &materials, port).expect("data");
            let (subsystem, animals) = created.expect("switched on");
            let mut sim = Sim::new(7);
            sim.add_subsystem(Box::new(subsystem), 1);
            let hook = after_tick(
                shots.after_tick(&player, Some(&animals)),
                &player,
                Some(&animals),
                &materials,
            );
            animals.handle.spawn_species(HOUND, hound_m).expect(HOUND);
            let mut rig = Self {
                world,
                materials,
                player,
                shots,
                animals,
                sim,
                hook,
                tick: 0,
            };
            rig.run(1);
            rig
        }

        fn run(&mut self, ticks: u32) {
            for _ in 0..ticks {
                self.sim.tick(&mut self.world, &self.materials);
                self.tick += 1;
                for event in (self.hook)(&mut self.world, self.tick) {
                    self.sim.emit(event);
                }
            }
        }

        /// Shoots at the hound from 3 m above it, and lets the hit arrive.
        fn shoot(&mut self, projectile: &str) -> Vec<SfxKind> {
            let at_m = self.animals.handle.hitboxes()[0].center_m;
            self.shots.shoot(ScriptedShot {
                def_idx: self.shots.registry().index_of(projectile).expect("defined"),
                shooter: SCRIPTED_SHOOTER,
                muzzle_m: at_m + DVec3::Y * 3.0,
                dir: DVec3::NEG_Y,
            });
            self.run(2);
            self.shots.frame(1.0e9, 1.0 / 60.0);
            let heard = self.shots.cues.drain(..).map(|c| c.kind).collect();
            // The cooldown of the shooter.
            self.run(12);
            heard
        }

        fn carried(&self, material: &str) -> u64 {
            let id = self.materials.id_of(material).expect("material");
            self.player.tool().carried_mg(id)
        }
    }

    #[test]
    fn an_emp_bolt_stuns_a_hound_and_slugs_wreck_it_for_its_salvage() {
        // Out of sight of the player.
        let mut rig = Rig::new(DVec3::new(50.0, 0.0, 0.0));
        assert!(rig.animals.stunned_ids().is_empty());
        let heard = rig.shoot("emp_bolt");
        assert!(heard.contains(&SfxKind::ImpactMetal), "{heard:?}");
        let snap = rig.animals.handle.snapshot();
        let hound = snap.combat[0];
        assert!(hound.stun_remaining_s > 0.0);
        assert!(hound.health > 0.5 * hound.max_health, "stunned, not dead");
        assert_eq!(rig.animals.stunned_ids(), [hound.hitbox.id.0]);

        assert_eq!((rig.carried("iron_ingot"), rig.carried("copper")), (0, 0));
        for _ in 0..4 {
            if !rig.animals.handle.hitboxes().is_empty() {
                rig.shoot("kinetic_slug");
            }
        }
        let snap = rig.animals.handle.snapshot();
        assert_eq!((snap.animals.len(), snap.stats.destroyed), (0, 1));
        // The drops of `animals.ron`, in the pack, once.
        assert_eq!(rig.carried("iron_ingot"), 1_500_000);
        assert_eq!(rig.carried("copper"), 600_000);
        assert!(rig.animals.handle.take_salvage().is_empty());
        let player = rig.player.tool();
        let told = player.notice().expect("a message");
        assert_eq!(told, "Salvaged 1.5 kg iron ingot, 0.6 kg copper");
    }

    /// The perimeter alarm of `earth_2100`, from the machine that sets it off to its scrap.
    #[test]
    fn a_hound_sets_off_the_alarm_until_it_is_stunned_wrecked_and_salvaged() {
        // Out of sight of the player.
        let mut rig = Rig::new(DVec3::new(50.0, 0.0, 0.0));
        let mut micro = MicroWorldTool::new(Arc::clone(&rig.materials), None, &[]);
        let alarm = crate::earth2100_demo::place_alarm(
            &mut micro,
            &rig.materials,
            DVec3::new(52.0, 0.0, 0.0),
            DVec3::new(53.0, 0.0, 0.0),
            0.0,
        );
        let alarm = alarm.expect("placed and wired");
        // Watches for ten seconds: the brightest flash, and how often the strobe opened.
        let watch = |rig: &Rig, micro: &mut MicroWorldTool| {
            let (mut peak_lm, mut flashes, mut open) = (0.0f64, 0, false);
            for _ in 0..600 {
                micro.set_nearby_targets(&rig.animals.positions_m());
                micro.step(None, 1.0 / 60.0);
                let strobe = micro.world().device(alarm.strobe).expect("strobe");
                peak_lm = peak_lm.max(strobe.reading().light_lm);
                flashes += u32::from(strobe.tripped && !open);
                open = strobe.tripped;
            }
            (peak_lm, flashes)
        };
        let (peak_lm, flashes) = watch(&rig, &mut micro);
        assert!(peak_lm > 100.0 && flashes >= 2, "{peak_lm} lm, {flashes}");
        // Stunned it still stands there: the alarm goes on.
        rig.shoot("emp_bolt");
        assert_eq!(rig.animals.stunned_ids().len(), 1);
        assert!(watch(&rig, &mut micro).0 > 100.0);
        for _ in 0..4 {
            if !rig.animals.handle.hitboxes().is_empty() {
                rig.shoot("kinetic_slug");
            }
        }
        assert_eq!(rig.animals.handle.snapshot().stats.destroyed, 1);
        assert_eq!(rig.carried("iron_ingot"), 1_500_000);
        assert_eq!(rig.carried("copper"), 600_000);
        // Nothing is near any more: after the last glow it stays dark.
        watch(&rig, &mut micro);
        assert_eq!(watch(&rig, &mut micro), (0.0, 0));
    }

    /// A hound out of the player's sight, and a sensor wired in series with an EMP emitter beside
    /// it: the machine that comes within six metres is what closes the circuit.
    #[test]
    fn an_emp_pulse_of_a_wired_emitter_stuns_the_machine_that_comes_near() {
        let mut rig = Rig::new(DVec3::new(50.0, 0.0, 0.0));
        let mut micro = MicroWorldTool::new(Arc::clone(&rig.materials), None, &[]);
        let place = |micro: &mut MicroWorldTool, bp, at_m: DVec3| {
            let pose = cw_sim_industry::DevicePose {
                pos_m: at_m,
                yaw_rad: 0.0,
                scale_m: cw_sim_industry::DEFAULT_DEVICE_SCALE_M,
            };
            let supply = cw_sim_industry::BenchSupply {
                emf_v: 12.0,
                source_resistance_ohm: cw_sim_industry::DEFAULT_SOURCE_RESISTANCE_OHM,
            };
            let part = crate::micro_world::build_part(bp, &rig.materials).expect("part");
            micro.place(part, pose, supply)
        };
        use cw_sim_industry::{Blueprint, Pin};
        let near_m = DVec3::new(52.0, 0.0, 0.0);
        let sensor = place(&mut micro, Blueprint::ProximitySensor, near_m);
        let emitter = place(
            &mut micro,
            Blueprint::EmpDischarge,
            near_m + DVec3::new(0.6, 0.0, 0.0),
        );
        let pin = |device, pin| cw_sim_industry::PinRef { device, pin };
        for (from, to) in [(Pin::B, Pin::A), (Pin::A, Pin::B)] {
            micro
                .connect(pin(sensor, from), pin(emitter, to))
                .expect("wired");
        }
        micro.set_power(emitter, true);
        let mut pulses = Vec::new();
        for _ in 0..2 {
            micro.set_nearby_targets(&rig.animals.positions_m());
            micro.step(None, 1.0 / 60.0);
            pulses.extend(micro.take_emp_pulses());
        }
        // The hound stands two metres off: the sensor closes and the emitter fires at once.
        assert_eq!(pulses.len(), 1, "{pulses:?}");
        assert_eq!((pulses[0].device_id, pulses[0].range_m), (emitter, 8.0));
        assert_eq!(rig.animals.emp_stun(pulses[0].pos_m, pulses[0].range_m), 1);
        rig.run(2);
        assert_eq!(rig.animals.stunned_ids().len(), 1);
        // It rests: nothing more is fired for eight seconds, and the hound is only stunned.
        let mut more = Vec::new();
        for _ in 0..120 {
            micro.set_nearby_targets(&rig.animals.positions_m());
            micro.step(None, 1.0 / 60.0);
            more.extend(micro.take_emp_pulses());
        }
        assert!(more.is_empty(), "{more:?}");
        assert_eq!(rig.animals.handle.snapshot().stats.destroyed, 0);
    }

    #[test]
    fn a_hound_runs_up_to_a_walking_player_and_hurts_them() {
        let mut rig = Rig::new(DVec3::new(20.0, 0.0, 0.0));
        let full = rig.player.tool().health_hp().expect("life");
        rig.run(20);
        assert_eq!(rig.player.tool().health_hp(), Some(full), "not there yet");
        rig.run(60);
        let hound = rig.animals.handle.snapshot().animals[0].pos_m;
        assert!(hound.distance(rig.player.tool().feet_m()) < 2.0);
        let hurt = rig.player.tool().health_hp().expect("alive");
        assert!(hurt <= full - 11.0, "{hurt} of {full}");
        let told = rig.player.tool().notice().map(str::to_owned);
        assert!(told.is_some_and(|t| t.contains("strikes you")));
    }

    #[test]
    fn nobody_hunts_a_flying_camera() {
        let mut rig = Rig::new(DVec3::new(10.0, 0.0, 0.0));
        rig.run(1);
        let fly = crate::camera::FlyCamera::new(DVec3::Y, 0.0, 0.0);
        rig.player.toggle(&fly);
        assert!(rig.player.is_fly());
        // It goes where the body was for its four seconds of memory, then back to its patrol.
        rig.run(80);
        rig.run(40);
        let state = rig.animals.handle.snapshot().animals[0].state;
        assert_ne!(state, cw_sim_animals::BehaviorState::Hunt);
        assert!(
            rig.animals.handle.take_attacks().is_empty(),
            "nobody to strike"
        );
    }
}
