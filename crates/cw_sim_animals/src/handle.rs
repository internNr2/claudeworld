//! The thread-safe handle of the animals: a snapshot for the renderer and the Lab, and the
//! commands the Lab, the demos and the player's weapons send.

use crate::agent::{AnimalId, AnimalSpeciesId, BehaviorState};
use crate::combat::{CombatView, Hitbox, HostileAttack, SalvageEvent};
use crate::ledger::{AnimalLedger, AnimalStats, ELEMENTS};
use crate::save::AnimalsSave;
use crate::understory::UnderstorySpot;
use cw_data::AnimalRegistry;
use glam::DVec3;
use std::sync::{Arc, Mutex, MutexGuard};

/// What the renderer needs to draw one animal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimalView {
    /// Identity.
    pub id: AnimalId,
    /// Species.
    pub species: AnimalSpeciesId,
    /// Position of the feet, m.
    pub pos_m: DVec3,
    /// Heading about +Y: it faces `(sin yaw, 0, cos yaw)`.
    pub yaw_rad: f32,
    /// Phase of the walking cycle, 0 to 2 pi.
    pub walk_phase: f32,
    /// What it is doing.
    pub state: BehaviorState,
    /// Body mass, kg.
    pub mass_kg: f32,
    /// Energy reserve, 0 to 1.
    pub energy_frac: f32,
    /// Carbon, nitrogen, phosphorus and potassium of the body, micrograms.
    pub elements_ug: [u64; ELEMENTS],
}

/// What the player took when harvesting an animal: its state at the last published tick. The
/// ledger books the exact stock of the body at the tick that applies the harvest, which can
/// differ by that tick's metabolism (a few micrograms of carbon).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HarvestedAnimal {
    /// Identity.
    pub id: AnimalId,
    /// Species.
    pub species: AnimalSpeciesId,
    /// Where it was, m.
    pub pos_m: DVec3,
    /// Body mass, kg.
    pub mass_kg: f32,
    /// Carbon, nitrogen, phosphorus and potassium of the body, micrograms.
    pub elements_ug: [u64; ELEMENTS],
}

/// Animals of one species.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeciesCount {
    /// Stable name.
    pub name: String,
    /// Name shown to the player.
    pub display_name: String,
    /// Living animals.
    pub count: u32,
    /// Their mass together, kg.
    pub biomass_kg: f64,
}

/// What the animals published at the end of the last tick.
#[derive(Clone, Debug, Default)]
pub struct AnimalsSnapshot {
    /// The tick.
    pub tick: u64,
    /// Game days the animals have lived through.
    pub game_days: f64,
    /// Every living animal, sorted by id.
    pub animals: Vec<AnimalView>,
    /// Hit volume, health and stun of every living animal, in the order of `animals`.
    pub combat: Vec<CombatView>,
    /// Counts per species, in the order of the data.
    pub species: Vec<SpeciesCount>,
    /// The element books.
    pub ledger: AnimalLedger,
    /// Elements held by the living animals, micrograms.
    pub living_ug: [u128; ELEMENTS],
    /// Whether the books match the animals exactly.
    pub ledger_ok: bool,
    /// Counters.
    pub stats: AnimalStats,
}

/// What happens to the elements of an animal that is removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CullMode {
    /// The body goes to the soil.
    Soil,
    /// The player takes it out of the world (booked as harvested).
    Harvest,
}

/// A request for the next tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Command {
    Spawn {
        species: AnimalSpeciesId,
        pos_m: DVec3,
        age_days: f64,
    },
    CullSpecies(AnimalSpeciesId, CullMode),
    Cull(AnimalId, CullMode),
    /// A full-grown individual.
    SpawnAdult(AnimalSpeciesId, DVec3),
    Damage {
        id: AnimalId,
        damage: f32,
        is_emp: bool,
    },
}

#[derive(Default)]
pub(crate) struct Shared {
    pub snapshot: Arc<AnimalsSnapshot>,
    pub commands: Vec<Command>,
    pub new_registry: Option<Arc<AnimalRegistry>>,
    pub reload_result: Option<Result<(), String>>,
    pub new_understory: Option<Vec<UnderstorySpot>>,
    pub save_wanted: bool,
    pub save: Option<AnimalsSave>,
    /// Names of the species, by index (they never change while the simulation runs).
    pub species_names: Vec<String>,
    pub player_m: Option<DVec3>,
    pub attacks: Vec<HostileAttack>,
    pub salvage: Vec<SalvageEvent>,
}

pub(crate) fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Thread-safe handle to the animals. Cheap to clone.
#[derive(Clone)]
pub struct AnimalsHandle {
    shared: Arc<Mutex<Shared>>,
}

impl AnimalsHandle {
    pub(crate) fn new(shared: Arc<Mutex<Shared>>) -> Self {
        Self { shared }
    }

    /// The state after the last tick.
    pub fn snapshot(&self) -> Arc<AnimalsSnapshot> {
        Arc::clone(&lock(&self.shared).snapshot)
    }

    /// Spawns an animal of `age_days` at the next tick, on the ground below or above `pos_m`.
    /// Its elements are booked as spawned.
    pub fn spawn(&self, species: AnimalSpeciesId, pos_m: DVec3, age_days: f64) {
        lock(&self.shared).commands.push(Command::Spawn {
            species,
            pos_m,
            age_days,
        });
    }

    /// Spawns a full-grown individual of the species called `species_name` at the next tick, on
    /// the ground below or above `pos_m`. Returns its species, or `None` (and spawns nothing) if
    /// the data has no such species.
    pub fn spawn_species(&self, species_name: &str, pos_m: DVec3) -> Option<AnimalSpeciesId> {
        let mut shared = lock(&self.shared);
        let i = shared
            .species_names
            .iter()
            .position(|n| n == species_name)?;
        let species = AnimalSpeciesId(u16::try_from(i).ok()?);
        shared.commands.push(Command::SpawnAdult(species, pos_m));
        Some(species)
    }

    /// Tells the hostile units where the player is, from the next tick until the next call
    /// (`None`: nobody to attack).
    pub fn set_player(&self, pos_m: Option<DVec3>) {
        lock(&self.shared).player_m = pos_m.filter(|p| p.is_finite());
    }

    /// The hit volumes of the living agents after the last tick, sorted by id.
    pub fn hitboxes(&self) -> Vec<Hitbox> {
        self.snapshot().combat.iter().map(|c| c.hitbox).collect()
    }

    /// Hits agent `id` at the next tick: takes `damage` health points and, if `is_emp`, stuns it
    /// for its species' `emp_stun_s`. Without health left it dies; a machine then leaves a
    /// [`SalvageEvent`]. Hits on an agent that is gone do nothing.
    pub fn apply_damage(&self, id: AnimalId, damage: f32, is_emp: bool) {
        lock(&self.shared)
            .commands
            .push(Command::Damage { id, damage, is_emp });
    }

    /// The attacks on the player since the last call, oldest first (only the newest 256 are kept).
    pub fn take_attacks(&self) -> Vec<HostileAttack> {
        std::mem::take(&mut lock(&self.shared).attacks)
    }

    /// The scrap of the machines destroyed since the last call, oldest first. It is not part of a
    /// save: take it before saving.
    pub fn take_salvage(&self) -> Vec<SalvageEvent> {
        std::mem::take(&mut lock(&self.shared).salvage)
    }

    /// Removes every animal of `species` at the next tick.
    pub fn cull_species(&self, species: AnimalSpeciesId, mode: CullMode) {
        lock(&self.shared)
            .commands
            .push(Command::CullSpecies(species, mode));
    }

    /// Removes one animal at the next tick.
    pub fn cull(&self, id: AnimalId, mode: CullMode) {
        lock(&self.shared).commands.push(Command::Cull(id, mode));
    }

    /// Harvests animal `id`: it is removed at the next tick and its whole body is booked as
    /// `harvested_out_ug` (nothing goes to the soil). Returns what it held at the last tick, or
    /// `None` if it is not alive in the snapshot, is a machine (destroy it for its salvage) or a
    /// harvest of it is already queued.
    pub fn harvest_id(&self, id: AnimalId) -> Option<HarvestedAnimal> {
        let mut shared = lock(&self.shared);
        let queued = shared
            .commands
            .iter()
            .any(|c| matches!(c, Command::Cull(i, CullMode::Harvest) if *i == id));
        if queued {
            return None;
        }
        let v = shared
            .snapshot
            .animals
            .binary_search_by_key(&id, |a| a.id)
            .ok()
            .filter(|&i| !shared.snapshot.combat[i].hitbox.mechanical)
            .map(|i| shared.snapshot.animals[i])?;
        shared.commands.push(Command::Cull(id, CullMode::Harvest));
        Some(HarvestedAnimal {
            id: v.id,
            species: v.species,
            pos_m: v.pos_m,
            mass_kg: v.mass_kg,
            elements_ug: v.elements_ug,
        })
    }

    /// Harvests the animal whose feet are nearest to `pos_m` within `radius_m` (ties go to the
    /// lowest id), see [`AnimalsHandle::harvest_id`].
    pub fn harvest_near(&self, pos_m: DVec3, radius_m: f64) -> Option<HarvestedAnimal> {
        let id = {
            let shared = lock(&self.shared);
            shared
                .snapshot
                .animals
                .iter()
                .map(|a| (a.pos_m.distance(pos_m), a.id))
                .filter(|&(d, _)| d <= radius_m)
                .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                .map(|(_, id)| id)?
        };
        self.harvest_id(id)
    }

    /// Replaces the shrubs and saplings the animals hide in and browse at, from the next tick
    /// (the newest list wins if several arrive between two ticks).
    pub fn set_understory(&self, spots: Vec<UnderstorySpot>) {
        lock(&self.shared).new_understory = Some(spots);
    }

    /// Asks for the state of the animals at the end of the next tick; it comes back through
    /// [`AnimalsHandle::take_save`]. Ask the plants between the same two ticks: then the two
    /// saves belong together, with what is on its way from the one to the other in this one.
    pub fn request_save(&self) {
        lock(&self.shared).save_wanted = true;
    }

    /// The state asked for with [`AnimalsHandle::request_save`], once the tick has run.
    pub fn take_save(&self) -> Option<AnimalsSave> {
        lock(&self.shared).save.take()
    }

    /// Hands the animals reloaded species data; the subsystem applies it at its next tick if the
    /// species are the same, in the same order (the world stores species by index).
    pub fn reload(&self, registry: Arc<AnimalRegistry>) {
        lock(&self.shared).new_registry = Some(registry);
    }

    /// The result of the last reload, once the subsystem has applied it (taken: `None` after).
    pub fn take_reload_result(&self) -> Option<Result<(), String>> {
        lock(&self.shared).reload_result.take()
    }
}
