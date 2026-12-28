//! Build Mode (`Y`, R18 stage 2): walls, slabs, stairs and roofs of `building_pieces.ron`, snapped
//! to a grid at the crosshair, shown as a translucent ghost and stamped with one click. The rules
//! (snapping, mass, refusals) are `cw_game`'s; this is the keys, the ghost and the strip.

use crate::audio::Cue;
use crate::camera::FlyCamera;
use crate::machine_ops::Hands;
use cw_audio::SfxKind;
use cw_core::consts::VOXEL_SIZE_M;
use cw_core::coords::VoxelPos;
use cw_core::glam::{DVec3, IVec3};
use cw_core::ids::MaterialId;
use cw_data::{BuildingPieceDef, BuildingPieceRegistry, QUARTER_TURNS, piece_voxels};
use cw_game::{
    Aim, BodyBox, MG_PER_KG, PiecePose, StampBlock, StampEnv, can_pay, pick_support, plan_stamp,
    snap_piece, stamp_piece,
};
use cw_render_smooth::PieceGhost;
use cw_sim::SimEvent;
use cw_voxel::{UnloadedPolicy, VoxelWorld};
use winit::keyboard::KeyCode;

/// Opens and closes Build Mode; with Shift takes the next piece while it is open.
pub const BUILD_MODE_KEY: KeyCode = KeyCode::KeyY;
/// Turns the piece while Build Mode is open.
pub const ROTATE_KEY: KeyCode = KeyCode::KeyR;
/// How far away a piece is stamped, m: on foot, and with a free camera.
const WALK_REACH_M: f32 = 8.0;
const FLY_REACH_M: f32 = 40.0;
/// Colours of the ghost (sRGB): it can be stamped, or not.
const READY_SRGB: [u8; 3] = [70, 255, 200];
const REFUSED_SRGB: [u8; 3] = [255, 70, 50];

/// The piece at the crosshair in the last frame that had the world.
#[derive(Clone, Debug, Default, PartialEq)]
struct Preview {
    pose: Option<PiecePose>,
    /// Name of the material and mass of the piece, kg.
    price: Option<(String, f64)>,
    /// Why it cannot be stamped.
    refused: Option<String>,
}

/// What a demo holds in place of the crosshair's choice.
#[derive(Clone, Copy, Debug)]
struct Held {
    pose: PiecePose,
    material: MaterialId,
}

/// The building tool of the app.
pub struct BuildMode {
    pieces: BuildingPieceRegistry,
    active: bool,
    picked: usize,
    rot_quarter_turns: u8,
    /// Turns of the mouse wheel that are not a whole notch yet.
    wheel: f64,
    stamp_requested: bool,
    held: Option<Held>,
    preview: Preview,
    ghost: Option<PieceGhost>,
    /// What there is to hear, until the app plays it.
    pub cues: Vec<Cue>,
}

impl BuildMode {
    /// The tool, closed.
    pub fn new(pieces: BuildingPieceRegistry) -> Self {
        Self {
            pieces,
            active: false,
            picked: 0,
            rot_quarter_turns: 0,
            wheel: 0.0,
            stamp_requested: false,
            held: None,
            preview: Preview::default(),
            ghost: None,
            cues: Vec::new(),
        }
    }

    /// Build Mode is open: it has the right mouse button, the wheel, `R` and the brackets.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Opens or closes it.
    pub fn toggle(&mut self) {
        if !self.close() {
            self.active = true;
        }
    }

    /// Closes it; returns whether it was open.
    pub fn close(&mut self) -> bool {
        self.held = None;
        self.ghost = None;
        self.preview = Preview::default();
        self.stamp_requested = false;
        self.wheel = 0.0;
        std::mem::take(&mut self.active)
    }

    /// Takes the piece `steps` further on in the list (which wraps around).
    pub fn cycle(&mut self, steps: i32) {
        if steps == 0 {
            return;
        }
        self.held = None;
        let n = self.pieces.len().max(1) as i32;
        self.picked = (self.picked as i32 + steps).rem_euclid(n) as usize;
    }

    /// Turns of the mouse wheel: one piece per notch.
    pub fn scroll(&mut self, notches: f64) {
        self.wheel += notches;
        let whole = self.wheel.trunc();
        self.wheel -= whole;
        self.cycle(-(whole as i32));
    }

    /// Turns the piece by 90 degrees.
    pub fn rotate(&mut self) {
        self.held = None;
        self.rot_quarter_turns = (self.rot_quarter_turns + 1) % QUARTER_TURNS;
    }

    /// Stamps the piece as soon as the world is at hand.
    pub fn request_stamp(&mut self) {
        self.stamp_requested = true;
    }

    /// The pieces.
    pub fn pieces(&self) -> &BuildingPieceRegistry {
        &self.pieces
    }

    /// Opens Build Mode with the piece called `name` held at `pose` wherever the camera looks,
    /// until it is stamped, turned or changed.
    pub fn hold(&mut self, name: &str, pose: PiecePose, material: MaterialId) {
        if let Some(i) = self.pieces.index_of(name) {
            self.active = true;
            self.picked = i;
            self.rot_quarter_turns = pose.rot_quarter_turns;
            self.held = Some(Held { pose, material });
        }
    }

    /// One frame with the loaded `world`: looks where the piece would stand and stamps it if that
    /// was asked for. `body` is the walking player's. Returns the event for the simulations.
    pub fn frame(
        &mut self,
        world: &mut VoxelWorld,
        camera: &FlyCamera,
        hands: &mut Hands<'_>,
        body: Option<BodyBox>,
        unloaded: UnloadedPolicy,
    ) -> Option<SimEvent> {
        if !self.active {
            return None;
        }
        let stamp = std::mem::take(&mut self.stamp_requested);
        let registry = hands.registry;
        let def = self.pieces.get(self.picked)?;
        let material = self.held.map(|h| h.material).or(hands.selected);
        let aim = Aim {
            eye_m: camera.position_m,
            forward: camera.forward(),
        };
        let reach_m = if body.is_some() {
            WALK_REACH_M
        } else {
            FLY_REACH_M
        };
        let pose = self.held.map(|h| h.pose).or_else(|| {
            let hit = pick_support(world, registry, &aim, reach_m, unloaded)?;
            snap_piece(world, registry, def, self.rot_quarter_turns, &aim, &hit)
        });
        let Some(pose) = pose else {
            self.preview = Preview {
                refused: Some("aim at the ground or a building".into()),
                ..Preview::default()
            };
            self.ghost = None;
            return None;
        };
        let displace = |w: &VoxelWorld, cells: &[VoxelPos]| {
            cw_sim_structural::displace_liquid(w, registry, cells)
        };
        let env = StampEnv {
            registry,
            displace: Some(&displace),
            body,
        };
        let mut event = None;
        if stamp {
            let payer = (!hands.free).then_some(&mut *hands.inventory);
            if let Ok((plan, done)) = stamp_piece(world, &env, def, pose, material, payer) {
                tracing::info!(
                    piece = def.name,
                    at = ?pose.anchor.0,
                    voxels = plan.fill.len(),
                    mass_kg = plan.need_mg as f64 / MG_PER_KG,
                    "piece stamped"
                );
                let half = 0.5 * f64::from(def.slot_voxels());
                let middle = pose.anchor.0.as_dvec3() + DVec3::new(half, 0.0, half);
                let at_m = middle * f64::from(VOXEL_SIZE_M);
                self.cues.push(Cue::at(SfxKind::PiecePlace, at_m));
                self.held = None;
                event = Some(done);
            }
        }
        let plan = plan_stamp(world, &env, def, pose, material);
        let name = |id| registry.get(id).map(|m| m.display_name.clone());
        let named = material.and_then(|id| Some((id, name(id)?)));
        let paid = match (&plan, material) {
            (Ok(plan), Some(id)) if !hands.free => can_pay(plan, id, hands.inventory),
            (Ok(_), _) => Ok(()),
            (Err(block), _) => Err(*block),
        };
        self.preview = Preview {
            pose: Some(pose),
            price: (named.as_ref())
                .zip(plan.as_ref().ok())
                .map(|((_, name), plan)| (name.clone(), plan.need_mg as f64 / MG_PER_KG)),
            refused: paid
                .err()
                .map(|block| refusal(block, named.as_ref().map_or("material", |n| n.1.as_str()))),
        };
        self.ghost = Some(ghost(def, pose, self.preview.refused.is_none()));
        event
    }

    /// The ghost to draw.
    pub fn ghost(&self) -> Option<PieceGhost> {
        self.ghost.clone()
    }

    /// Draws the strip at the bottom of the screen, above the hands of a `walking` player.
    pub fn hud(&self, ctx: &egui::Context, walking: bool) {
        let Some(def) = self.pieces.get(self.picked).filter(|_| self.active) else {
            return;
        };
        cw_ui::build_strip(
            ctx,
            &cw_ui::BuildStripData {
                piece: &def.display_name,
                price: (self.preview.price.as_ref()).map(|(name, kg)| (name.as_str(), *kg)),
                refused: self.preview.refused.as_deref(),
                above_hands: walking,
            },
        );
    }
}

/// The voxels of the piece from the corner of its box.
fn ghost(def: &BuildingPieceDef, pose: PiecePose, ready: bool) -> PieceGhost {
    let voxels = piece_voxels(def, pose.rot_quarter_turns);
    let lo = (voxels.iter())
        .map(|&v| IVec3::from_array(v))
        .reduce(IVec3::min)
        .unwrap_or_default();
    PieceGhost {
        min_m: (pose.anchor.0 + lo).as_dvec3() * f64::from(VOXEL_SIZE_M),
        cells: (voxels.iter())
            .map(|&v| (IVec3::from_array(v) - lo).to_array().map(|c| c as u8))
            .collect(),
        color_srgb: if ready { READY_SRGB } else { REFUSED_SRGB },
    }
}

/// The refusal in words; `material` is the name of the selected one.
fn refusal(block: StampBlock, material: &str) -> String {
    match block {
        StampBlock::NoSelection => "select a material with 1-9".into(),
        StampBlock::NotSolid => format!("{material} is no building material: 1-9 selects"),
        StampBlock::NotLoaded => "out of the loaded world".into(),
        StampBlock::InsideBody => "you stand in the way".into(),
        StampBlock::Occupied => "nothing left to fill".into(),
        StampBlock::NoRoomForLiquid => "the water has nowhere to go".into(),
        StampBlock::NotEnough { have_mg, need_mg } => format!(
            "Need {:.0} kg {material}, you carry {:.0} kg",
            (need_mg as f64 / MG_PER_KG).ceil(),
            (have_mg as f64 / MG_PER_KG).floor()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::survival::test_player;
    use cw_data::MaterialRegistry;
    use cw_voxel::{Voxel, VoxelBounds};
    use std::sync::Arc;

    struct Rig {
        world: VoxelWorld,
        registry: Arc<MaterialRegistry>,
        mode: BuildMode,
        camera: FlyCamera,
    }

    impl Rig {
        fn new() -> Self {
            let registry = Arc::new(MaterialRegistry::load_bundled().expect("materials"));
            let corner = |v| VoxelPos::new(v, v, v);
            let mut world = VoxelWorld::new(VoxelBounds::new(corner(-64), corner(64)));
            let rock = Voxel::from_material(registry.id_of("granite").expect("granite"));
            world.fill_box(corner(-64), VoxelPos::new(64, 0, 64), rock);
            Self {
                world,
                registry,
                mode: BuildMode::new(BuildingPieceRegistry::load_bundled().expect("pieces")),
                camera: FlyCamera::new(DVec3::new(0.05, 1.7, -3.0), 0.0, -30.0),
            }
        }

        /// A frame of a survival player who has selected `material`.
        fn frame(
            &mut self,
            player: &mut crate::survival::PlayerTool,
            material: MaterialId,
        ) -> Option<SimEvent> {
            player.with_free_hands(|hands| {
                hands.free = false;
                hands.selected = Some(material);
                let body = BodyBox {
                    min_m: DVec3::new(-0.3, 0.0, -3.3),
                    max_m: DVec3::new(0.3, 1.8, -2.7),
                };
                self.mode.frame(
                    &mut self.world,
                    &self.camera,
                    hands,
                    Some(body),
                    UnloadedPolicy::Air,
                )
            })
        }
    }

    #[test]
    fn a_click_stamps_only_what_the_pack_can_pay_and_the_ghost_says_so() {
        let mut rig = Rig::new();
        let mut player = test_player(&rig.registry);
        let stone = rig.registry.id_of("limestone").expect("limestone");
        let each_mg = rig.registry.voxel_mass_mg(stone);
        assert!(rig.frame(&mut player, stone).is_none() && rig.mode.ghost().is_none());
        rig.mode.toggle();
        rig.mode.request_stamp();
        let hash = rig.world.content_hash();
        assert!(rig.frame(&mut player, stone).is_none(), "an empty pack");
        assert_eq!(rig.world.content_hash(), hash);
        assert!(rig.mode.cues.is_empty());
        let red = rig.mode.ghost().expect("a ghost");
        assert_eq!((red.color_srgb, red.cells.len()), (REFUSED_SRGB, 1200));
        let why = rig.mode.preview.refused.clone().expect("a reason");
        assert!(why.starts_with("Need ") && why.contains("kg"), "{why}");

        player.receive(stone, 1500 * each_mg);
        // The click before is not remembered.
        assert!(rig.frame(&mut player, stone).is_none());
        let green = rig.mode.ghost().expect("a ghost");
        assert_eq!(green.color_srgb, READY_SRGB);
        assert_eq!(green.min_m, red.min_m);
        rig.mode.request_stamp();
        let event = rig.frame(&mut player, stone);
        assert!(matches!(event, Some(SimEvent::VoxelsAdded { .. })));
        assert_eq!(player.carried_mg(stone), 300 * each_mg);
        assert_eq!(rig.mode.cues.len(), 1);
        assert_eq!(rig.mode.cues[0].kind, SfxKind::PiecePlace);
        let foot = VoxelPos::from_world_m((green.min_m + DVec3::splat(0.05)).as_vec3());
        assert!(rig.world.get(foot).is_placed());
    }

    #[test]
    fn the_wheel_and_the_keys_go_through_the_pieces_and_the_turns() {
        let mut rig = Rig::new();
        let n = rig.mode.pieces().len();
        rig.mode.toggle();
        rig.mode.scroll(-0.6);
        assert_eq!(rig.mode.picked, 0);
        rig.mode.scroll(-0.6);
        assert_eq!(rig.mode.picked, 1);
        rig.mode.scroll(2.3);
        assert_eq!(rig.mode.picked, n - 1, "it wraps around");
        for _ in 0..4 {
            rig.mode.rotate();
        }
        assert_eq!(rig.mode.rot_quarter_turns, 0);
        rig.mode.toggle();
        assert!(!rig.mode.is_active() && !rig.mode.close());
    }
}
