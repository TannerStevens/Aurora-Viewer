//! How much geometry a place needs, remembered from one visit to the next,
//! so that the geometry arena grows behind the loading screen instead of in
//! the middle of the scene.
//!
//! A full buffer of the arena is replaced by a larger one (arena.rs), and
//! the first use of fresh video memory holds the GPU about 21 µs per MB:
//! 8 and 14 ms frames when the vertex arena went to 384 and 768 MB while a
//! busy region loaded (audit of 2026-10-13). That cost cannot be split
//! across frames, but it can be paid while nothing is shown: when the
//! agent arrives in a region (login or teleport), the arena grows at once
//! to what the region needed during the last visit, and, on a first visit,
//! to the largest need of the regions remembered; beyond three quarters of
//! use, it doubles ahead of need while the screen still covers the view.
//!
//! A first visit used to grow by doubling alone: on the walk of 2026-12-13
//! the arena went to 576 MB of vertices behind the teleport screen of a
//! region never visited, and to 1152 MB in the scene 50 s later (a 23 ms
//! frame, the GPU's first use of 1.7 GB with the skin stream), while no
//! region of the 64 remembered had needed more than 630 MB. The arena never
//! shrinks: once a heavy place is visited, it holds that much anyway.
//!
//! The need noted for a region is the arena's peak use while the agent was
//! in it, during the latest visit only (what a visit leaves behind is freed
//! after a while: a stale peak must not stay for ever). The file holds one
//! line per region, `<handle> <vertices> <indices>`, the most recent first.
//!
//! The arena did never shrink, and that held the textures down on a small
//! card: on a 3 GB card whose driver gave 2.38 GB, a visit to a crowd left
//! the viewer 2.2 GB of video memory that was not textures, the texture
//! target at its minimum and the pressure at its last step, in every place
//! visited afterwards until the viewer was restarted (tester's readings of
//! 2026-12-29). The unused end of the arena is now given back ([`Trim`])
//! when the textures are short of memory, and behind a loading or teleport
//! screen down to what the place needs.

use aurora_render::arena::{INITIAL, geometry_bytes};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Regions remembered.
const KEPT: usize = 64;
const FILE: &str = "geometry-needs.txt";

/// Elements of the arena: vertices, indices.
pub type Elements = (u32, u32);

#[derive(Default)]
pub struct GeometryNeeds {
    path: Option<PathBuf>,
    /// Most recent visit first.
    regions: Vec<(u64, Elements)>,
    /// The region the agent is in and its peak during this visit.
    current: Option<(u64, Elements)>,
    changed: bool,
}

impl GeometryNeeds {
    /// The needs remembered in `dir` (none when the file is missing or
    /// unreadable: a first visit everywhere).
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(FILE);
        let regions = std::fs::read_to_string(&path).map(|text| parse(&text)).unwrap_or_default();
        GeometryNeeds {
            path: Some(path),
            regions,
            current: None,
            changed: false,
        }
    }

    /// What the arena should hold now, if more than `capacity`: the need
    /// of `region` from its last visit, or for a region not remembered the
    /// largest need remembered, with an eighth to spare, and, beyond a use
    /// of three quarters, twice the capacity. Only behind a loading or
    /// teleport screen (`covered`): elsewhere the arena grows when full, as
    /// before. None when nothing has to grow.
    pub fn wanted(&self, region: u64, used: Elements, capacity: Elements, covered: bool) -> Option<Elements> {
        if !covered {
            return None;
        }
        let remembered = self.remembered(region);
        let one = |remembered: u32, used: u32, capacity: u32| {
            let ahead = if used > capacity / 4 * 3 { capacity.saturating_mul(2) } else { 0 };
            remembered.max(ahead)
        };
        let want = (one(remembered.0, used.0, capacity.0), one(remembered.1, used.1, capacity.1));
        (want.0 > capacity.0 || want.1 > capacity.1).then_some(want)
    }

    /// The need of `region` from its last visit, or for a region not
    /// remembered the largest need remembered, with an eighth to spare.
    pub fn remembered(&self, region: u64) -> Elements {
        let known = self
            .regions
            .iter()
            .find(|(h, _)| *h == region)
            .map(|(_, n)| *n)
            .unwrap_or_else(|| self.largest());
        (known.0.saturating_add(known.0 / 8), known.1.saturating_add(known.1 / 8))
    }

    /// The largest need of the regions remembered, vertices and indices
    /// apart: what a place never visited is taken to need, as heavy as the
    /// heaviest of the latest visits.
    fn largest(&self) -> Elements {
        self.regions.iter().fold((0, 0), |(v, i), (_, (nv, ni))| (v.max(*nv), i.max(*ni)))
    }

    /// The arena's use this frame, the agent being in `region`: a new
    /// region ends the visit of the one before (its peak is kept).
    pub fn note(&mut self, region: u64, used: Elements) {
        match &mut self.current {
            Some((h, peak)) if *h == region => {
                *peak = (peak.0.max(used.0), peak.1.max(used.1));
            }
            _ => {
                self.end_visit();
                self.current = Some((region, used));
            }
        }
    }

    /// Keep the peak of the visit in progress, as the region's need.
    fn end_visit(&mut self) {
        let Some((region, peak)) = self.current.take() else {
            return;
        };
        if peak == (0, 0) {
            return;
        }
        self.regions.retain(|(h, _)| *h != region);
        self.regions.insert(0, (region, peak));
        self.regions.truncate(KEPT);
        self.changed = true;
    }

    /// Write the file if a visit ended since the last write (with the
    /// visit in progress counted as ended: at the end of the session, when
    /// it is written before this returns; otherwise by a thread of its own).
    pub fn save(&mut self, end_of_session: bool) {
        if end_of_session {
            self.end_visit();
        }
        if !std::mem::replace(&mut self.changed, false) {
            return;
        }
        let Some(path) = self.path.clone() else {
            return;
        };
        let text = format(&self.regions);
        let write = move || {
            if let Err(e) = crate::atomic_file::write(&path, text.as_bytes()) {
                log::warn!("geometry needs: {} not written: {e}", path.display());
            }
        };
        // (during the session, off the frame: a disk can hold a write)
        if end_of_session {
            write();
        } else if let Err(e) = std::thread::Builder::new().name("aurora-geometry-needs".into()).spawn(write) {
            log::warn!("geometry needs not written: {e}");
        }
    }

    /// A visit ended and the file is behind.
    pub fn unsaved(&self) -> bool {
        self.changed
    }
}

impl Drop for GeometryNeeds {
    /// The session ends (however the viewer closes): the visit in progress
    /// is kept.
    fn drop(&mut self) {
        self.save(true);
    }
}

/// The texture pressure step from which the textures are short of video
/// memory: they are lowered under their size on screen (texture_budget.rs).
const TEXTURES_SHORT: u8 = 2;

pub fn textures_short(texture_step: u8) -> bool {
    texture_step >= TEXTURES_SHORT
}

/// A compaction of the arena (aurora-render, arena/compact.rs) waits this
/// long with the arena neither growing nor filling: a place that is still
/// loading takes the room back at once (the arena given back at login was
/// grown again three seconds later).
const COMPACT_HOLD: Duration = Duration::from_secs(5);
/// Between two compactions: each one makes new buffers, whose first use
/// holds the GPU like a growth does, and builds the ray tracer's levels
/// again.
const COMPACT_EVERY: Duration = Duration::from_secs(30);
/// A compaction gives back at least this much, and a quarter of the arena:
/// the old buffers and the new ones are both held until the GPU has
/// copied. (Half of it left a crowd's arena at 688 MB for 330 MB in use
/// once the camera had settled, and the textures 350 MB short.)
const COMPACT_LEAST: u64 = 64 << 20;

/// Whether buffers of `after` bytes in place of those of `held` bytes are
/// worth a compaction.
pub fn worth_compacting(after: u64, held: u64) -> bool {
    after <= held / 4 * 3 && held - after >= COMPACT_LEAST
}

/// `AURORA_GEOMETRY_COMPACT=<seconds>`: a compaction every so many seconds
/// whatever it gives back (soak tests: the demo never lacks video memory);
/// 0 for none at all.
fn forced_compaction(value: Option<&str>) -> Option<Duration> {
    value?.trim().parse::<f32>().ok().filter(|s| *s >= 0.0).map(Duration::from_secs_f32)
}

/// When the arena is compacted: once it has held at least twice what it
/// uses for [`COMPACT_HOLD`], while the textures are short of video memory.
#[derive(Default)]
pub struct Compact {
    /// Since when a compaction is worth it, and what was in use then.
    since: Option<(Instant, Elements)>,
    last: Option<Instant>,
    capacity: Elements,
    /// [`forced_compaction`].
    forced: Option<Duration>,
}

impl Compact {
    /// With `AURORA_GEOMETRY_COMPACT`'s value ([`forced_compaction`]).
    pub fn forced(value: Option<&str>) -> Self {
        Self {
            forced: forced_compaction(value),
            ..Self::default()
        }
    }

    pub fn is_forced(&self) -> bool {
        self.forced.is_some()
    }

    /// The compaction that was due at `now` was refused: nothing was made,
    /// so the next one does not wait [`COMPACT_EVERY`], only the hold
    /// again. (On the grid, one refused in a crowd three seconds before a
    /// teleport put off the one after it by half a minute.)
    pub fn refused(&mut self, now: Instant) {
        if self.forced.is_none() {
            self.last = now.checked_sub(COMPACT_EVERY);
        }
    }

    /// Whether to try a compaction now: `used` and `capacity` are the
    /// arena's, `short` whether the textures are short of video memory with
    /// the window in front.
    pub fn due(&mut self, now: Instant, used: Elements, capacity: Elements, short: bool) -> bool {
        if let Some(every) = self.forced {
            if every.is_zero() || self.last.is_some_and(|at| now < at + every) {
                return false;
            }
            self.last = Some(now);
            return true;
        }
        if capacity != self.capacity {
            // grown (or compacted): what was seen before says nothing now
            self.capacity = capacity;
            self.since = None;
        }
        let keep = |used: u32, initial: u32| used.saturating_add(used / 4).max(initial);
        let after = geometry_bytes(keep(used.0, INITIAL.0).min(capacity.0), keep(used.1, INITIAL.1).min(capacity.1));
        let waits = self.last.is_some_and(|at| now < at + COMPACT_EVERY);
        if !short || waits || !worth_compacting(after, geometry_bytes(capacity.0, capacity.1)) {
            self.since = None;
            return false;
        }
        let (since, then) = *self.since.get_or_insert((now, used));
        // (filling: more than a sixteenth over what it held)
        let filling = |used: u32, then: u32| used > then.saturating_add(then / 16).saturating_add(1 << 16);
        if filling(used.0, then.0) || filling(used.1, then.1) {
            self.since = Some((now, used));
            return false;
        }
        if now < since + COMPACT_HOLD {
            return false;
        }
        self.since = None;
        self.last = Some(now);
        true
    }
}

fn parse(text: &str) -> Vec<(u64, Elements)> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace().map(str::parse::<u64>);
            let (Some(Ok(h)), Some(Ok(v)), Some(Ok(i))) = (parts.next(), parts.next(), parts.next()) else {
                return None;
            };
            Some((h, (u32::try_from(v).ok()?, u32::try_from(i).ok()?)))
        })
        .take(KEPT)
        .collect()
}

fn format(regions: &[(u64, Elements)]) -> String {
    regions.iter().map(|(h, (v, i))| format!("{h} {v} {i}\n")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: u32 = 1 << 20;

    #[test]
    fn nothing_grows_ahead_outside_a_covered_screen() {
        let mut n = GeometryNeeds::default();
        n.regions = vec![(7, (100 * M, 300 * M))];
        assert_eq!(n.wanted(7, (M, M), (2 * M, 8 * M), false), None);
        assert_eq!(n.wanted(7, (M, M), (2 * M, 8 * M), true), Some((112 * M + M / 2, 337 * M + M / 2)));
    }

    #[test]
    fn a_first_visit_doubles_beyond_three_quarters() {
        let n = GeometryNeeds::default();
        assert_eq!(n.wanted(1, (M, M), (2 * M, 8 * M), true), None);
        // vertices three quarters full: twice the vertices, indices as they are
        assert_eq!(n.wanted(1, (2 * M - 1, M), (2 * M, 8 * M), true), Some((4 * M, 0)));
        // a remembered need below the capacity changes nothing
        let mut n = GeometryNeeds::default();
        n.regions = vec![(1, (M, M))];
        assert_eq!(n.wanted(1, (0, 0), (2 * M, 8 * M), true), None);
    }

    #[test]
    fn a_first_visit_takes_the_largest_need_remembered() {
        let mut n = GeometryNeeds::default();
        n.regions = vec![(1, (40 * M, 8 * M)), (2, (16 * M, 24 * M))];
        // never visited: the largest of each, an eighth to spare
        assert_eq!(n.wanted(3, (0, 0), (2 * M, 8 * M), true), Some((45 * M, 27 * M)));
        // remembered: its own need, even below the largest
        assert_eq!(n.wanted(2, (0, 0), (2 * M, 8 * M), true), Some((18 * M, 27 * M)));
        // an arena already as large changes nothing
        assert_eq!(n.wanted(3, (0, 0), (64 * M, 32 * M), true), None);
        // and still nothing outside a covered screen
        assert_eq!(n.wanted(3, (0, 0), (2 * M, 8 * M), false), None);
    }

    #[test]
    fn the_peak_of_the_latest_visit_is_the_need() {
        let mut n = GeometryNeeds::default();
        n.note(1, (10, 20));
        n.note(1, (30, 5));
        assert!(!n.unsaved());
        // to another region: the first visit ends with its peak
        n.note(2, (4, 4));
        assert_eq!(n.regions, [(1, (30, 20))]);
        assert!(n.unsaved());
        // back: a smaller visit replaces the bigger one, and comes first
        n.note(1, (8, 8));
        n.note(3, (0, 0));
        assert_eq!(n.regions, [(1, (8, 8)), (2, (4, 4))]);
        // an empty visit is not kept
        n.note(4, (1, 1));
        assert_eq!(n.regions.len(), 2);
    }

    #[test]
    fn a_compaction_waits_for_a_still_arena_twice_too_large() {
        let s = Duration::from_secs;
        let t0 = Instant::now();
        let capacity = (40 * M, 120 * M);
        let used = (2 * M, 6 * M);
        let mut c = Compact::default();
        // not while the textures have room, nor before the hold is over
        assert!(!c.due(t0, used, capacity, false));
        assert!(!c.due(t0, used, capacity, true));
        assert!(!c.due(t0 + s(4), used, capacity, true));
        // the arena fills: the wait starts again
        assert!(!c.due(t0 + s(5), (4 * M, 6 * M), capacity, true));
        assert!(!c.due(t0 + s(9), (4 * M, 6 * M), capacity, true));
        assert!(c.due(t0 + s(10), (4 * M, 6 * M), capacity, true));
        // then not again for a while
        assert!(!c.due(t0 + s(20), used, capacity, true));
        // (unless it was refused: only the hold again)
        let mut refused = Compact::default();
        assert!(!refused.due(t0 + s(100), used, capacity, true));
        assert!(refused.due(t0 + s(105), used, capacity, true));
        refused.refused(t0 + s(105));
        assert!(!refused.due(t0 + s(106), used, capacity, true));
        assert!(refused.due(t0 + s(111), used, capacity, true));
        assert!(!c.due(t0 + s(41), used, capacity, true));
        assert!(c.due(t0 + s(46), used, capacity, true));
        // an arena that grew is looked at afresh, and one that would not
        // give a quarter back is left alone (two thirds full, with the room
        // a compaction leaves)
        let mut c = Compact::default();
        assert!(!c.due(t0, used, capacity, true));
        assert!(!c.due(t0 + s(5), used, (80 * M, 120 * M), true));
        assert!(c.due(t0 + s(10), used, (80 * M, 120 * M), true));
        let mut c = Compact::default();
        assert!(!c.due(t0, (26 * M, 78 * M), capacity, true));
        assert!(!c.due(t0 + s(60), (26 * M, 78 * M), capacity, true));
        // (half full, it gives the quarter back)
        let mut c = Compact::default();
        assert!(!c.due(t0, (20 * M, 60 * M), capacity, true));
        assert!(c.due(t0 + s(60), (20 * M, 60 * M), capacity, true));
    }

    #[test]
    fn a_compaction_is_worth_a_quarter_of_the_arena_and_64_megabytes() {
        let mb = |n: u64| n << 20;
        assert!(worth_compacting(mb(100), mb(1660)));
        assert!(worth_compacting(mb(1245), mb(1660)));
        assert!(!worth_compacting(mb(1246), mb(1660)));
        assert!(worth_compacting(mb(412), mb(688)));
        assert!(!worth_compacting(mb(30), mb(88)));
        assert!(worth_compacting(mb(24), mb(88)));
    }

    #[test]
    fn a_forced_compaction_comes_on_its_own_clock() {
        let s = Duration::from_secs;
        assert_eq!(forced_compaction(None), None);
        assert_eq!(forced_compaction(Some("x")), None);
        assert_eq!(forced_compaction(Some(" 2 ")), Some(s(2)));
        let t0 = Instant::now();
        let mut c = Compact::forced(Some("2"));
        assert!(c.due(t0, (0, 0), (M, M), false));
        assert!(!c.due(t0 + s(1), (0, 0), (M, M), false));
        assert!(c.due(t0 + s(2), (0, 0), (M, M), false));
        // 0: never, even when the textures are short
        let mut c = Compact::forced(Some("0"));
        assert!(!c.due(t0 + s(60), (M, M), (40 * M, 120 * M), true));
    }
}
