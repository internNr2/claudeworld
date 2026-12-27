//! App side of the projectiles (`cw_game::ProjectileWorld`, R12 stage 1): the trigger of the
//! player, the flight in the simulation ticks, and the tracers, sparks, flashes and sounds of the
//! frame.
//!
//! The projectiles fly in the hook after every simulation tick, right after the player, so the
//! same inputs at the same ticks give the same craters. Each tick notes what happened with its
//! moment in ticks; the frame shows it when the drawn moment ([`SimHost::display_tick`]) gets
//! there, so a tracer reaches the wall when the sparks fly.
//!
//! [`SimHost::display_tick`]: crate::sim_host::SimHost::display_tick

use crate::audio::{Cue, Surface};
use crate::sim_animals::{self, AnimalsTool};
use crate::sim_host::AfterTick;
use crate::survival::SharedPlayer;
use cw_audio::SfxKind;
use cw_core::glam::{DVec3, Vec3};
use cw_data::{MaterialRegistry, ProjectileDef, ProjectileKind, ProjectileRegistry};
use cw_game::{
    ActorId, BALLISTICS_DT_S, BALLISTICS_STEPS_PER_TICK, FlightSegment, ImpactEvent, ImpactKind,
    ProjectileWorld, TargetHitbox, line_of_fire_m,
};
use cw_render::PointLight;
use cw_render_smooth::SmoothRenderer;
use cw_render_smooth::ballistic_fx::{BallisticFx, ImpactLook, Tracer};
use cw_sim::SimEvent;
use cw_sim_animals::{AnimalId, AnimalsHandle, Hitbox};
use cw_voxel::VoxelWorld;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use winit::keyboard::KeyCode;

/// Shoots or throws (held: again and again); with Shift takes the next projectile.
pub const FIRE_KEY: KeyCode = KeyCode::KeyT;
/// The player among the shooters (animals go by their own ids, which count up from 1).
const PLAYER: ActorId = ActorId::MAX;
/// The first shooter of the scripted scenes; they count down from here.
pub const SCRIPTED_SHOOTER: ActorId = PLAYER - 1;
/// The muzzle from the eye: to the right, down and ahead, m.
const MUZZLE_M: (f32, f32, f32) = (0.16, -0.14, 0.35);
/// The shot goes to what the crosshair is on, or this far ahead, m; what is nearer than the
/// second distance is shot at as if it were there.
const AIM_FAR_M: f32 = 80.0;
const AIM_NEAR_M: f32 = 1.5;
/// How long a message stays on the screen, s.
const TOAST_S: f64 = 2.0;
/// Speed at which a shot cracks at full loudness, m/s.
const LOUD_SPEED_M_S: f32 = 120.0;
/// Notes the frame did not fetch (a hidden window), at most.
const MAX_NOTES: usize = 4096;
/// Length of a step of the flight, ticks.
const STEP_TICKS: f64 = 1.0 / BALLISTICS_STEPS_PER_TICK as f64;
/// How readily rock and metal spark, and everything else.
const HARD_SPARKLE: f32 = 1.0;
const SOFT_SPARKLE: f32 = 0.45;

/// A shot of a scripted scene.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScriptedShot {
    /// Index into the registry.
    pub def_idx: usize,
    /// Who shoots (each shooter has a cooldown of its own).
    pub shooter: ActorId,
    /// Where it starts, world metres.
    pub muzzle_m: DVec3,
    /// Which way.
    pub dir: DVec3,
}

/// Something to see or hear.
#[derive(Clone, Debug)]
enum Note {
    Shot {
        def_idx: usize,
        at_m: DVec3,
    },
    Flight(FlightSegment),
    /// `on_machine`: it struck an armoured body.
    Impact {
        hit: ImpactEvent,
        on_machine: bool,
    },
    NoAmmo {
        def_idx: usize,
    },
}

/// A hit of a tick.
struct Hit {
    impact: ImpactEvent,
    /// It struck an armoured body.
    on_machine: bool,
}

/// What the player wants.
#[derive(Clone, Copy, Debug, Default)]
struct Trigger {
    /// The key went down since the last tick.
    pulled: bool,
    held: bool,
    eye_m: DVec3,
    forward: Vec3,
}

/// The part the simulation ticks work on.
struct Range {
    flying: ProjectileWorld,
    /// The projectile the player shoots.
    selected: usize,
    trigger: Trigger,
    scripted: Vec<ScriptedShot>,
    /// What happened, and when (in ticks).
    notes: Vec<(f64, Note)>,
}

impl Range {
    fn note(&mut self, at_tick: f64, note: Note) {
        if self.notes.len() < MAX_NOTES {
            self.notes.push((at_tick, note));
        }
    }

    fn shoot(&mut self, now: f64, shot: &ScriptedShot) {
        let ScriptedShot {
            def_idx, muzzle_m, ..
        } = *shot;
        let fired = (self.flying).fire(def_idx, shot.shooter, muzzle_m, shot.dir);
        if fired.is_some() {
            let at_m = muzzle_m;
            self.note(now, Note::Shot { def_idx, at_m });
        }
    }

    /// The player's shot, if the trigger is pulled, the weapon ready and there is ammunition:
    /// `pay` takes that out of the pack.
    fn pull_trigger(
        &mut self,
        now: f64,
        world: &VoxelWorld,
        materials: &MaterialRegistry,
        pay: impl FnOnce(&ProjectileDef) -> bool,
    ) {
        let trigger = self.trigger;
        self.trigger.pulled = false;
        let wanted = trigger.pulled || trigger.held;
        if !wanted || !self.flying.is_ready(PLAYER) {
            return;
        }
        let def_idx = self.selected;
        let registry = Arc::clone(self.flying.registry());
        let Some(def) = registry.get(def_idx) else {
            return;
        };
        if !pay(def) {
            // Once per pull, not as long as the key is held.
            if trigger.pulled {
                self.note(now, Note::NoAmmo { def_idx });
            }
            return;
        }
        let (muzzle_m, dir) = aim(world, materials, trigger.eye_m, trigger.forward);
        let shot = ScriptedShot {
            def_idx,
            shooter: PLAYER,
            muzzle_m,
            dir,
        };
        self.shoot(now, &shot);
    }

    /// One simulation tick; `now` is its start in ticks. Returns the hits.
    fn tick(
        &mut self,
        now: f64,
        world: &mut VoxelWorld,
        materials: &MaterialRegistry,
        targets: impl FnOnce() -> Vec<Hitbox>,
    ) -> Vec<Hit> {
        for shot in std::mem::take(&mut self.scripted) {
            self.shoot(now, &shot);
        }
        let mut hits = Vec::new();
        // The steps run on even with nothing in the air: the cooldowns count them.
        let targets = if self.flying.active().is_empty() {
            Vec::new()
        } else {
            targets()
        };
        let volumes: Vec<TargetHitbox> = targets.iter().map(sim_animals::target_of).collect();
        for step in 0..BALLISTICS_STEPS_PER_TICK {
            let at = now + f64::from(step) * STEP_TICKS;
            let impacts = self.flying.step(world, materials, &volumes);
            for segment in self.flying.segments().to_vec() {
                self.note(at, Note::Flight(segment));
            }
            for impact in impacts {
                let when = at + f64::from(impact.share) * STEP_TICKS;
                let on_machine = struck_machine(&impact, &targets);
                let hit = impact.clone();
                self.note(when, Note::Impact { hit, on_machine });
                hits.push(Hit { impact, on_machine });
            }
        }
        hits
    }
}

/// Where the shot of an eye at `eye_m` looking along `forward` starts, and which way it goes: from
/// the hand to what the crosshair is on. With the hand in a wall it starts at the eye.
fn aim(
    world: &VoxelWorld,
    materials: &MaterialRegistry,
    eye_m: DVec3,
    forward: Vec3,
) -> (DVec3, DVec3) {
    let free = |dir: Vec3, max_m: f32| line_of_fire_m(world, materials, eye_m, dir, max_m);
    let right = forward.cross(Vec3::Y).normalize_or(Vec3::X);
    let up = right.cross(forward);
    let hand = right * MUZZLE_M.0 + up * MUZZLE_M.1 + forward * MUZZLE_M.2;
    let target_m = free(forward, AIM_FAR_M)
        .unwrap_or(AIM_FAR_M)
        .max(AIM_NEAR_M);
    let target = (forward * target_m).as_dvec3();
    if free(hand, hand.length()).is_some() {
        return (eye_m, target);
    }
    let hand = hand.as_dvec3();
    (eye_m + hand, target - hand)
}

fn lock(range: &Mutex<Range>) -> MutexGuard<'_, Range> {
    range.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The projectiles as the app uses them.
pub struct BallisticsTool {
    range: Arc<Mutex<Range>>,
    defs: Arc<ProjectileRegistry>,
    materials: Arc<MaterialRegistry>,
    /// What the drawn moment has not reached yet.
    pending: Vec<(f64, Note)>,
    fx: BallisticFx,
    tracers: Vec<Tracer>,
    toast: Option<(String, f64)>,
    /// What there is to hear, until the app plays it.
    pub cues: Vec<Cue>,
}

impl BallisticsTool {
    /// Nothing in the air yet; `seed` shapes the craters.
    pub fn new(defs: Arc<ProjectileRegistry>, materials: Arc<MaterialRegistry>, seed: u64) -> Self {
        let range = Range {
            flying: ProjectileWorld::new(Arc::clone(&defs), seed),
            selected: 0,
            trigger: Trigger::default(),
            scripted: Vec::new(),
            notes: Vec::new(),
        };
        Self {
            range: Arc::new(Mutex::new(range)),
            defs,
            materials,
            pending: Vec::new(),
            fx: BallisticFx::default(),
            tracers: Vec::new(),
            toast: None,
            cues: Vec::new(),
        }
    }

    /// The hook that ticks the `player`, then the projectiles, after every simulation tick. The
    /// `animals` can be shot.
    pub fn after_tick(&self, player: &SharedPlayer, animals: Option<&AnimalsTool>) -> AfterTick {
        let mut tick_player = player.after_tick();
        let player = player.clone();
        let range = Arc::clone(&self.range);
        let materials = Arc::clone(&self.materials);
        let animals = animals.map(|a| a.handle.clone());
        Box::new(move |world: &mut VoxelWorld, next_tick: u64| {
            let mut events = tick_player(world, next_tick);
            let mut range = lock(&range);
            // The state after this tick is drawn at `next_tick`.
            let now = next_tick.saturating_sub(1) as f64;
            range.pull_trigger(now, world, &materials, |def| player.pay_ammo(def));
            let hits = range.tick(now, world, &materials, || {
                animals
                    .as_ref()
                    .map_or_else(Vec::new, AnimalsHandle::hitboxes)
            });
            for hit in &hits {
                let region = hit.impact.carved_region();
                events.extend(region.map(|region| SimEvent::VoxelsRemoved { region }));
                pass_on(animals.as_ref(), hit);
            }
            events
        })
    }

    /// The projectiles there are.
    pub fn registry(&self) -> &Arc<ProjectileRegistry> {
        &self.defs
    }

    /// The view of this frame, and whether the trigger is held.
    pub fn aim(&self, eye_m: DVec3, forward: Vec3, held: bool) {
        let trigger = &mut lock(&self.range).trigger;
        (trigger.eye_m, trigger.forward, trigger.held) = (eye_m, forward, held);
    }

    /// The trigger is pulled: one shot at the next tick, however short the pull.
    pub fn pull(&self) {
        lock(&self.range).trigger.pulled = true;
    }

    /// Takes the next projectile.
    pub fn cycle(&mut self) {
        let mut range = lock(&self.range);
        range.selected = (range.selected + 1) % self.defs.len().max(1);
        let def = self.defs.get(range.selected);
        drop(range);
        if let Some(def) = def {
            self.toast = Some((format!("{}  [T] shoot", def.display_name), TOAST_S));
        }
    }

    /// Shoots at the next tick, for the scripted scenes.
    pub fn shoot(&self, shot: ScriptedShot) {
        lock(&self.range).scripted.push(shot);
    }

    /// The tracers in the air, as drawn in the last frame.
    pub fn tracers(&self) -> &[Tracer] {
        &self.tracers
    }

    /// Sparks that still fly.
    pub fn spark_count(&self) -> usize {
        self.fx.spark_count()
    }

    /// Brings the drawing to `display_tick`, `dt_s` after the last frame: moves the tracers, sets
    /// off the sparks, flashes and sounds of what the drawn moment has reached.
    pub fn frame(&mut self, display_tick: f64, dt_s: f32) {
        self.fx.advance(dt_s);
        self.pending.append(&mut lock(&self.range).notes);
        self.tracers.clear();
        for (at, note) in std::mem::take(&mut self.pending) {
            if at > display_tick {
                self.pending.push((at, note));
                continue;
            }
            match note {
                Note::Flight(segment) => {
                    let until = at + f64::from(segment.share) * STEP_TICKS;
                    if display_tick < until {
                        let share = (display_tick - at) / (until - at);
                        self.tracers.extend(self.tracer(&segment, share));
                        self.pending.push((at, note));
                    }
                }
                Note::Shot { def_idx, at_m } => self.show_shot(def_idx, at_m),
                Note::Impact { hit, on_machine } => self.show_impact(&hit, on_machine),
                Note::NoAmmo { def_idx } => {
                    let text = self.defs.get(def_idx).map(no_ammo_text);
                    self.toast = text.map(|t| (t, TOAST_S));
                }
            }
        }
    }

    fn tracer(&self, s: &FlightSegment, share: f64) -> Option<Tracer> {
        let def = self.defs.get(s.def_idx)?;
        let way = s.to_m - s.from_m;
        Some(Tracer {
            pos_m: s.from_m + way * share,
            flown_m: s.flown_m + way.length() * share,
            vel_m_s: way / (BALLISTICS_DT_S * f64::from(s.share).max(1.0e-6)),
            color_srgb: def.tracer_color_srgb,
            emissive: def.emissive_intensity,
        })
    }

    fn show_shot(&mut self, def_idx: usize, at_m: DVec3) {
        let Some(def) = self.defs.get(def_idx) else {
            return;
        };
        (self.fx).muzzle(at_m, def.tracer_color_srgb, def.emissive_intensity);
        let kind = match def.kind {
            ProjectileKind::Kinetic => SfxKind::ProjectileFire,
            ProjectileKind::Emp => SfxKind::EmpFire,
        };
        // A slow one is flung rather than fired.
        let force = (def.muzzle_speed_m_s / LOUD_SPEED_M_S).clamp(0.3, 1.0);
        self.cues.push(Cue {
            gain: force,
            pitch: 0.7 + 0.3 * force,
            ..Cue::at(kind, at_m)
        });
    }

    fn show_impact(&mut self, impact: &ImpactEvent, on_machine: bool) {
        let Some(def) = self.defs.get(impact.def_idx) else {
            return;
        };
        let kind = match &impact.kind {
            ImpactKind::Voxel { material, .. } => {
                let struck = self.materials.get(*material);
                struck.map_or(SfxKind::ImpactSoft, Surface::impact)
            }
            ImpactKind::Entity { .. } if on_machine => SfxKind::ImpactMetal,
            ImpactKind::Entity { .. } => SfxKind::ImpactSoft,
        };
        self.cues.push(Cue::at(kind, impact.position_m));
        let hard = matches!(kind, SfxKind::ImpactRock | SfxKind::ImpactMetal);
        self.fx.impact(&ImpactLook {
            pos_m: impact.position_m,
            normal: impact.normal,
            vel_m_s: impact.velocity_m_s,
            color_srgb: impact.tracer_color_srgb,
            emissive: def.emissive_intensity,
            sparkle: if hard { HARD_SPARKLE } else { SOFT_SPARKLE },
            seed: impact.projectile,
        });
    }

    /// Hands the tracers and sparks of [`BallisticsTool::frame`] to the renderer.
    pub fn draw(&mut self, smooth: &mut SmoothRenderer, dt_s: f32) {
        smooth.set_bolts(self.fx.bolts(&self.tracers, dt_s));
    }

    /// Appends the light of the flashes and tracers.
    pub fn append_lights(&self, out: &mut Vec<PointLight>) {
        self.fx.append_lights(&self.tracers, out);
    }

    /// Shows the last message under the crosshair for a moment.
    pub fn hud(&mut self, ctx: &egui::Context, dt_s: f64) {
        if let Some((text, left_s)) = self.toast.as_mut() {
            cw_ui::crosshair_toast(ctx, "ballistics", text);
            *left_s -= dt_s;
        }
        self.toast.take_if(|(_, left_s)| *left_s <= 0.0);
    }
}

fn no_ammo_text(def: &ProjectileDef) -> String {
    let what = def.ammo_tag.as_deref().unwrap_or("ammunition");
    format!(
        "{}: needs {:.2} kg of {what}",
        def.display_name, def.mass_kg
    )
}

/// Whether `impact` struck a machine among the `targets` (sorted by id).
fn struck_machine(impact: &ImpactEvent, targets: &[Hitbox]) -> bool {
    let ImpactKind::Entity { id, .. } = impact.kind else {
        return false;
    };
    targets
        .binary_search_by_key(&AnimalId(id), |t| t.id)
        .is_ok_and(|i| targets[i].mechanical)
}

/// Passes a hit on. An electromagnetic pulse does nothing to flesh.
fn pass_on(animals: Option<&AnimalsHandle>, hit: &Hit) {
    if let ImpactKind::Entity {
        id, damage, is_emp, ..
    } = hit.impact.kind
        && let Some(animals) = animals.filter(|_| hit.on_machine || !is_emp)
    {
        animals.apply_damage(AnimalId(id), damage, is_emp);
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::survival::test_player;
    use cw_core::coords::VoxelPos;
    use cw_sim::Sim;
    use cw_sim_structural::{Structural, StructuralConfig};
    use cw_voxel::{Voxel, VoxelBounds};

    struct Rig {
        world: VoxelWorld,
        materials: Arc<MaterialRegistry>,
        player: SharedPlayer,
        tool: BallisticsTool,
        hook: AfterTick,
        tick: u64,
    }

    fn p(x: i32, y: i32, z: i32) -> VoxelPos {
        VoxelPos::new(x, y, z)
    }

    impl Rig {
        fn new() -> Self {
            let materials = Arc::new(MaterialRegistry::load_bundled().expect("materials"));
            let defs = ProjectileRegistry::load_bundled(&materials).expect("projectiles");
            let bounds = VoxelBounds::new(p(-128, 0, -128), p(256, 256, 256));
            let mut world = VoxelWorld::new(bounds);
            let rock = Voxel::from_material(materials.id_of("granite").expect("granite"));
            world.fill_box(p(-128, 0, -128), p(256, 50, 256), rock);
            let player = SharedPlayer::new(test_player(&materials));
            let tool = BallisticsTool::new(Arc::new(defs), Arc::clone(&materials), 7);
            let hook = tool.after_tick(&player, None);
            Self {
                world,
                materials,
                player,
                tool,
                hook,
                tick: 0,
            }
        }

        fn fill(&mut self, min: VoxelPos, max: VoxelPos, material: &str) {
            let id = self.materials.id_of(material).expect("material");
            self.world.fill_box(min, max, Voxel::from_material(id));
        }

        fn after_tick(&mut self) -> Vec<SimEvent> {
            self.tick += 1;
            (self.hook)(&mut self.world, self.tick)
        }

        /// Index of the first projectile that `wanted` picks.
        fn def(&self, wanted: impl Fn(&ProjectileDef) -> bool) -> usize {
            self.tool.registry().iter().position(wanted).expect("one")
        }

        fn breaker(&self) -> usize {
            self.def(|d| d.kind == ProjectileKind::Kinetic && d.ammo_tag.is_none())
        }

        fn select(&mut self, def_idx: usize) {
            while lock(&self.tool.range).selected != def_idx {
                self.tool.cycle();
            }
        }

        /// Draws the moment `to_tick`; returns what was heard since the last one.
        fn draw(&mut self, to_tick: f64) -> Vec<SfxKind> {
            self.tool.frame(to_tick, 1.0 / 60.0);
            self.tool.cues.drain(..).map(|c| c.kind).collect()
        }
    }

    #[test]
    fn a_slab_falls_when_its_pillar_is_shot_out() {
        let mut rig = Rig::new();
        // A slab on one thin pillar.
        rig.fill(p(29, 50, 29), p(31, 60, 31), "granite");
        rig.fill(p(20, 60, 20), p(40, 64, 40), "granite");
        let (structural, view) = Structural::with_config(StructuralConfig::default());
        let mut sim = Sim::new(7);
        sim.add_subsystem(Box::new(structural), 1);
        let run = |rig: &mut Rig, sim: &mut Sim, ticks: u32| {
            for _ in 0..ticks {
                sim.tick(&mut rig.world, &rig.materials);
                for event in rig.after_tick() {
                    sim.emit(event);
                }
            }
        };
        run(&mut rig, &mut sim, 10);
        assert_eq!(view.stats().detached_voxels_total, 0, "it stands");

        let shot = ScriptedShot {
            def_idx: rig.breaker(),
            shooter: SCRIPTED_SHOOTER,
            muzzle_m: DVec3::new(3.0, 5.5, -2.0),
            dir: DVec3::Z,
        };
        rig.tool.shoot(shot);
        run(&mut rig, &mut sim, 12);
        assert!(rig.world.get(p(30, 55, 30)).is_air(), "the pillar is cut");
        assert!(view.stats().detached_voxels_total >= 1600, "the slab too");
        run(&mut rig, &mut sim, 20);
        assert!(rig.world.get(p(21, 63, 21)).is_air(), "it has fallen");
    }

    #[test]
    fn a_shot_animal_dies_and_a_pulse_does_nothing_to_it() {
        let mut rig = Rig::new();
        let port = cw_sim::ForagePort::new();
        let created = sim_animals::create(&[], &rig.materials, port).expect("animal data");
        let (animals, tool) = created.expect("switched on");
        rig.hook = rig.tool.after_tick(&rig.player, Some(&tool));
        let mut sim = Sim::new(7);
        sim.add_subsystem(Box::new(animals), 1);
        // The biggest one is the easiest to hit; slugs still kill it.
        let (species, spec) = (tool.registry().iter())
            .max_by(|a, b| a.1.adult_mass_kg.total_cmp(&b.1.adult_mass_kg))
            .expect("species");
        let age_days = f64::from(spec.max_age_days) * 0.5;
        tool.handle
            .spawn(species, DVec3::new(3.0, 5.0, 6.0), age_days);
        sim.tick(&mut rig.world, &rig.materials);

        for (kind, dead) in [(ProjectileKind::Emp, 0), (ProjectileKind::Kinetic, 1)] {
            let target = tool.handle.hitboxes()[0];
            let muzzle_m = target.center_m - DVec3::Z * 2.5;
            rig.tool.shoot(ScriptedShot {
                def_idx: rig.def(|d| d.kind == kind && d.ammo_tag.is_none()),
                shooter: SCRIPTED_SHOOTER,
                muzzle_m,
                dir: DVec3::Z,
            });
            rig.after_tick();
            assert!(rig.draw(1.0e9).contains(&SfxKind::ImpactSoft), "it is hit");
            sim.tick(&mut rig.world, &rig.materials);
            let snapshot = tool.handle.snapshot();
            assert_eq!(snapshot.stats.destroyed, dead, "{kind:?}");
            assert_eq!(snapshot.animals.is_empty(), dead == 1);
            // The cooldown of the shooter.
            for _ in 0..20 {
                rig.after_tick();
            }
        }
    }

    #[test]
    fn the_trigger_shoots_once_per_pull_and_again_while_held() {
        let mut rig = Rig::new();
        let breaker = rig.breaker();
        rig.select(breaker);
        let shots = |rig: &mut Rig, ticks: u32| {
            for _ in 0..ticks {
                rig.after_tick();
            }
            let cues = rig.draw(1.0e9);
            cues.iter()
                .filter(|&&k| k == SfxKind::ProjectileFire)
                .count()
        };
        let eye_m = DVec3::new(3.0, 7.0, 3.0);
        rig.tool.aim(eye_m, Vec3::Z, false);
        assert_eq!(shots(&mut rig, 20), 0);
        rig.tool.pull();
        assert_eq!(shots(&mut rig, 20), 1, "one pull, one shot");
        rig.tool.aim(eye_m, Vec3::Z, true);
        let cooldown_s = rig.tool.registry().get(breaker).expect("def").cooldown_s;
        let held = shots(&mut rig, 20);
        let expected = (1.0 / cooldown_s) as usize;
        assert!((expected..=expected + 1).contains(&held), "{held}");
    }

    #[test]
    fn a_walking_player_pays_for_the_shot() {
        let mut rig = Rig::new();
        let slung = rig.def(|d| d.ammo_tag.is_some());
        rig.select(slung);
        let def = rig.tool.registry().get(slung).expect("def").clone();
        rig.tool.aim(DVec3::new(3.0, 7.0, 3.0), Vec3::Z, false);
        rig.tool.pull();
        rig.after_tick();
        assert!(!rig.draw(1.0e9).contains(&SfxKind::ProjectileFire));
        let toast = rig.tool.toast.clone().expect("says why");
        assert_eq!(toast.0, no_ammo_text(&def));

        let tag = def.ammo_tag.as_ref().expect("tag");
        let (stone, _) = (rig.materials.iter())
            .find(|(_, m)| m.tags.contains(tag))
            .expect("ammunition");
        let shot_mg = (f64::from(def.mass_kg) * cw_game::MG_PER_KG).round() as u64;
        rig.player.tool().give_mg(stone, 2 * shot_mg);
        rig.tool.pull();
        rig.after_tick();
        assert!(rig.draw(1.0e9).contains(&SfxKind::ProjectileFire));
        assert_eq!(rig.player.tool().carried_mg(stone), shot_mg);
    }

    #[test]
    fn the_shot_goes_from_the_hand_to_the_crosshair() {
        let mut rig = Rig::new();
        let eye_m = DVec3::new(3.0, 7.0, 0.0);
        rig.fill(p(0, 50, 50), p(60, 90, 54), "granite");
        let (muzzle_m, dir) = aim(&rig.world, &rig.materials, eye_m, Vec3::Z);
        assert!(muzzle_m.distance(eye_m) > 0.2);
        let hit = muzzle_m + dir;
        assert!(hit.distance(DVec3::new(3.0, 7.0, 5.0)) < 0.1, "{hit}");
        // Face against the wall: from the eye.
        let close_m = DVec3::new(3.0, 7.0, 4.9);
        let (muzzle_m, _) = aim(&rig.world, &rig.materials, close_m, Vec3::Z);
        assert_eq!(muzzle_m, close_m);
    }

    #[test]
    fn the_sparks_wait_for_the_tracer() {
        let mut rig = Rig::new();
        rig.fill(p(0, 50, 60), p(60, 90, 64), "granite");
        rig.tool.shoot(ScriptedShot {
            def_idx: rig.def(|d| d.kind == ProjectileKind::Emp),
            shooter: SCRIPTED_SHOOTER,
            muzzle_m: DVec3::new(3.0, 7.0, 0.0),
            dir: DVec3::Z,
        });
        for _ in 0..4 {
            rig.after_tick();
        }
        assert_eq!(rig.draw(0.5), [SfxKind::EmpFire]);
        assert_eq!(rig.tool.tracers().len(), 1, "in the air");
        let z_m = rig.tool.tracers[0].pos_m.z;
        assert!((1.5..3.0).contains(&z_m), "{z_m}");
        assert_eq!(rig.draw(3.0), [SfxKind::ImpactRock]);
        let (tracers, sparks) = (rig.tool.tracers().len(), rig.tool.spark_count());
        assert!(tracers == 0 && sparks > 0, "{tracers} {sparks}");
    }
}
