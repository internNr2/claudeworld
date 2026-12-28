//! [`LodFades`]: chunks that change their level of detail, arrive or leave are cross-faded over
//! [`FADE_S`] instead of swapped in one frame.
//!
//! While a chunk fades, its old mesh (*outgoing*) and its new one (*incoming*) are both drawn, each
//! through a screen-door pattern (`fs_fade` in smooth_terrain.wgsl). The two patterns are
//! complementary: every pixel shows exactly one of them, so there is neither a hole nor a blend
//! of two surfaces, and the temporal upscaler integrates the pattern. The state here only says
//! which chunks fade, since when and out of what; `M` is whatever draws the outgoing mesh, and it
//! is released as soon as the fade is over. All other chunks draw as if this did not exist.

use cw_core::coords::ChunkPos;
use std::collections::BTreeMap;

/// Duration of a cross-fade, s.
pub const FADE_S: f64 = 0.35;

#[derive(Debug)]
struct Fade<M> {
    started_s: f64,
    /// What the chunk showed before; `None`: nothing (the far terrain below shows through).
    outgoing: Option<M>,
}

impl<M> Fade<M> {
    fn progress(&self, now_s: f64) -> f64 {
        ((now_s - self.started_s) / FADE_S).clamp(0.0, 1.0)
    }
}

/// The chunks that are fading. Times are seconds on the caller's clock, which must not go back.
#[derive(Debug)]
pub struct LodFades<M> {
    active: BTreeMap<ChunkPos, Fade<M>>,
}

impl<M> Default for LodFades<M> {
    fn default() -> Self {
        Self {
            active: BTreeMap::new(),
        }
    }
}

impl<M> LodFades<M> {
    /// Chunk `pos` shows another level of detail from now on; `outgoing` is what it showed. In the
    /// first half of a fade the old mesh still dominates: it stays and only the incoming one is
    /// replaced; later, what was coming in goes out. A chunk that is just arriving goes on.
    pub fn swap(&mut self, pos: ChunkPos, outgoing: M, now_s: f64) {
        if let Some(f) = self.active.get(&pos)
            && (f.outgoing.is_none() || f.progress(now_s) < 0.5)
        {
            return;
        }
        self.active.insert(
            pos,
            Fade {
                started_s: now_s,
                outgoing: Some(outgoing),
            },
        );
    }

    /// Chunk `pos` shows a mesh for the first time.
    pub fn appear(&mut self, pos: ChunkPos, now_s: f64) {
        self.active.insert(
            pos,
            Fade {
                started_s: now_s,
                outgoing: None,
            },
        );
    }

    /// Chunk `pos` was unloaded; `outgoing` is what it showed. One that had not fully arrived
    /// leaves from where it was.
    pub fn vanish(&mut self, pos: ChunkPos, outgoing: M, now_s: f64) {
        let shown = self.active.get(&pos).map_or(1.0, |f| f.progress(now_s));
        self.active.insert(
            pos,
            Fade {
                started_s: now_s - (1.0 - shown) * FADE_S,
                outgoing: Some(outgoing),
            },
        );
    }

    /// Ends the fade of `pos` now, if there is one.
    pub fn forget(&mut self, pos: ChunkPos) {
        self.active.remove(&pos);
    }

    /// Drops the fades that are over, and with them their outgoing meshes.
    pub fn expire(&mut self, now_s: f64) {
        self.active.retain(|_, f| f.progress(now_s) < 1.0);
    }

    /// Whether `pos` is fading.
    pub fn contains(&self, pos: ChunkPos) -> bool {
        self.active.contains_key(&pos)
    }

    /// Whether nothing fades.
    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }

    /// The fading chunks in chunk order: how far the incoming mesh is shown (0..1) and the
    /// outgoing one, which shows the rest.
    pub fn iter(&self, now_s: f64) -> impl Iterator<Item = (ChunkPos, f64, Option<&M>)> {
        self.active
            .iter()
            .map(move |(&pos, f)| (pos, f.progress(now_s), f.outgoing.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    const POS: ChunkPos = ChunkPos(cw_core::glam::IVec3::new(4, 1, -7));

    /// `(progress, outgoing)` of the only fade.
    fn state(f: &LodFades<Rc<u8>>, now_s: f64) -> Option<(f64, Option<u8>)> {
        f.iter(now_s).next().map(|(_, a, m)| (a, m.map(|m| **m)))
    }

    #[test]
    fn the_outgoing_mesh_lives_exactly_as_long_as_its_fade() {
        let mut f = LodFades::default();
        let mesh = Rc::new(2);
        f.swap(POS, Rc::clone(&mesh), 10.0);
        let mut last = -1.0;
        for frame in 0..21 {
            // 60 Hz up to just before the end.
            let now = 10.0 + f64::from(frame) / 60.0;
            f.expire(now);
            let (a, out) = state(&f, now).expect("fading");
            assert_eq!(out, Some(2), "frame {frame}: the old mesh is still there");
            assert!(a > last && a < 1.0);
            assert_eq!(Rc::strong_count(&mesh), 2);
            last = a;
        }
        f.expire(10.0 + FADE_S + 1.0e-6);
        assert!(f.is_empty() && !f.contains(POS));
        assert_eq!(Rc::strong_count(&mesh), 1, "nothing keeps the old mesh");
    }

    #[test]
    fn a_level_change_during_a_fade_keeps_what_is_mostly_shown() {
        let mut f = LodFades::default();
        f.swap(POS, Rc::new(2), 0.0);
        // Early: level 2 still dominates and goes on fading out.
        f.swap(POS, Rc::new(1), 0.3 * FADE_S);
        let (a, out) = state(&f, 0.3 * FADE_S).expect("fading");
        assert!((a - 0.3).abs() < 1.0e-9);
        assert_eq!(out, Some(2));
        // Late: level 1 dominates, now it goes out.
        f.swap(POS, Rc::new(1), 0.8 * FADE_S);
        assert_eq!(state(&f, 0.8 * FADE_S), Some((0.0, Some(1))));
        assert_eq!(f.iter(0.0).count(), 1);
    }

    #[test]
    fn an_arriving_chunk_fades_in_alone_and_is_not_restarted_by_its_full_level() {
        let mut f = LodFades::default();
        f.appear(POS, 0.0);
        f.swap(POS, Rc::new(2), 0.9 * FADE_S);
        let (a, out) = state(&f, 0.9 * FADE_S).expect("fading");
        assert!((a - 0.9).abs() < 1.0e-9);
        assert_eq!(out, None);
        f.expire(FADE_S);
        assert!(f.is_empty());
    }

    #[test]
    fn a_leaving_chunk_fades_out_from_what_was_shown() {
        let mut f = LodFades::default();
        f.vanish(POS, Rc::new(3), 5.0);
        assert_eq!(state(&f, 5.0), Some((0.0, Some(3))));
        // It had arrived to a quarter only: a quarter is left to fade out.
        let mut f = LodFades::default();
        f.appear(POS, 0.0);
        f.vanish(POS, Rc::new(3), 0.25 * FADE_S);
        let (a, _) = state(&f, 0.25 * FADE_S).expect("fading");
        assert!((1.0 - a - 0.25).abs() < 1.0e-9);
        f.forget(POS);
        assert!(f.is_empty());
    }

    #[test]
    fn many_fades_leave_nothing_behind() {
        let mut f = LodFades::default();
        let mesh = Rc::new(0);
        for step in 0..2000 {
            let now = f64::from(step) / 60.0;
            let pos = ChunkPos::new(step * 7 % 50, 0, step * 13 % 50);
            match step % 4 {
                0 => f.appear(pos, now),
                1 => f.vanish(pos, Rc::clone(&mesh), now),
                _ => f.swap(pos, Rc::clone(&mesh), now),
            }
            f.expire(now);
            assert!(
                f.iter(now).count() <= 22,
                "at most one fade per frame of its time"
            );
        }
        f.expire(1.0e9);
        assert_eq!(Rc::strong_count(&mesh), 1);
    }
}
