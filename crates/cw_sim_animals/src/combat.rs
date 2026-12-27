//! Fighting: health, EMP stuns, hit volumes, hostile units that pursue the player, and the scrap
//! of destroyed machines.
//!
//! The app hands over the player's position and the damage of its projectiles through
//! [`crate::AnimalsHandle`] and takes [`HostileAttack`]s and [`SalvageEvent`]s back. Everything
//! is applied at a tick, in the order it was sent, so equal inputs give equal results.

use crate::agent::{Animal, AnimalId, AnimalSpeciesId, BehaviorState, DeathCause, SpeciesInfo};
use crate::handle::lock;
use crate::step::{Env, wrap_pi, xz};
use crate::subsystem::Animals;
use cw_core::ids::MaterialId;
use cw_data::MaterialRegistry;
use glam::DVec3;

/// Most attacks kept for a reader that does not take them; the oldest are dropped first (an
/// attack nobody looked at for that long has missed).
pub(crate) const MAX_PENDING_ATTACKS: usize = 256;

/// The volume a projectile can hit: an upright cylinder around the body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hitbox {
    /// Who it is.
    pub id: AnimalId,
    /// Middle of the body, m.
    pub center_m: DVec3,
    /// Horizontal radius (half the mean of body length and width), m.
    pub radius_m: f64,
    /// Half of the body height, m.
    pub half_height_m: f64,
    /// Whether it is a machine (sparks rather than blood, sensitive to EMP).
    pub mechanical: bool,
}

/// The fighting state of one living agent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CombatView {
    /// Where it can be hit.
    pub hitbox: Hitbox,
    /// Health points left.
    pub health: f32,
    /// Health points of an undamaged one.
    pub max_health: f32,
    /// Seconds until it recovers from an EMP hit (0: not stunned).
    pub stun_remaining_s: f32,
}

/// A hostile unit struck at the player this tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HostileAttack {
    /// The tick.
    pub tick: u64,
    /// Who attacked.
    pub attacker: AnimalId,
    /// Its species.
    pub species: AnimalSpeciesId,
    /// Where it stood, m.
    pub pos_m: DVec3,
    /// Where the player was, m.
    pub target_m: DVec3,
    /// Damage in health points.
    pub damage: f32,
}

/// What a destroyed machine left behind.
#[derive(Clone, Debug, PartialEq)]
pub struct SalvageEvent {
    /// Who was destroyed.
    pub id: AnimalId,
    /// Its species.
    pub species: AnimalSpeciesId,
    /// Where it stood, m.
    pub pos_m: DVec3,
    /// Materials and masses in kg, in the order of the species data.
    pub drops: Vec<(MaterialId, f32)>,
}

/// Counts `left_s` down by a tick, landing exactly on 0 (repeated subtraction leaves a rounding
/// error that would cost one more tick).
pub(crate) fn count_down(left_s: f32, dt_s: f64) -> f32 {
    let left = f64::from(left_s) - dt_s;
    if left < 0.5 * dt_s { 0.0 } else { left as f32 }
}

/// The hit volume and fighting state of `a`.
pub(crate) fn combat_view(a: &Animal, info: &SpeciesInfo) -> CombatView {
    let spec = &info.spec;
    // Bodies grow with the cube root of their mass, as they are drawn.
    let scale = (a.mass_kg(info) / f64::from(spec.adult_mass_kg))
        .cbrt()
        .clamp(0.1, 1.0);
    let half_height_m = 0.5 * f64::from(spec.body.height_m) * scale;
    CombatView {
        hitbox: Hitbox {
            id: a.id,
            center_m: a.pos_m + DVec3::Y * half_height_m,
            radius_m: 0.25 * f64::from(spec.body.length_m + spec.body.width_m) * scale,
            half_height_m,
            mechanical: spec.mechanical,
        },
        health: a.health,
        max_health: spec.max_health,
        stun_remaining_s: a.stun_remaining_s,
    }
}

impl Animals {
    /// Hits agent `id`: an EMP hit stuns the species that are sensitive to it, and without
    /// health left the agent dies. An animal's body goes to the soil; a machine holds no tracked
    /// elements and leaves its scrap as a [`SalvageEvent`].
    pub(crate) fn damage(
        &mut self,
        id: AnimalId,
        damage: f32,
        is_emp: bool,
        materials: &MaterialRegistry,
    ) {
        let Some(i) = self.index_of(id).filter(|&i| self.agents[i].died.is_none()) else {
            return;
        };
        let spec = &self.species[self.agents[i].species.index()].spec;
        let a = &mut self.agents[i];
        if is_emp {
            a.stun_remaining_s = a.stun_remaining_s.max(spec.emp_stun_s);
        }
        // Neither NaN nor a negative number heals.
        if damage > 0.0 {
            a.health -= damage;
        }
        if a.health > 0.0 {
            return;
        }
        if !spec.salvage_drops.is_empty() {
            let mut drops = Vec::with_capacity(spec.salvage_drops.len());
            for (name, kg) in &spec.salvage_drops {
                match materials.id_of(name) {
                    Some(material) => drops.push((material, *kg)),
                    None => {
                        self.unknown_salvage.insert(name.clone());
                    }
                }
            }
            lock(&self.shared).salvage.push(SalvageEvent {
                id,
                species: a.species,
                pos_m: a.pos_m,
                drops,
            });
        }
        self.remove_body(i, DeathCause::Destroyed, false);
    }

    /// The player's position, if agent `i` is hostile and notices them.
    pub(crate) fn quarry(&self, i: usize, env: &Env<'_>) -> Option<DVec3> {
        let a = &self.agents[i];
        let spec = &self.species[a.species.index()].spec;
        env.player_m.filter(|p| {
            spec.hostile_to_player && p.distance(a.pos_m) <= f64::from(spec.detect_range_m)
        })
    }

    /// Hostile unit `i` runs at the player and strikes, once per attack interval, from its
    /// attack range.
    pub(crate) fn pursue(&mut self, i: usize, env: &Env<'_>, player_m: DVec3) {
        let spec = &self.species[self.agents[i].species.index()].spec;
        let (run, range, damage, interval) = (
            f64::from(spec.run_speed_m_s),
            f64::from(spec.attack_range_m),
            spec.attack_damage,
            spec.attack_interval_s,
        );
        let a = &mut self.agents[i];
        a.state = BehaviorState::Hunt;
        a.target = None;
        a.goal_m = None;
        a.chase_s = 0.0;
        let to = xz(player_m) - xz(a.pos_m);
        if player_m.distance(a.pos_m) > range {
            // Up to the edge of the range, not into the player; closer to one who stands higher.
            let up = player_m.y - a.pos_m.y;
            let stop_m = 0.9 * (range * range - up * up).max(0.0).sqrt();
            let speed = run.min((to.length() - stop_m).max(0.0) / env.dt_s);
            self.walk(i, env, Some(xz(player_m)), speed);
            return;
        }
        if to.length() > 1.0e-6 {
            let turn = f64::from(self.cfg.turn_rate_rad_s) * env.dt_s;
            let diff = wrap_pi(to.x.atan2(to.y) - f64::from(a.yaw_rad));
            a.yaw_rad = wrap_pi(f64::from(a.yaw_rad) + diff.clamp(-turn, turn)) as f32;
        }
        if a.attack_cooldown_s > 0.0 {
            return;
        }
        a.attack_cooldown_s = interval;
        let attack = HostileAttack {
            tick: env.tick,
            attacker: a.id,
            species: a.species,
            pos_m: a.pos_m,
            target_m: player_m,
            damage,
        };
        let mut shared = lock(&self.shared);
        if shared.attacks.len() >= MAX_PENDING_ATTACKS {
            shared.attacks.remove(0);
        }
        shared.attacks.push(attack);
    }

    /// The hit volumes of the living agents, sorted by id.
    pub fn hitboxes(&self) -> Vec<Hitbox> {
        self.agents
            .iter()
            .map(|a| combat_view(a, &self.species[a.species.index()]).hitbox)
            .collect()
    }
}
