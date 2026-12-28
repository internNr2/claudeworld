//! [`EditPacer`]: how often a chunk that is already drawn is meshed again while it keeps changing.
//!
//! Flowing water and moving soil change hundreds of chunks every tick, for good. Meshing each
//! of them again after every tick keeps all meshing threads busy forever and takes the cores
//! from the simulation, for changes of a few centimetres that nobody sees from afar. So the
//! edits of a drawn chunk wait for its next beat ([`beat_ms`]): at once near the player, up to a
//! second later in the coarsest ring. The beats of all chunks of a region fall together, so
//! neighbours change in the same frame and the region's buffers are rebuilt once per beat; the
//! regions take turns. Chunks without a mesh, streamed chunks and level changes never wait.

use cw_core::coords::ChunkPos;
use std::collections::{BTreeMap, BTreeSet};

/// Edits closer to the camera than this are meshed at once, m (what the player works on).
pub const IMMEDIATE_RADIUS_M: f64 = 20.0;
/// Time between two meshes of a changing chunk per level of detail, ms. Each divides the next, so
/// the beats of the levels of one region coincide.
const BEAT_MS: [u64; 4] = [125, 250, 500, 1000];

/// Time between two meshes of a changing chunk of level `lod` at `distance_m` from the camera, in
/// ms; 0: at once.
pub fn beat_ms(lod: u8, distance_m: f64) -> u64 {
    if distance_m < IMMEDIATE_RADIUS_M {
        0
    } else {
        BEAT_MS[usize::from(lod).min(BEAT_MS.len() - 1)]
    }
}

/// When in the beat the region `region` has its turn, ms.
fn phase_ms(region: (i32, i32, i32)) -> u64 {
    let (x, y, z) = (region.0 as u64, region.1 as u64, region.2 as u64);
    let h = x
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .wrapping_add(y.wrapping_mul(0xc2b2_ae3d_27d4_eb4f))
        .wrapping_add(z.wrapping_mul(0x1656_67b1_9e37_79f9));
    (h >> 40) % BEAT_MS[BEAT_MS.len() - 1]
}

/// Drawn chunks whose edits wait for their beat. Times are milliseconds on the caller's clock.
#[derive(Debug, Default)]
pub struct EditPacer {
    order: BTreeSet<(u64, ChunkPos)>,
    due: BTreeMap<ChunkPos, u64>,
}

impl EditPacer {
    /// Holds the chunk `pos` of `region` back until the next beat of `beat_ms` (at least 1) after
    /// `now_ms`. A chunk that waits already keeps the earlier of the two times.
    pub fn hold(&mut self, pos: ChunkPos, region: (i32, i32, i32), beat_ms: u64, now_ms: u64) {
        let beat = beat_ms.max(1);
        let phase = phase_ms(region) % beat;
        let at = now_ms + 1 + (phase + beat - (now_ms + 1) % beat) % beat;
        match self.due.get(&pos) {
            Some(&t) if t <= at => return,
            Some(&t) => {
                self.order.remove(&(t, pos));
            }
            None => {}
        }
        self.due.insert(pos, at);
        self.order.insert((at, pos));
    }

    /// Forgets `pos`: it is being meshed, or gone.
    pub fn remove(&mut self, pos: ChunkPos) {
        if let Some(t) = self.due.remove(&pos) {
            self.order.remove(&(t, pos));
        }
    }

    /// The next chunk whose beat has come at `now_ms` (`None` for `now_ms`: any chunk).
    pub fn pop_due(&mut self, now_ms: Option<u64>) -> Option<ChunkPos> {
        let &(t, pos) = self.order.first()?;
        if now_ms.is_some_and(|now| t > now) {
            return None;
        }
        self.remove(pos);
        Some(pos)
    }

    /// The waiting chunks in chunk order.
    pub fn positions(&self) -> impl Iterator<Item = ChunkPos> + '_ {
        self.due.keys().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGION: (i32, i32, i32) = (3, 0, -7);

    #[test]
    fn a_chunk_that_changes_all_the_time_is_meshed_once_per_beat() {
        let mut p = EditPacer::default();
        let pos = ChunkPos::new(12, 1, -28);
        let mut meshed = Vec::new();
        for now in 0..10_000u64 {
            p.hold(pos, REGION, beat_ms(1, 50.0), now);
            if let Some(c) = p.pop_due(Some(now)) {
                assert_eq!(c, pos);
                meshed.push(now);
            }
        }
        assert_eq!(meshed.len(), 40);
        assert!(meshed.windows(2).all(|w| w[1] - w[0] == 250));
    }

    #[test]
    fn a_single_edit_is_never_lost_and_waits_one_beat_at_most() {
        for (lod, beat) in [(0, 125), (1, 250), (2, 500), (3, 1000), (9, 1000)] {
            assert_eq!(beat_ms(lod, 100.0), beat);
            for now in [0, 1, 124, 999, 12_345] {
                let mut p = EditPacer::default();
                let pos = ChunkPos::new(1, 2, 3);
                p.hold(pos, REGION, beat, now);
                assert_eq!(p.pop_due(Some(now)), None);
                assert_eq!(p.pop_due(Some(now + beat)), Some(pos));
                assert_eq!(p.pop_due(None), None);
            }
        }
        assert_eq!(beat_ms(0, 5.0), 0, "at the player's hands: at once");
    }

    #[test]
    fn the_levels_of_a_region_share_their_beats() {
        let mut p = EditPacer::default();
        for lod in 0..4 {
            p.hold(
                ChunkPos::new(i32::from(lod), 0, 0),
                REGION,
                beat_ms(lod, 99.0),
                0,
            );
        }
        let coarsest = p.due[&ChunkPos::new(3, 0, 0)];
        for (c, t) in &p.due {
            let beat = beat_ms(c.0.x as u8, 99.0);
            assert_eq!((coarsest - t) % beat, 0);
        }
    }

    #[test]
    fn a_waiting_chunk_keeps_the_earlier_time_and_can_be_forgotten() {
        let mut p = EditPacer::default();
        let pos = ChunkPos::new(0, 0, 0);
        p.hold(pos, REGION, 1000, 0);
        p.hold(pos, REGION, 125, 0);
        let t = p.due[&pos];
        assert!(t <= 125);
        p.hold(pos, REGION, 1000, 1);
        assert_eq!(p.due[&pos], t);
        assert_eq!(p.positions().count(), 1);
        p.remove(pos);
        assert_eq!(p.pop_due(None), None);
    }
}
