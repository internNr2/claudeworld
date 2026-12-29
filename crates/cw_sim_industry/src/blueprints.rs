//! Starter components: eight circuits on a 1 mm grid and five tools at their world size of 1 cm
//! per cell. Materials are chosen by property, never
//! by name: the conductor is the lowest-resistivity material, the heater element the most
//! resistive conductor that does not glow, the filament the one with the highest luminous
//! efficacy and every base and foot the solid insulator with the highest melting point. Tool heads are the hardest rock (picks), the toughest rock (axes) or the best conductor
//! (metal), handles and the whole shovel the wood with the highest tensile strength.

use crate::error::BlueprintError;
use crate::micro_grid::MicroGrid;
use crate::micro_tool::TOOL_CELL_M;
use cw_core::ids::MaterialId;
use cw_data::{Material, MaterialRegistry, Phase};

/// Cell edge of the starter blueprints, m (1 mm circuits).
pub const BLUEPRINT_CELL_M: f32 = crate::micro_grid::DEFAULT_CELL_M;
/// Where the thermal relay opens, K: 147 °C, the range of a kettle's thermostat, far below the
/// melt of its strip and high enough above any ambient that the whole reset band lies above it.
pub const THERMAL_RELAY_TRIP_TEMP_K: f32 = 420.0;
/// Where the beacon strobe opens, K: orange heat, 200 K above the first visible glow and more than
/// 100 K below the temperature its rods would settle at on 12 V, so that it still gets there behind
/// a few metres of wire.
pub const BEACON_STROBE_TRIP_TEMP_K: f32 = 1000.0;
/// How far the proximity sensor sees, m.
pub const PROXIMITY_SENSOR_RANGE_M: f32 = 6.0;
/// How far the EMP emitter throws its pulse, m.
pub const EMP_RANGE_M: f32 = 8.0;

/// A starter component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blueprint {
    /// A 4 x 4 mm conductor bar 32 mm long, terminals on its end faces: `R = rho L / A`.
    ResistorBar,
    /// Two 8 x 8 mm busbars joined by a 1 x 1 x 6 mm neck, in series with a 4 x 4 x 8 mm
    /// heater element and a terminal cap: the assembly heats, and the neck blows open at
    /// over-voltage.
    FuseHeater,
    /// Two 2 x 2 mm leads through a refractory base, bridged by a 1 x 1 x 24 mm filament.
    MicroLamp,
    /// A rough cobble to knap.
    RawStoneBlank,
    /// A stone head tapering to a wide edge, on a wooden handle.
    KnappedAxe,
    /// A stone head tapering to a point at both ends, on a wooden handle.
    StonePick,
    /// A slim flared metal bit in a socket, on a wooden handle.
    MetalBlade,
    /// Two conductor posts on a refractory base, bridged by a lever with an insulating knob.
    KnifeSwitch,
    /// A bimetallic bridge: a strip of the most resistive non-glowing conductor zigzags between
    /// two blocks of the best conductor on ceramic feet. The current warms the strip, and a
    /// device of it opens at [`THERMAL_RELAY_TRIP_TEMP_K`] and closes again 30 K below.
    ThermalRelay,
    /// A broad blade with raised sides on a handle, all of wood: loose sticks pay for it.
    WoodenShovel,
    /// A 6.5 m strand of the heater element wound through the whole block above a refractory
    /// base, between two conductor posts: on 12 V it settles near 600 K.
    HeaterCoil,
    /// Eight filament rods in series on a refractory base. A device of it opens at
    /// [`BEACON_STROBE_TRIP_TEMP_K`] and closes again 30 K below, so it flashes by itself.
    BeaconStrobe,
    /// Two conductor pads on a refractory base, joined by an indicator strip. A device of it with
    /// [`Blueprint::sense_range_m`] set conducts only while a target is that near.
    ProximitySensor,
    /// A coil of the heater element wound through the whole block above a refractory base,
    /// between two conductor terminals and their capacitor plates. A live device of it with
    /// [`Blueprint::emp_range_m`] set fires a pulse at its own power.
    EmpDischarge,
}

impl Blueprint {
    /// Every blueprint, in menu order.
    pub const ALL: [Self; 14] = [
        Self::ResistorBar,
        Self::FuseHeater,
        Self::MicroLamp,
        Self::RawStoneBlank,
        Self::KnappedAxe,
        Self::StonePick,
        Self::MetalBlade,
        Self::KnifeSwitch,
        Self::ThermalRelay,
        Self::WoodenShovel,
        Self::HeaterCoil,
        Self::BeaconStrobe,
        Self::ProximitySensor,
        Self::EmpDischarge,
    ];
    /// The circuits (with ports) among [`Blueprint::ALL`].
    pub const CIRCUITS: [Self; 9] = [
        Self::ResistorBar,
        Self::FuseHeater,
        Self::MicroLamp,
        Self::KnifeSwitch,
        Self::ThermalRelay,
        Self::HeaterCoil,
        Self::BeaconStrobe,
        Self::ProximitySensor,
        Self::EmpDischarge,
    ];
    /// The tools (without ports) among [`Blueprint::ALL`].
    pub const TOOLS: [Self; 5] = [
        Self::RawStoneBlank,
        Self::KnappedAxe,
        Self::StonePick,
        Self::MetalBlade,
        Self::WoodenShovel,
    ];

    /// Menu label.
    pub fn label(self) -> &'static str {
        match self {
            Self::ResistorBar => "Conductor resistor bar",
            Self::FuseHeater => "Fuse + heater",
            Self::MicroLamp => "Incandescent micro-lamp",
            Self::RawStoneBlank => "Raw stone blank",
            Self::KnappedAxe => "Knapped axe",
            Self::StonePick => "Stone pick",
            Self::MetalBlade => "Metal blade",
            Self::KnifeSwitch => "Knife switch",
            Self::ThermalRelay => "Thermal relay",
            Self::WoodenShovel => "Wooden shovel",
            Self::HeaterCoil => "Heater coil",
            Self::BeaconStrobe => "Beacon strobe",
            Self::ProximitySensor => "Proximity sensor",
            Self::EmpDischarge => "EMP emitter",
        }
    }

    /// Where a device built from `self` opens of its own heat, K (`None`: it never trips).
    pub fn trip_temp_k(self) -> Option<f32> {
        match self {
            Self::ThermalRelay => Some(THERMAL_RELAY_TRIP_TEMP_K),
            Self::BeaconStrobe => Some(BEACON_STROBE_TRIP_TEMP_K),
            _ => None,
        }
    }

    /// Within what distance of a target a device built from `self` closes, m (`None`: it is no
    /// proximity switch).
    pub fn sense_range_m(self) -> Option<f32> {
        match self {
            Self::ProximitySensor => Some(PROXIMITY_SENSOR_RANGE_M),
            _ => None,
        }
    }

    /// How far a device built from `self` throws an EMP pulse, m (`None`: it fires none).
    pub fn emp_range_m(self) -> Option<f32> {
        match self {
            Self::EmpDischarge => Some(EMP_RANGE_M),
            _ => None,
        }
    }

    /// Builds the grid from the materials of `registry`.
    pub fn build(self, registry: &MaterialRegistry) -> Result<MicroGrid, BlueprintError> {
        match self {
            Self::RawStoneBlank => raw_stone_blank(registry),
            Self::KnappedAxe => knapped_axe(registry),
            Self::StonePick => stone_pick(registry),
            Self::MetalBlade => metal_blade(registry),
            Self::KnifeSwitch => knife_switch(registry, false),
            Self::ThermalRelay => thermal_relay(registry),
            Self::WoodenShovel => wooden_shovel(registry),
            Self::HeaterCoil => heater_coil(registry),
            Self::BeaconStrobe => beacon_strobe(registry),
            Self::ProximitySensor => proximity_sensor(registry),
            Self::EmpDischarge => emp_discharge(registry),
            Self::ResistorBar | Self::FuseHeater | Self::MicroLamp => self.build_circuit(registry),
        }
    }

    fn build_circuit(self, registry: &MaterialRegistry) -> Result<MicroGrid, BlueprintError> {
        let mut g = MicroGrid::new(BLUEPRINT_CELL_M)?;
        let conductor = Some(best_conductor(registry)?);
        match self {
            Self::ResistorBar => {
                g.fill_box((0, 14, 14), (32, 18, 18), conductor);
                let a = g.add_port("A")?;
                g.add_port_box(a, (0, 0, 0), (1, 32, 32))?;
                let b = g.add_port("B")?;
                g.add_port_box(b, (31, 0, 0), (32, 32, 32))?;
            }
            Self::FuseHeater => {
                let heater = Some(heater_element(registry)?);
                g.fill_box((0, 12, 12), (10, 20, 20), conductor);
                g.fill_box((10, 16, 16), (16, 17, 17), conductor);
                g.fill_box((16, 12, 12), (22, 20, 20), conductor);
                g.fill_box((22, 14, 14), (30, 18, 18), heater);
                g.fill_box((30, 12, 12), (32, 20, 20), conductor);
                let a = g.add_port("A")?;
                g.add_port_box(a, (0, 0, 0), (1, 32, 32))?;
                let b = g.add_port("B")?;
                g.add_port_box(b, (31, 0, 0), (32, 32, 32))?;
            }
            _ => {
                let filament = Some(brightest_filament(registry)?);
                let base = Some(refractory_insulator(registry)?);
                g.fill_box((0, 0, 8), (32, 3, 24), base);
                g.fill_box((2, 0, 15), (4, 25, 17), conductor);
                g.fill_box((28, 0, 15), (30, 25, 17), conductor);
                g.fill_box((4, 23, 16), (28, 24, 17), filament);
                let a = g.add_port("A")?;
                // On the outside of the leads, clear of the base, where a wire can reach.
                g.add_port_box(a, (2, 9, 15), (3, 13, 17))?;
                let b = g.add_port("B")?;
                g.add_port_box(b, (29, 9, 15), (30, 13, 17))?;
            }
        }
        Ok(g)
    }
}

/// The knife switch with its lever down (`open`: swung up about the post of port A). The base and
/// the posts are the same, so both stand on the same foot; only the closed one conducts.
pub fn knife_switch(registry: &MaterialRegistry, open: bool) -> Result<MicroGrid, BlueprintError> {
    let mut g = MicroGrid::new(BLUEPRINT_CELL_M)?;
    let conductor = Some(best_conductor(registry)?);
    let insulator = Some(refractory_insulator(registry)?);
    g.fill_box((0, 0, 9), (32, 3, 23), insulator);
    g.fill_box((2, 3, 13), (6, 9, 19), conductor);
    g.fill_box((26, 3, 13), (30, 9, 19), conductor);
    if open {
        // Two cells up for every cell along.
        for k in 0..9u8 {
            g.fill_box((4 + k, 8 + 2 * k, 15), (6 + k, 11 + 2 * k, 17), conductor);
        }
        g.fill_box((12, 26, 14), (15, 30, 18), insulator);
    } else {
        g.fill_box((6, 6, 15), (26, 8, 17), conductor);
        g.fill_box((21, 8, 14), (25, 11, 18), insulator);
    }
    let a = g.add_port("A")?;
    g.add_port_box(a, (2, 3, 13), (3, 9, 19))?;
    let b = g.add_port("B")?;
    g.add_port_box(b, (29, 3, 13), (30, 9, 19))?;
    Ok(g)
}

/// The thermal relay with its bridge closed: a strip one cell across of the most resistive
/// conductor that does not glow (the active side of the bimetal) zigzags between two blocks of
/// the best conductor, the posts of ports A and B, each standing on a foot of refractory
/// insulator.
///
/// The strip hangs in the air and touches the blocks with its end cells alone, so nothing carries
/// its heat off but its own surface. With the 14 A of a lamp in series at 12 V it passes
/// [`THERMAL_RELAY_TRIP_TEMP_K`] in under a minute (left alone it would settle near 460 K, and it
/// melts only above 65 A); a strip two cells across stays below 370 K. The feet keep the blocks
/// from draining it into the ground.
///
/// The blocks are two cells across in every direction and reach the strip from in front of and
/// behind it. So the first layer the shape compiler slices is two cells thick from every side,
/// and the relay is no tool: `compile_tool` reads a thin strip for a knife edge, and a slab
/// under this strip for its handle.
fn thermal_relay(registry: &MaterialRegistry) -> Result<MicroGrid, BlueprintError> {
    let mut g = MicroGrid::new(BLUEPRINT_CELL_M)?;
    let conductor = Some(best_conductor(registry)?);
    let strip = Some(heater_element(registry)?);
    let foot = Some(refractory_insulator(registry)?);
    g.fill_box((2, 0, 0), (4, 1, 2), foot);
    g.fill_box((28, 0, 19), (30, 1, 21), foot);
    g.fill_box((2, 1, 0), (6, 3, 2), conductor);
    g.fill_box((26, 1, 19), (30, 3, 21), conductor);
    // Nine runs from x = 5 to 27, each joined to the next at its far end.
    for k in 0..9u8 {
        let z = 2 + 2 * k;
        g.fill_box((5, 1, z), (27, 2, z + 1), strip);
        if k < 8 {
            let x = if k % 2 == 0 { 26 } else { 5 };
            g.set((x, 1, z + 1), strip)?;
        }
    }
    let a = g.add_port("A")?;
    g.add_port_box(a, (2, 1, 0), (3, 3, 2))?;
    let b = g.add_port("B")?;
    g.add_port_box(b, (29, 1, 19), (30, 3, 21))?;
    Ok(g)
}

/// The heater coil: one strand of the heater element, a cell across, runs to and fro through 15
/// layers above a refractory base, a cell of air around it everywhere.
///
/// The length is what 12 V asks for. A strand of cross-section `w^2` and length `L` across `V`
/// gives off `V^2 w / (4 rho L^2)` per area, and at 600 K a surface sheds about 8 kW/m^2; with the
/// 9.7e-8 ohm m of the best heater metal that takes some 6.5 m of the thinnest strand (0.6 ohm,
/// 19 A). A shorter one runs hotter with the inverse square: 1 m would melt.
fn heater_coil(registry: &MaterialRegistry) -> Result<MicroGrid, BlueprintError> {
    const LAYERS: u8 = 15;
    const RUNS: u8 = 16;
    let (near, far) = (3u8, 29u8);
    let mut g = MicroGrid::new(BLUEPRINT_CELL_M)?;
    let conductor = Some(best_conductor(registry)?);
    let element = Some(heater_element(registry)?);
    g.fill_box(
        (0, 0, 0),
        (32, 2, 32),
        Some(refractory_insulator(registry)?),
    );
    // A short post at the lower end of the strand and one as high as the coil at its upper end.
    g.fill_box((0, 2, 0), (2, 4, 2), conductor);
    g.fill_box((0, 2, 30), (2, 32, 32), conductor);
    for layer in 0..LAYERS {
        let y = 3 + 2 * layer;
        for run in 0..RUNS {
            // Every other layer is wound back.
            let z = if layer % 2 == 0 {
                2 * run
            } else {
                2 * (RUNS - 1 - run)
            };
            g.fill_box((near, y, z), (far, y + 1, z + 1), element);
            // The turn into the next run, or up into the next layer.
            let x = if run % 2 == 0 { far - 1 } else { near };
            if run + 1 < RUNS {
                let between = if layer % 2 == 0 { z + 1 } else { z - 1 };
                g.set((x, y, between), element)?;
            } else if layer + 1 < LAYERS {
                g.set((x, y + 1, z), element)?;
            }
        }
    }
    // The ends of the strand reach the posts.
    g.set((near - 1, 3, 0), element)?;
    g.set((near - 1, 31, 30), element)?;
    let a = g.add_port("A")?;
    g.add_port_box(a, (0, 2, 0), (1, 4, 2))?;
    let b = g.add_port("B")?;
    g.add_port_box(b, (0, 2, 30), (1, 4, 32))?;
    Ok(g)
}

/// The beacon strobe: eight upright filament rods, two rows of four, joined in series by conductor
/// caps; the first and the last stand on the posts of ports A and B.
///
/// The filament's length sets the pace, for the rods warm by `V^2 / (rho L^2 c)` whatever their
/// thickness: 0.19 m gives about 370 K/s at the start, slow enough that the 30 K between closing
/// and opening take several frames. Their thickness sets how hot they could get: well past the trip
/// point, and far below the failure of the filament.
fn beacon_strobe(registry: &MaterialRegistry) -> Result<MicroGrid, BlueprintError> {
    const ROD: u8 = 4;
    const RODS: u8 = 8;
    let mut g = MicroGrid::new(BLUEPRINT_CELL_M)?;
    let conductor = Some(best_conductor(registry)?);
    let filament = Some(brightest_filament(registry)?);
    g.fill_box(
        (2, 0, 7),
        (31, 3, 25),
        Some(refractory_insulator(registry)?),
    );
    // Out along the front row and back along the rear one.
    let foot = |rod: u8| {
        if rod < RODS / 2 {
            (4 + 7 * rod, 9)
        } else {
            (4 + 7 * (RODS - 1 - rod), 19)
        }
    };
    for rod in 0..RODS {
        let (x, z) = foot(rod);
        g.fill_box((x, 6, z), (x + ROD, 30, z + ROD), filament);
        if rod + 1 < RODS {
            let (nx, nz) = foot(rod + 1);
            let y = if rod % 2 == 0 { 30 } else { 4 };
            g.fill_box(
                (x.min(nx), y, z.min(nz)),
                (x.max(nx) + ROD, y + 2, z.max(nz) + ROD),
                conductor,
            );
        }
    }
    for (name, rod) in [("A", 0), ("B", RODS - 1)] {
        let (x, z) = foot(rod);
        g.fill_box((x, 3, z), (x + ROD, 6, z + ROD), conductor);
        let port = g.add_port(name)?;
        g.add_port_box(port, (x, 3, z), (x + 1, 6, z + ROD))?;
    }
    Ok(g)
}

/// The EMP emitter: one strand of the heater element wound to and fro through the block above a
/// refractory base, between two conductor terminals.
///
/// The strand is what the supply sees: 5.4 m of a cell across is about 6 ohm, so on 12 V it draws
/// some 2 A and sheds a couple of dozen watts over a tenth of a square metre — warm, bright
/// orange at most and far from the melt of the element, never a glowing filament. The coil is the
/// capacitor: a device with an [`Blueprint::emp_range_m`] fires the charge of its last step.
///
/// The terminals stand in the corners of z at the two ends of the strand, so no run touches one
/// anywhere but at its ends. Base, terminals and strand hang together, so the grid compiles as
/// one body and reads as no tool: every slice the shape compiler takes is at least two cells
/// thick.
fn emp_discharge(registry: &MaterialRegistry) -> Result<MicroGrid, BlueprintError> {
    const LAYERS: u8 = 13;
    const RUNS: u8 = 16;
    let (near, far) = (3u8, 29u8);
    let mut g = MicroGrid::new(BLUEPRINT_CELL_M)?;
    let conductor = Some(best_conductor(registry)?);
    let element = Some(heater_element(registry)?);
    g.fill_box(
        (0, 0, 0),
        (32, 2, 32),
        Some(refractory_insulator(registry)?),
    );
    // The terminal the strand starts at, and the tall one it ends at.
    g.fill_box((0, 2, 0), (2, 6, 4), conductor);
    g.fill_box((0, 2, 28), (2, 32, 32), conductor);
    for layer in 0..LAYERS {
        let y = 3 + 2 * layer;
        for run in 0..RUNS {
            // Every other layer is wound back.
            let z = if layer % 2 == 0 {
                2 * run
            } else {
                2 * (RUNS - 1 - run)
            };
            g.fill_box((near, y, z), (far, y + 1, z + 1), element);
            // The turn into the next run, or up into the next layer.
            let x = if run % 2 == 0 { far - 1 } else { near };
            if run + 1 < RUNS {
                let between = if layer % 2 == 0 { z + 1 } else { z - 1 };
                g.set((x, y, between), element)?;
            } else if layer + 1 < LAYERS {
                g.set((x, y + 1, z), element)?;
            }
        }
    }
    // The ends of the strand reach the terminals.
    g.set((near - 1, 3, 0), element)?;
    g.set((near - 1, 3 + 2 * (LAYERS - 1), 2 * (RUNS - 1)), element)?;
    let a = g.add_port("A")?;
    g.add_port_box(a, (0, 2, 0), (1, 6, 4))?;
    let b = g.add_port("B")?;
    g.add_port_box(b, (0, 2, 28), (1, 32, 32))?;
    Ok(g)
}

/// The proximity sensor: two sensing pads of the best conductor on a refractory base, joined by an
/// indicator strip of the heater element. The strip is short and thick, a fraction of a milliohm:
/// the sensor is a switch and needs a load in series.
fn proximity_sensor(registry: &MaterialRegistry) -> Result<MicroGrid, BlueprintError> {
    let mut g = MicroGrid::new(BLUEPRINT_CELL_M)?;
    let conductor = Some(best_conductor(registry)?);
    let strip = Some(heater_element(registry)?);
    g.fill_box(
        (4, 0, 6),
        (28, 3, 26),
        Some(refractory_insulator(registry)?),
    );
    g.fill_box((6, 3, 8), (12, 6, 24), conductor);
    g.fill_box((20, 3, 8), (26, 6, 24), conductor);
    g.fill_box((12, 3, 14), (20, 5, 18), strip);
    let a = g.add_port("A")?;
    g.add_port_box(a, (6, 3, 14), (7, 6, 18))?;
    let b = g.add_port("B")?;
    g.add_port_box(b, (25, 3, 14), (26, 6, 18))?;
    Ok(g)
}

/// Lays an upright wooden handle, 3 x 3 cells across, from the ground to `top`.
fn handle(g: &mut MicroGrid, registry: &MaterialRegistry, top: u8) -> Result<(), BlueprintError> {
    g.fill_box((9, 0, 14), (12, top, 17), Some(best_handle(registry)?));
    Ok(())
}

/// A lump about 10 x 9 x 9 cells with two flat faces struck off.
fn raw_stone_blank(registry: &MaterialRegistry) -> Result<MicroGrid, BlueprintError> {
    let mut g = MicroGrid::new(TOOL_CELL_M)?;
    let stone = Some(toughest_rock(registry)?);
    for z in 0..32u8 {
        for y in 0..9u8 {
            for x in 0..32u8 {
                let d = |v: u8, mid: f32, half: f32| ((f32::from(v) - mid) / half).powi(2);
                let inside = d(x, 16.0, 6.5) + d(y, 4.0, 5.2) + d(z, 16.0, 5.5) <= 1.0;
                if inside && x < 20 && z < 20 {
                    g.set((x, y, z), stone)?;
                }
            }
        }
    }
    Ok(g)
}

fn knapped_axe(registry: &MaterialRegistry) -> Result<MicroGrid, BlueprintError> {
    let mut g = MicroGrid::new(TOOL_CELL_M)?;
    let stone = Some(toughest_rock(registry)?);
    // The poll and the body around the handle, then the cheeks, then the flaring bit.
    g.fill_box((7, 21, 13), (14, 27, 18), stone);
    g.fill_box((14, 20, 14), (18, 27, 17), stone);
    g.fill_box((18, 19, 15), (20, 28, 16), stone);
    g.fill_box((20, 20, 15), (21, 27, 16), stone);
    handle(&mut g, registry, 29)?;
    Ok(g)
}

fn stone_pick(registry: &MaterialRegistry) -> Result<MicroGrid, BlueprintError> {
    let mut g = MicroGrid::new(TOOL_CELL_M)?;
    let stone = Some(hardest_rock(registry)?);
    let (mid, reach) = (10u8, 10u8);
    for x in mid - reach..=mid + reach {
        let out = x.abs_diff(mid);
        // Half thickness: a one-cell point, then the shaft, then the eye. The arms droop.
        let half = match reach - out {
            0..=2 => 0,
            3..=6 => 1,
            _ => 2,
        };
        let y = 25 - out.min(8).pow(2) / 30;
        g.fill_box(
            (x, y - half, 15 - half),
            (x + 1, y + half + 1, 16 + half),
            stone,
        );
    }
    handle(&mut g, registry, 29)?;
    Ok(g)
}

fn metal_blade(registry: &MaterialRegistry) -> Result<MicroGrid, BlueprintError> {
    let mut g = MicroGrid::new(TOOL_CELL_M)?;
    let metal = Some(best_conductor(registry)?);
    g.fill_box((8, 22, 13), (13, 26, 18), metal);
    g.fill_box((13, 22, 14), (16, 26, 17), metal);
    g.fill_box((16, 21, 15), (18, 27, 16), metal);
    g.fill_box((18, 20, 15), (20, 28, 16), metal);
    g.fill_box((20, 21, 15), (21, 27, 16), metal);
    handle(&mut g, registry, 28)?;
    Ok(g)
}

fn wooden_shovel(registry: &MaterialRegistry) -> Result<MicroGrid, BlueprintError> {
    let mut g = MicroGrid::new(TOOL_CELL_M)?;
    let wood = Some(best_handle(registry)?);
    // The blade stands on its edge, its sides raised to the front to hold the earth.
    g.fill_box((9, 0, 15), (23, 12, 16), wood);
    g.fill_box((8, 0, 15), (9, 12, 18), wood);
    g.fill_box((23, 0, 15), (24, 12, 18), wood);
    // The handle overlaps the blade by a cell.
    g.fill_box((15, 11, 16), (17, 31, 18), wood);
    Ok(g)
}

/// The first material (in id order) with the highest `score`.
fn pick(
    registry: &MaterialRegistry,
    what: &'static str,
    score: impl Fn(&Material) -> Option<f32>,
) -> Result<MaterialId, BlueprintError> {
    let mut best: Option<(MaterialId, f32)> = None;
    for (id, m) in registry.iter() {
        if let Some(s) = score(m)
            && best.is_none_or(|(_, b)| s > b)
        {
            best = Some((id, s));
        }
    }
    best.map(|(id, _)| id)
        .ok_or(BlueprintError::MissingMaterial(what))
}

/// The solid conductor with the lowest resistivity (wires, busbars, leads).
pub fn best_conductor(registry: &MaterialRegistry) -> Result<MaterialId, BlueprintError> {
    pick(registry, "a conductor", |m| {
        m.electrical
            .filter(|_| m.phase == Phase::Solid)
            .map(|e| -e.resistivity_ohm_m)
    })
}

/// The most resistive conductor that is not an incandescent filament (heater elements).
pub fn heater_element(registry: &MaterialRegistry) -> Result<MaterialId, BlueprintError> {
    pick(registry, "a non-incandescent resistive conductor", |m| {
        m.electrical
            .filter(|e| e.luminous_efficacy_lm_per_w == 0.0)
            .map(|e| e.resistivity_ohm_m)
    })
}

/// The conductor with the highest luminous efficacy (incandescent filaments).
pub fn brightest_filament(registry: &MaterialRegistry) -> Result<MaterialId, BlueprintError> {
    pick(registry, "an incandescent filament", |m| {
        m.electrical
            .map(|e| e.luminous_efficacy_lm_per_w)
            .filter(|e| *e > 0.0)
    })
}

/// The solid insulator with the highest melting point (lamp bases).
pub fn refractory_insulator(registry: &MaterialRegistry) -> Result<MaterialId, BlueprintError> {
    pick(registry, "a refractory insulator", |m| {
        (m.phase == Phase::Solid && m.electrical.is_none())
            .then_some(m.thermal.melting_point_k)
            .flatten()
    })
}

/// Whether `m` is a solid with a strength that carries `tag`; its hardness and tensile strength.
fn workable(m: &Material, tag: &str) -> Option<(f32, f32)> {
    let tagged = m.phase == Phase::Solid && m.tags.iter().any(|t| t == tag);
    tagged.then_some((m.hardness_mohs?, m.strength?.tensile_pa))
}

/// The hardest rock, the stronger among equals (pick heads).
pub fn hardest_rock(registry: &MaterialRegistry) -> Result<MaterialId, BlueprintError> {
    // Tensile strengths of rock stay far below 1 GPa, so they only break ties.
    pick(registry, "a rock", |m| {
        workable(m, "rock").map(|(mohs, pa)| mohs + pa * 1.0e-9)
    })
}

/// The rock with the highest product of hardness and tensile strength: it takes an edge and
/// keeps it (axe heads).
pub fn toughest_rock(registry: &MaterialRegistry) -> Result<MaterialId, BlueprintError> {
    pick(registry, "a rock", |m| {
        workable(m, "rock").map(|(mohs, pa)| mohs * pa)
    })
}

/// The wood with the highest tensile strength (handles).
pub fn best_handle(registry: &MaterialRegistry) -> Result<MaterialId, BlueprintError> {
    pick(registry, "a wood", |m| {
        workable(m, "wood").map(|(_, pa)| pa)
    })
}
