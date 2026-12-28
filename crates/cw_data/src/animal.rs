//! Animal species data (`assets/data/animals.ron`, M7b task A).
//!
//! A species is pure data: size, speeds, senses, metabolism, reproduction, diet and
//! stoichiometry. The animal simulation (`cw_sim_animals`) reads these properties and never
//! matches on a species name.

use crate::error::DataError;
use crate::registry::MaterialRegistry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Index of a species in the registry (file order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AnimalId(pub u16);

impl AnimalId {
    /// The index as `usize`.
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// What an animal eats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Diet {
    /// Eats plants only.
    Herbivore,
    /// Hunts other animals.
    Predator,
    /// Eats plants and hunts.
    Omnivore,
    /// Eats nothing (machines, see [`AnimalSpecies::mechanical`]).
    Nothing,
}

/// How a quadruped moves its legs (selects the footfall pattern of the smooth renderer).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GaitKind {
    /// Gallop-like: the front legs land one after the other, then the hind legs.
    Bound,
    /// Diagonal pairs (front left with hind right) move together.
    Trot,
    /// Hopping: both front legs and both hind legs move as pairs (rabbits).
    BoundHop,
}

/// Procedural anatomy and appearance of a quadruped, read by the smooth renderer's fauna
/// builder (`cw_render_smooth::fauna`). Lengths are metres; ratios are noted per field. Angles
/// are degrees. The defaults describe a generic mid-sized grazer so that species files without
/// an `anatomy` group stay valid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct QuadrupedAnatomy {
    /// Length of the trunk from the buttock to the point of the shoulder, m.
    pub body_length_m: f32,
    /// Height of the withers above the ground, m.
    pub shoulder_height_m: f32,
    /// Half width of the ribcage as a fraction of `body_length_m`.
    pub torso_radius_ratio: f32,
    /// Half depth of the chest as a fraction of `body_length_m` (the waist is shallower).
    pub chest_depth_ratio: f32,
    /// Length of the neck as a fraction of `body_length_m`.
    pub neck_length_ratio: f32,
    /// Angle of the neck above horizontal, degrees.
    pub neck_pitch_deg: f32,
    /// Length of the head including the muzzle as a fraction of `body_length_m`.
    pub head_length_ratio: f32,
    /// Radius of the muzzle tip as a fraction of the radius of the skull (smaller = pointier).
    pub snout_taper: f32,
    /// Length of an ear as a fraction of the head length.
    pub ear_length_ratio: f32,
    /// Width of an ear as a fraction of its length.
    pub ear_width_ratio: f32,
    /// Backward tilt of the ears from vertical, degrees.
    pub ear_pitch_deg: f32,
    /// Sideways splay of the ears from the vertical plane through the head, degrees.
    pub ear_spread_deg: f32,
    /// Length of the tail as a fraction of `body_length_m`.
    pub tail_length_ratio: f32,
    /// Radius of the tail root as a fraction of `body_length_m`.
    pub tail_radius_ratio: f32,
    /// Angle of the tail above horizontal in the standing pose (negative hangs down), degrees.
    pub tail_pitch_deg: f32,
    /// Length of the upper leg segment as a fraction of `shoulder_height_m`.
    pub leg_upper_ratio: f32,
    /// Length of the lower leg segment (incl. paw or hoof) as a fraction of `shoulder_height_m`.
    pub leg_lower_ratio: f32,
    /// Diameter of the cannon bone as a fraction of `shoulder_height_m`.
    pub leg_thickness_ratio: f32,
    /// Length of the hind legs relative to the front legs (above 1 raises the rump).
    pub hind_leg_scale: f32,
    /// Size of the antlers relative to the head (0 = the species has none). They are drawn on a
    /// deterministic subset of the adults.
    pub antler_scale: f32,
    /// Coat colour of the back and flanks, sRGB.
    pub coat_srgb: [u8; 3],
    /// Colour of the belly, chest, throat and inner legs, sRGB.
    pub belly_srgb: [u8; 3],
    /// Colour of the tail marking and the rump patch, sRGB.
    pub accent_srgb: [u8; 3],
    /// Colour of the muzzle, hooves or paws, ear tips and tail tip, sRGB.
    pub extremity_srgb: [u8; 3],
    /// Share of the tail that carries the accent colour, in `[0, 1]` (its underside always does).
    pub tail_accent: f32,
    /// Size of the accent patch around the tail root on the buttocks, in `[0, 1]` (0 = none).
    pub rump_patch: f32,
    /// Surface roughness of the coat, in `[0, 1]`.
    pub coat_roughness: f32,
    /// Footfall pattern.
    pub gait: GaitKind,
    /// Draw an armoured machine instead of an animal. Not part of the `anatomy` group: the
    /// registry copies [`AnimalSpecies::mechanical`] here for the renderer.
    #[serde(skip)]
    pub mechanical: bool,
    /// Colour of the glowing optics, sRGB. Not part of the `anatomy` group: the registry copies
    /// [`AnimalSpecies::emissive_eye_srgb`] here for the renderer.
    #[serde(skip)]
    pub emissive_eye_srgb: Option<(u8, u8, u8)>,
}

impl Default for QuadrupedAnatomy {
    fn default() -> Self {
        Self {
            body_length_m: 1.0,
            shoulder_height_m: 0.8,
            torso_radius_ratio: 0.12,
            chest_depth_ratio: 0.15,
            neck_length_ratio: 0.3,
            neck_pitch_deg: 40.0,
            head_length_ratio: 0.3,
            snout_taper: 0.45,
            ear_length_ratio: 0.4,
            ear_width_ratio: 0.45,
            ear_pitch_deg: 20.0,
            ear_spread_deg: 30.0,
            tail_length_ratio: 0.25,
            tail_radius_ratio: 0.04,
            tail_pitch_deg: -20.0,
            leg_upper_ratio: 0.4,
            leg_lower_ratio: 0.4,
            leg_thickness_ratio: 0.05,
            hind_leg_scale: 1.0,
            antler_scale: 0.0,
            coat_srgb: [128, 104, 80],
            belly_srgb: [196, 180, 156],
            accent_srgb: [226, 218, 200],
            extremity_srgb: [60, 48, 40],
            tail_accent: 0.0,
            rump_patch: 0.0,
            coat_roughness: 0.85,
            gait: GaitKind::Trot,
            mechanical: false,
            emissive_eye_srgb: None,
        }
    }
}

impl QuadrupedAnatomy {
    /// Checks every value (`n` names the species in the messages).
    pub fn validate(&self, n: &str) -> Result<(), String> {
        let a = self;
        let p = |what: &str, v: f32, hi: f32| positive_up_to(&format!("{n}.anatomy.{what}"), v, hi);
        let f = |what: &str, v: f32, lo: f32, hi: f32| {
            finite_in(&format!("{n}.anatomy.{what}"), v, lo, hi)
        };
        p("body_length_m", a.body_length_m, 10.0)?;
        p("shoulder_height_m", a.shoulder_height_m, 5.0)?;
        p("torso_radius_ratio", a.torso_radius_ratio, 1.0)?;
        p("chest_depth_ratio", a.chest_depth_ratio, 1.0)?;
        p("neck_length_ratio", a.neck_length_ratio, 2.0)?;
        f("neck_pitch_deg", a.neck_pitch_deg, -30.0, 90.0)?;
        p("head_length_ratio", a.head_length_ratio, 1.0)?;
        p("snout_taper", a.snout_taper, 1.0)?;
        p("ear_length_ratio", a.ear_length_ratio, 3.0)?;
        p("ear_width_ratio", a.ear_width_ratio, 2.0)?;
        f("ear_pitch_deg", a.ear_pitch_deg, -90.0, 90.0)?;
        f("ear_spread_deg", a.ear_spread_deg, 0.0, 90.0)?;
        p("tail_length_ratio", a.tail_length_ratio, 2.0)?;
        p("tail_radius_ratio", a.tail_radius_ratio, 0.5)?;
        f("tail_pitch_deg", a.tail_pitch_deg, -90.0, 90.0)?;
        p("leg_upper_ratio", a.leg_upper_ratio, 1.0)?;
        p("leg_lower_ratio", a.leg_lower_ratio, 1.0)?;
        let legs = a.leg_upper_ratio + a.leg_lower_ratio;
        if !(0.3..=1.2).contains(&legs) {
            return Err(format!(
                "{n}.anatomy: leg_upper_ratio + leg_lower_ratio must be within 0.3..=1.2, got {legs}"
            ));
        }
        p("leg_thickness_ratio", a.leg_thickness_ratio, 0.5)?;
        f("hind_leg_scale", a.hind_leg_scale, 0.5, 3.0)?;
        f("antler_scale", a.antler_scale, 0.0, 5.0)?;
        f("tail_accent", a.tail_accent, 0.0, 1.0)?;
        f("rump_patch", a.rump_patch, 0.0, 1.0)?;
        f("coat_roughness", a.coat_roughness, 0.0, 1.0)?;
        Ok(())
    }
}

/// The box a species is drawn as (task C of M7b): size and two colours.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimalBody {
    /// Length of the body box, m.
    pub length_m: f32,
    /// Width of the body box, m.
    pub width_m: f32,
    /// Height of the body box (ground to back), m.
    pub height_m: f32,
    /// Main colour, sRGB.
    pub body_color_srgb: [u8; 3],
    /// Accent colour (belly, ears, tail), sRGB.
    pub accent_color_srgb: [u8; 3],
}

fn default_max_health() -> f32 {
    100.0
}

/// One animal species, or one kind of autonomous machine ([`AnimalSpecies::mechanical`]). Values
/// follow the literature ranges quoted in `animals.ron`. The metabolism, reproduction, diet and
/// element fields may be left out for a machine only (they default to 0, which is out of range
/// for an animal).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimalSpecies {
    /// Stable snake_case key.
    pub name: String,
    /// Name shown to the player.
    pub display_name: String,
    /// What it eats.
    pub diet: Diet,
    /// Mass of a full-grown animal, kg.
    pub adult_mass_kg: f32,
    /// Mass at birth, kg.
    #[serde(default)]
    pub birth_mass_kg: f32,
    /// Age at which it dies of old age, game days.
    #[serde(default)]
    pub max_age_days: f32,
    /// Walking speed, m/s (physical).
    pub walk_speed_m_s: f32,
    /// Running speed, m/s (physical).
    pub run_speed_m_s: f32,
    /// Distance at which it notices food, prey and threats, m.
    pub vision_radius_m: f32,
    /// Distance of a predator at which it flees, m (0 for animals that never flee).
    pub flee_radius_m: f32,
    /// Basal metabolic rate, W (physical; the animal books it at game time).
    #[serde(default)]
    pub basal_metabolic_rate_w: f32,
    /// Fresh food (dry plant matter or meat) it needs per game day, kg.
    #[serde(default)]
    pub food_need_kg_per_day: f32,
    /// Water it needs per game day, litres.
    #[serde(default)]
    pub water_need_l_per_day: f32,
    /// Share of the eaten mass that becomes body (the rest is excreted), in (0, 1).
    #[serde(default)]
    pub assimilation_efficiency: f32,
    /// Share of the energy reserve above which it may reproduce, in (0, 1).
    #[serde(default)]
    pub repro_min_energy_frac: f32,
    /// Game days between litters.
    #[serde(default)]
    pub repro_cooldown_days: f32,
    /// Young per litter.
    #[serde(default)]
    pub litter_size: u8,
    /// Predators hunt species whose adult mass is at most this, kg (0 for herbivores).
    #[serde(default)]
    pub prey_max_mass_kg: f32,
    /// Carbon, mass fraction of the body.
    #[serde(default)]
    pub c_frac: f32,
    /// Nitrogen, mass fraction of the body.
    #[serde(default)]
    pub n_frac: f32,
    /// Phosphorus, mass fraction of the body.
    #[serde(default)]
    pub p_frac: f32,
    /// Potassium, mass fraction of the body.
    #[serde(default)]
    pub k_frac: f32,
    /// How it is drawn.
    pub body: AnimalBody,
    /// Procedural anatomy of the smooth renderer (the default is a generic grazer).
    #[serde(default)]
    pub anatomy: QuadrupedAnatomy,
    /// When fleeing, it runs for nearby shrub cover (understory spots) and hides there, where it
    /// notices threats only at a shorter range.
    #[serde(default)]
    pub seeks_shrub_cover: bool,
    /// When hungry, it walks to browseable shrubs and saplings and feeds at their edge.
    #[serde(default)]
    pub browses_shrubs: bool,
    /// A machine: it never starves, thirsts, ages, grazes, hunts or reproduces (it runs on its
    /// internal battery) and patrols around the place where it was put.
    #[serde(default)]
    pub mechanical: bool,
    /// It pursues and attacks the player within [`AnimalSpecies::detect_range_m`].
    #[serde(default)]
    pub hostile_to_player: bool,
    /// Damage it takes before it dies, in health points.
    #[serde(default = "default_max_health")]
    pub max_health: f32,
    /// How long an EMP hit disables it, s (0: immune).
    #[serde(default)]
    pub emp_stun_s: f32,
    /// Colour of the glowing optics, sRGB (`None`: ordinary dark eyes). Machines only.
    #[serde(default)]
    pub emissive_eye_srgb: Option<(u8, u8, u8)>,
    /// What a destroyed machine leaves behind: material names and masses in kg, together at most
    /// its own mass. Animals leave their body to the soil instead.
    #[serde(default)]
    pub salvage_drops: Vec<(String, f32)>,
    /// Distance at which a hostile unit notices the player, m.
    #[serde(default)]
    pub detect_range_m: f32,
    /// Distance at which a hostile unit stops and attacks, m.
    #[serde(default)]
    pub attack_range_m: f32,
    /// Damage of one attack, in health points.
    #[serde(default)]
    pub attack_damage: f32,
    /// Time between two attacks, s.
    #[serde(default)]
    pub attack_interval_s: f32,
    /// Radius around its post within which a machine patrols, m.
    #[serde(default)]
    pub patrol_radius_m: f32,
    /// How many of them guard each ruin near the start of a new world (machines only; 0: they
    /// appear only where a scene or the Lab spawns them).
    #[serde(default)]
    pub ruin_patrol_count: u8,
}

/// Contents of `animals.ron`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimalsFile {
    /// The species, in file order (their index is their [`AnimalId`]).
    pub species: Vec<AnimalSpecies>,
}

/// Errors loading the animal data.
#[derive(Debug, Error)]
pub enum AnimalsError {
    /// Reading or parsing the file failed.
    #[error(transparent)]
    Data(#[from] DataError),
    /// A value is out of its range.
    #[error("{} (animals): {message}", file.display())]
    Invalid {
        /// The file.
        file: PathBuf,
        /// What is wrong.
        message: String,
    },
}

fn finite_in(name: &str, v: f32, lo: f32, hi: f32) -> Result<(), String> {
    if v.is_finite() && v >= lo && v <= hi {
        Ok(())
    } else {
        Err(format!("{name} must be within {lo}..={hi}, got {v}"))
    }
}

fn positive_up_to(name: &str, v: f32, hi: f32) -> Result<(), String> {
    if v.is_finite() && v > 0.0 && v <= hi {
        Ok(())
    } else {
        Err(format!("{name} must be within (0, {hi}], got {v}"))
    }
}

impl AnimalSpecies {
    /// Element content in parts per million of the body mass, in the order C, N, P, K.
    pub fn element_ppm(&self) -> [u32; 4] {
        let ppm = |f: f32| (f64::from(f) * 1.0e6).round() as u32;
        [
            ppm(self.c_frac),
            ppm(self.n_frac),
            ppm(self.p_frac),
            ppm(self.k_frac),
        ]
    }

    /// Checks every value.
    pub fn validate(&self) -> Result<(), String> {
        let n = &self.name;
        if n.is_empty() || !n.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
            return Err(format!("species name `{n}` is not snake_case"));
        }
        if self.display_name.is_empty() {
            return Err(format!("{n}.display_name is empty"));
        }
        positive_up_to(&format!("{n}.adult_mass_kg"), self.adult_mass_kg, 1.0e4)?;
        positive_up_to(&format!("{n}.walk_speed_m_s"), self.walk_speed_m_s, 30.0)?;
        positive_up_to(&format!("{n}.run_speed_m_s"), self.run_speed_m_s, 40.0)?;
        if self.run_speed_m_s < self.walk_speed_m_s {
            return Err(format!(
                "{n}: run_speed_m_s must be at least walk_speed_m_s"
            ));
        }
        positive_up_to(&format!("{n}.vision_radius_m"), self.vision_radius_m, 500.0)?;
        finite_in(
            &format!("{n}.flee_radius_m"),
            self.flee_radius_m,
            0.0,
            500.0,
        )?;
        if self.mechanical {
            self.validate_machine()?;
        } else {
            self.validate_biology()?;
        }
        self.validate_combat()?;
        let b = &self.body;
        positive_up_to(&format!("{n}.body.length_m"), b.length_m, 10.0)?;
        positive_up_to(&format!("{n}.body.width_m"), b.width_m, 5.0)?;
        positive_up_to(&format!("{n}.body.height_m"), b.height_m, 5.0)?;
        self.anatomy.validate(n)?;
        Ok(())
    }

    /// Checks what only a living animal has: growth, metabolism, reproduction, diet, elements.
    fn validate_biology(&self) -> Result<(), String> {
        let n = &self.name;
        positive_up_to(&format!("{n}.birth_mass_kg"), self.birth_mass_kg, 1.0e3)?;
        if self.birth_mass_kg >= self.adult_mass_kg {
            return Err(format!("{n}: birth_mass_kg must be below adult_mass_kg"));
        }
        positive_up_to(&format!("{n}.max_age_days"), self.max_age_days, 1.0e5)?;
        positive_up_to(
            &format!("{n}.basal_metabolic_rate_w"),
            self.basal_metabolic_rate_w,
            1.0e4,
        )?;
        positive_up_to(
            &format!("{n}.food_need_kg_per_day"),
            self.food_need_kg_per_day,
            1.0e3,
        )?;
        positive_up_to(
            &format!("{n}.water_need_l_per_day"),
            self.water_need_l_per_day,
            1.0e3,
        )?;
        let a = self.assimilation_efficiency;
        if !(a.is_finite() && a > 0.0 && a < 1.0) {
            return Err(format!(
                "{n}.assimilation_efficiency must be within (0, 1), got {a}"
            ));
        }
        let r = self.repro_min_energy_frac;
        if !(r.is_finite() && r > 0.0 && r < 1.0) {
            return Err(format!(
                "{n}.repro_min_energy_frac must be within (0, 1), got {r}"
            ));
        }
        positive_up_to(
            &format!("{n}.repro_cooldown_days"),
            self.repro_cooldown_days,
            1.0e5,
        )?;
        if self.litter_size == 0 || self.litter_size > 32 {
            return Err(format!("{n}.litter_size must be within 1..=32"));
        }
        finite_in(
            &format!("{n}.prey_max_mass_kg"),
            self.prey_max_mass_kg,
            0.0,
            1.0e4,
        )?;
        match self.diet {
            Diet::Herbivore if self.prey_max_mass_kg != 0.0 => {
                return Err(format!("{n}: a herbivore has prey_max_mass_kg 0"));
            }
            Diet::Predator | Diet::Omnivore if self.prey_max_mass_kg <= 0.0 => {
                return Err(format!("{n}: a hunter needs prey_max_mass_kg > 0"));
            }
            Diet::Nothing => return Err(format!("{n}: only a machine eats nothing")),
            _ => {}
        }
        let fracs = [self.c_frac, self.n_frac, self.p_frac, self.k_frac];
        for (what, v) in ["c_frac", "n_frac", "p_frac", "k_frac"].iter().zip(fracs) {
            positive_up_to(&format!("{n}.{what}"), v, 1.0)?;
        }
        if fracs.iter().sum::<f32>() > 1.0 {
            return Err(format!("{n}: c, n, p and k fractions sum above 1"));
        }
        if self.emissive_eye_srgb.is_some() || !self.salvage_drops.is_empty() {
            return Err(format!(
                "{n}: only a machine has emissive_eye_srgb and salvage_drops"
            ));
        }
        if self.ruin_patrol_count > 0 {
            return Err(format!("{n}: only a machine has ruin_patrol_count"));
        }
        Ok(())
    }

    /// Checks what only a machine has. It holds none of the tracked elements, so its scrap must
    /// fit in its own mass.
    fn validate_machine(&self) -> Result<(), String> {
        let n = &self.name;
        if self.diet != Diet::Nothing || self.prey_max_mass_kg != 0.0 {
            return Err(format!(
                "{n}: a machine has diet Nothing and prey_max_mass_kg 0"
            ));
        }
        if self.element_ppm() != [0; 4] {
            return Err(format!("{n}: a machine has no c, n, p and k fractions"));
        }
        positive_up_to(&format!("{n}.patrol_radius_m"), self.patrol_radius_m, 500.0)?;
        for (material, kg) in &self.salvage_drops {
            positive_up_to(&format!("{n}.salvage_drops.{material}"), *kg, 1.0e4)?;
        }
        let scrap_kg: f32 = self.salvage_drops.iter().map(|d| d.1).sum();
        if scrap_kg > self.adult_mass_kg {
            return Err(format!(
                "{n}: salvage_drops weigh {scrap_kg} kg, more than adult_mass_kg"
            ));
        }
        Ok(())
    }

    /// Checks health, EMP stun and the attack of a hostile unit.
    fn validate_combat(&self) -> Result<(), String> {
        let n = &self.name;
        positive_up_to(&format!("{n}.max_health"), self.max_health, 1.0e6)?;
        finite_in(&format!("{n}.emp_stun_s"), self.emp_stun_s, 0.0, 600.0)?;
        if !self.hostile_to_player {
            return Ok(());
        }
        positive_up_to(&format!("{n}.detect_range_m"), self.detect_range_m, 500.0)?;
        positive_up_to(
            &format!("{n}.attack_range_m"),
            self.attack_range_m,
            self.detect_range_m,
        )?;
        positive_up_to(&format!("{n}.attack_damage"), self.attack_damage, 1.0e6)?;
        positive_up_to(
            &format!("{n}.attack_interval_s"),
            self.attack_interval_s,
            600.0,
        )
    }
}

/// The animal species, validated.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimalRegistry {
    species: Vec<AnimalSpecies>,
    by_name: BTreeMap<String, AnimalId>,
}

impl AnimalRegistry {
    /// Validates `file` and builds the registry.
    pub fn from_file_data(mut file: AnimalsFile) -> Result<Self, String> {
        if file.species.is_empty() {
            return Err("no species defined".to_owned());
        }
        if file.species.len() > usize::from(u16::MAX) {
            return Err("too many species".to_owned());
        }
        let mut by_name = BTreeMap::new();
        for (i, s) in file.species.iter().enumerate() {
            s.validate()?;
            if by_name.insert(s.name.clone(), AnimalId(i as u16)).is_some() {
                return Err(format!("species `{}` is defined twice", s.name));
            }
        }
        for s in &mut file.species {
            s.anatomy.mechanical = s.mechanical;
            s.anatomy.emissive_eye_srgb = s.emissive_eye_srgb;
        }
        Ok(Self {
            species: file.species,
            by_name,
        })
    }

    /// Checks that `materials` has every material the machines drop as salvage.
    pub fn validate_salvage(&self, materials: &MaterialRegistry) -> Result<(), String> {
        for s in &self.species {
            for (material, _) in &s.salvage_drops {
                if materials.id_of(material).is_none() {
                    return Err(format!(
                        "{}.salvage_drops: unknown material `{material}`",
                        s.name
                    ));
                }
            }
        }
        Ok(())
    }

    /// Parses and validates RON text (`origin` only names the file in errors).
    pub fn parse(text: &str, origin: &Path) -> Result<Self, AnimalsError> {
        let file: AnimalsFile = ron::from_str(text).map_err(|source| DataError::Parse {
            path: origin.to_path_buf(),
            source: Box::new(source),
        })?;
        Self::from_file_data(file).map_err(|message| AnimalsError::Invalid {
            file: origin.to_path_buf(),
            message,
        })
    }

    /// Loads and validates an animals file.
    pub fn load_file(path: &Path) -> Result<Self, AnimalsError> {
        let text = std::fs::read_to_string(path).map_err(|source| DataError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse(&text, path)
    }

    /// Path of `assets/data/animals.ron`, or of the file the active data pack has in its place.
    pub fn bundled_path() -> PathBuf {
        crate::data_path("animals.ron")
    }

    /// Loads `assets/data/animals.ron`, or the file the active [data pack](crate::pack) has in its place.
    pub fn load_bundled() -> Result<Self, AnimalsError> {
        Self::load_file(&Self::bundled_path())
    }

    /// Number of species.
    pub fn len(&self) -> usize {
        self.species.len()
    }

    /// Whether there are no species (never true for a loaded registry).
    pub fn is_empty(&self) -> bool {
        self.species.is_empty()
    }

    /// The species with this id.
    pub fn get(&self, id: AnimalId) -> Option<&AnimalSpecies> {
        self.species.get(id.index())
    }

    /// Id of the species called `name`.
    pub fn id_of(&self, name: &str) -> Option<AnimalId> {
        self.by_name.get(name).copied()
    }

    /// The species in id order.
    pub fn species(&self) -> &[AnimalSpecies] {
        &self.species
    }

    /// Iterates `(id, species)` in id order.
    pub fn iter(&self) -> impl Iterator<Item = (AnimalId, &AnimalSpecies)> {
        self.species
            .iter()
            .enumerate()
            .map(|(i, s)| (AnimalId(i as u16), s))
    }
}
