//! The minimap in the top right corner: a picture of the world from above with the player on it.
//!
//! North is up. World `x` runs east and `z` runs south, so the picture's first row is `z = 0` and
//! its first column `x = 0`: a step north moves the arrow up, a step east moves it to the right.

use crate::widgets::dark_glass;
use egui::{Align2, Color32, Context, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};

/// Edge of the map, points.
pub const MINIMAP_PT: f32 = 220.0;
/// Edge of the square of the world the local view shows, m.
pub const LOCAL_VIEW_M: f32 = 600.0;
/// Distance of the panel from the screen edge, points.
const MARGIN_PT: f32 = 14.0;
/// Half the length of the player's arrow, points.
const ARROW_PT: f32 = 9.0;

/// How much of the world the minimap shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MinimapMode {
    /// The surroundings of the player ([`LOCAL_VIEW_M`]).
    #[default]
    Local,
    /// The whole world.
    Full,
    /// No minimap.
    Hidden,
}

impl MinimapMode {
    /// The next mode: local, full, hidden and around again.
    pub fn next(self) -> Self {
        match self {
            Self::Local => Self::Full,
            Self::Full => Self::Hidden,
            Self::Hidden => Self::Local,
        }
    }
}

/// What the minimap shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MinimapData<'a> {
    /// The picture of the whole world, north up.
    pub texture: egui::TextureId,
    /// Extent of the world `(x, z)`, m.
    pub world_m: (f32, f32),
    /// Where the player is `(x, z)`, m.
    pub player_m: (f32, f32),
    /// Where the player looks: yaw 0 is `+z` (south), growing towards `+x` (east), radians.
    pub yaw_rad: f32,
    /// Height of the player above the sea, m.
    pub elevation_m: f32,
    /// How much of the world is shown.
    pub mode: MinimapMode,
    /// Who made the picture.
    pub credit: Option<&'a str>,
}

/// The place of world `(x, z)` in a picture of the whole world: `(0, 0)` is its top left (the
/// north-west corner), `(1, 1)` its bottom right (the south-east corner).
pub fn map_uv((x_m, z_m): (f32, f32), world_m: (f32, f32)) -> (f32, f32) {
    (x_m / world_m.0, z_m / world_m.1)
}

/// The compass bearing of a camera yaw, radians within `[0, 2 pi)`: 0 is north, a quarter turn
/// east. The arrow is turned by it clockwise from pointing up.
pub fn bearing_rad(yaw_rad: f32) -> f32 {
    (std::f32::consts::PI - yaw_rad).rem_euclid(std::f32::consts::TAU)
}

/// The square of the world the minimap shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapWindow {
    /// North-west corner `(x, z)`, m.
    pub origin_m: (f32, f32),
    /// Edge, m.
    pub side_m: f32,
}

impl MapWindow {
    /// The window of `mode` for a player at `player_m`. The local one is centred on the player and
    /// stops at the edges of the world; an axis on which the world is smaller than the window is
    /// centred in it.
    pub fn new(mode: MinimapMode, player_m: (f32, f32), world_m: (f32, f32)) -> Self {
        let whole = world_m.0.max(world_m.1);
        let side_m = match mode {
            MinimapMode::Local => LOCAL_VIEW_M.min(whole),
            MinimapMode::Full | MinimapMode::Hidden => whole,
        };
        let start = |at: f32, size: f32| {
            let room = size - side_m;
            if room > 0.0 {
                (at - 0.5 * side_m).clamp(0.0, room)
            } else {
                0.5 * room
            }
        };
        Self {
            origin_m: (start(player_m.0, world_m.0), start(player_m.1, world_m.1)),
            side_m,
        }
    }

    /// The place of world `(x, z)` in the window: `(0, 0)` is its top left, `(1, 1)` its bottom
    /// right.
    pub fn place(&self, (x_m, z_m): (f32, f32)) -> (f32, f32) {
        (
            (x_m - self.origin_m.0) / self.side_m,
            (z_m - self.origin_m.1) / self.side_m,
        )
    }

    /// The part of the world inside the window: its north-west and south-east corners, m.
    pub fn visible_m(&self, world_m: (f32, f32)) -> [(f32, f32); 2] {
        let end = |o: f32, size: f32| (o + self.side_m).min(size);
        [
            (self.origin_m.0.max(0.0), self.origin_m.1.max(0.0)),
            (
                end(self.origin_m.0, world_m.0),
                end(self.origin_m.1, world_m.1),
            ),
        ]
    }
}

/// Draws the minimap; nothing when it is hidden.
pub fn minimap(ctx: &Context, data: &MinimapData<'_>) {
    if data.mode == MinimapMode::Hidden {
        return;
    }
    egui::Area::new(egui::Id::new("minimap"))
        .anchor(Align2::RIGHT_TOP, Vec2::new(-MARGIN_PT, MARGIN_PT))
        .interactable(false)
        .show(ctx, |ui| {
            dark_glass(ui).inner_margin(5.0).show(ui, |ui| {
                ui.set_max_width(MINIMAP_PT);
                ui.spacing_mut().item_spacing.y = 2.0;
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(MINIMAP_PT), Sense::hover());
                draw_map(&ui.painter().with_clip_rect(rect), rect, data);
                let (x, z) = data.player_m;
                let text = format!("x {x:.0}  z {z:.0}  {:.0} m", data.elevation_m);
                let soft = Color32::from_gray(205);
                let place = RichText::new(text).small().monospace().color(soft);
                ui.add(egui::Label::new(place).extend());
                if let Some(credit) = data.credit {
                    ui.label(
                        RichText::new(credit)
                            .size(9.5)
                            .color(Color32::from_gray(190)),
                    );
                }
            });
        });
}

fn draw_map(painter: &egui::Painter, rect: Rect, data: &MinimapData<'_>) {
    let window = MapWindow::new(data.mode, data.player_m, data.world_m);
    let on_screen = |(u, v): (f32, f32)| rect.lerp_inside(Vec2::new(u, v));
    let visible = window.visible_m(data.world_m);
    let [from, to] = visible.map(|p| on_screen(window.place(p)));
    let [uv_from, uv_to] = visible.map(|p| Pos2::from(map_uv(p, data.world_m)));
    painter.image(
        data.texture,
        Rect::from_min_max(from, to),
        Rect::from_min_max(uv_from, uv_to),
        Color32::WHITE,
    );
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, Color32::from_black_alpha(150)),
        egui::StrokeKind::Inside,
    );

    let north = rect.center_top() + Vec2::new(0.0, 11.0);
    painter.circle_filled(north, 9.0, Color32::from_black_alpha(170));
    let font = FontId::proportional(12.0);
    painter.text(north, Align2::CENTER_CENTER, "N", font, Color32::WHITE);

    // A flying camera may leave the world: the arrow waits at the edge.
    let (u, v) = window.place(data.player_m);
    let at = on_screen((u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)));
    let turn = egui::emath::Rot2::from_angle(bearing_rad(data.yaw_rad));
    let arrow = |scale: f32| {
        [(0.0, -1.0), (0.7, 0.8), (0.0, 0.4), (-0.7, 0.8)]
            .map(|(x, y)| at + turn * (Vec2::new(x, y) * ARROW_PT * scale))
    };
    // The dart is concave: two triangles, over a larger dark one that outlines it.
    for (scale, color) in [
        (1.35, Color32::from_black_alpha(200)),
        (1.0, Color32::from_rgb(235, 60, 45)),
    ] {
        let [tip, right, notch, left] = arrow(scale);
        for side in [right, left] {
            painter.add(egui::Shape::convex_polygon(
                vec![tip, side, notch],
                color,
                Stroke::NONE,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, PI};

    const WORLD: (f32, f32) = (4000.0, 4000.0);

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5
    }

    #[test]
    fn north_is_up_and_east_is_right() {
        assert_eq!(map_uv((0.0, 0.0), WORLD), (0.0, 0.0));
        assert_eq!(map_uv((4000.0, 1000.0), WORLD), (1.0, 0.25));
        let at = (2000.0, 2000.0);
        let (u, v) = map_uv(at, WORLD);
        // North is -z, east +x (`scripts/fetch_region.py`).
        let north = map_uv((at.0, at.1 - 100.0), WORLD);
        let east = map_uv((at.0 + 100.0, at.1), WORLD);
        assert!(north.0 == u && north.1 < v && east.0 > u && east.1 == v);
        let window = MapWindow::new(MinimapMode::Full, at, WORLD);
        assert!(close(window.place(at), (0.5, 0.5)));
        assert!(window.place((at.0, at.1 - 100.0)).1 < 0.5);
    }

    #[test]
    fn the_arrow_points_where_the_camera_moves() {
        for (yaw, bearing) in [
            (PI, 0.0),
            (FRAC_PI_2, FRAC_PI_2),
            (0.0, PI),
            (-FRAC_PI_2, 1.5 * PI),
        ] {
            assert!((bearing_rad(yaw) - bearing).abs() < 1e-5, "{yaw}");
        }
        for k in 0..16 {
            let yaw = k as f32 * 0.7 - 5.0;
            // The camera moves by (sin, cos) of its yaw in (x, z), which is right and down.
            let up = egui::emath::Rot2::from_angle(bearing_rad(yaw)) * Vec2::new(0.0, -1.0);
            assert!(close((up.x, up.y), (yaw.sin(), yaw.cos())), "{yaw}: {up:?}");
        }
    }

    #[test]
    fn the_local_window_follows_the_player_and_stops_at_the_edges() {
        let local = |at| MapWindow::new(MinimapMode::Local, at, WORLD);
        let uv = |w: MapWindow| w.visible_m(WORLD).map(|p| map_uv(p, WORLD));
        let w = local((1000.0, 3000.0));
        assert_eq!((w.origin_m, w.side_m), ((700.0, 2700.0), 600.0));
        assert!(close(w.place((1000.0, 3000.0)), (0.5, 0.5)));
        let [a, b] = uv(w);
        assert!(close(a, (0.175, 0.675)) && close(b, (0.325, 0.825)));
        // Near a corner the window stays inside and the player leaves its middle.
        let w = local((60.0, 3940.0));
        let [a, b] = uv(w);
        assert!(close(a, (0.0, 0.85)) && close(b, (0.15, 1.0)));
        assert!(close(w.place((60.0, 3940.0)), (0.1, 0.9)));
        // Outside the world it stops too.
        assert_eq!(local((-500.0, 9000.0)).origin_m, (0.0, 3400.0));
    }

    #[test]
    fn small_and_oblong_worlds_keep_their_shape() {
        let small = MapWindow::new(MinimapMode::Local, (10.0, 10.0), (320.0, 320.0));
        assert_eq!((small.origin_m, small.side_m), ((0.0, 0.0), 320.0));
        let world = (4000.0, 1000.0);
        let full = MapWindow::new(MinimapMode::Full, (0.0, 0.0), world);
        assert_eq!((full.origin_m, full.side_m), ((0.0, -1500.0), 4000.0));
        assert_eq!(full.visible_m(world), [(0.0, 0.0), world]);
        assert!(close(full.place((2000.0, 500.0)), (0.5, 0.5)));
    }

    #[test]
    fn it_shows_the_place_and_the_credit_until_hidden() {
        let shown = |mode| {
            let data = MinimapData {
                texture: egui::TextureId::default(),
                world_m: WORLD,
                player_m: (1234.0, 567.0),
                yaw_rad: 0.0,
                elevation_m: 89.0,
                mode,
                credit: Some("somebody"),
            };
            let ctx = Context::default();
            let mut text = String::new();
            for _ in 0..2 {
                let out = ctx.run_ui(egui::RawInput::default(), |ui| minimap(ui.ctx(), &data));
                for s in out.shapes {
                    if let egui::Shape::Text(t) = s.shape {
                        text += t.galley.text();
                    }
                }
            }
            text
        };
        let mut mode = MinimapMode::default();
        for _ in 0..2 {
            let text = shown(mode);
            for want in ["x 1234  z 567", "89 m", "somebody", "N"] {
                assert!(text.contains(want), "{want} in {text}");
            }
            mode = mode.next();
        }
        assert_eq!((mode, shown(mode).as_str()), (MinimapMode::Hidden, ""));
        assert_eq!(mode.next(), MinimapMode::Local);
    }
}
