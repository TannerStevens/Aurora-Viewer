//! Compaction of the geometry arena: the live meshes slid down over the
//! holes into new, smaller buffers, so that the arena's size follows its
//! use.
//!
//! The arena only grew, and a mesh never moved once placed. A visit to a
//! crowd left it at the crowd's size for the session: on the grid, with a
//! 2.8 GB video memory budget, it held 1,663 MB for 63 MB of meshes a
//! minute after a teleport away, the texture target stayed at its minimum
//! and every texture at its lowest level (readings of 2026-12-29).
//! Releasing the unused end alone gave nothing back: the meshes of the
//! place one arrives in are placed while the arena is still full of the
//! place one left, near its end.
//!
//! The arena keeps no list of its meshes, only its free ranges. What is
//! live in a stream is the rest: runs of meshes between holes. Each run
//! moves down by the free room before it ([`StreamMap`]); the order is kept
//! and neighbours stay neighbours, so one copy moves a whole run. Holes
//! smaller than a threshold stay inside their run, as free ranges of the
//! new buffer: a copy command costs its own barrier on Vulkan and its
//! validation on the render thread, and a region leaves thousands of small
//! holes.
//!
//! Everything that remembers where a mesh is must follow, in the same
//! frame. Two kinds of holders exist:
//! - owners hold a [`MeshAlloc`] and will free it (a geometry level, a
//!   terrain chunk, the water...);
//! - views are copies of an offset that draw or that a shader reads, and
//!   free nothing: the face table of the GPU culling ([`CullFace`]), the
//!   first vertex of a system avatar's part in its record (`anim[0]` with
//!   `LIP_SYNC`), and in the viewer the draw commands of each object.
//!
//! Before anything moves, the owners must cover the live ranges exactly
//! ([`GeometryArena::audit`]) and every view must lie inside an owner
//! ([`Owners`]). An owner or a view that was not told would draw another
//! mesh after the move, or free one: on any mismatch nothing moves.

use super::*;
use crate::types::flags::LIP_SYNC;

/// Copies of one compaction at the most, per stream: beyond, only the
/// largest holes end a run. On the grid, the 13,567 meshes of a place just
/// left took 3,708 copies in all, 12 ms here and one frame of 52 ms.
const MAX_RUNS: usize = 2048;
/// Holes smaller than this many elements stay inside their run at first.
const MERGE_FIRST: u32 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Run {
    old: u32,
    len: u32,
    new: u32,
}

/// Where the elements of one stream go: its live runs, old place and new.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamMap {
    runs: Vec<Run>,
    /// Free ranges kept inside the runs, at their new place.
    holes: Vec<(u32, u32)>,
    /// Elements the runs take: where the free tail starts afterwards.
    end: u32,
}

/// The live ranges of an allocator, in order: what its free ranges leave.
fn live_segments(ranges: &RangeAllocator) -> Vec<(u32, u32)> {
    let mut out = Vec::with_capacity(ranges.free.len() + 1);
    let mut cursor = 0;
    for (&off, &len) in &ranges.free {
        if off > cursor {
            out.push((cursor, off - cursor));
        }
        cursor = off + len;
    }
    if ranges.capacity > cursor {
        out.push((cursor, ranges.capacity - cursor));
    }
    out
}

impl StreamMap {
    /// Runs of `segments` (live ranges in order): a new run starts at each
    /// segment marked in `split`, the others join the run before them
    /// across their hole, which stays free.
    fn joined(segments: &[(u32, u32)], split: &[bool]) -> Self {
        let mut map = Self::default();
        for (&(start, len), &split) in segments.iter().zip(split) {
            match map.runs.last_mut() {
                Some(run) if !split => {
                    let gap = start - (run.old + run.len);
                    if gap > 0 {
                        map.holes.push((run.new + run.len, gap));
                    }
                    run.len += gap + len;
                    map.end += gap + len;
                }
                _ => {
                    map.runs.push(Run {
                        old: start,
                        len,
                        new: map.end,
                    });
                    map.end += len;
                }
            }
        }
        map
    }

    /// The map of an allocator: a run ends at each hole of [`MERGE_FIRST`]
    /// elements or more, and when that makes more than [`MAX_RUNS`] runs,
    /// only at the largest holes.
    fn plan(ranges: &RangeAllocator) -> Self {
        let segments = live_segments(ranges);
        let mut split = vec![false; segments.len()];
        // (hole before segment i, i)
        let mut holes: Vec<(u32, usize)> = segments
            .windows(2)
            .enumerate()
            .map(|(i, pair)| (pair[1].0 - (pair[0].0 + pair[0].1), i + 1))
            .filter(|&(hole, _)| hole >= MERGE_FIRST)
            .collect();
        if holes.len() >= MAX_RUNS {
            holes.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            holes.truncate(MAX_RUNS - 1);
        }
        for (_, i) in holes {
            split[i] = true;
        }
        Self::joined(&segments, &split)
    }

    fn run_of(&self, old: u32) -> Option<&Run> {
        let i = self.runs.partition_point(|r| r.old <= old).checked_sub(1)?;
        let run = &self.runs[i];
        (old - run.old < run.len).then_some(run)
    }

    /// The new place of element `old`, None outside the live runs.
    pub fn get(&self, old: u32) -> Option<u32> {
        self.run_of(old).map(|run| run.new + (old - run.old))
    }

    /// The new start of the range of `len` elements at `old`, None unless
    /// one run holds all of it.
    pub fn range(&self, old: u32, len: u32) -> Option<u32> {
        let run = self.run_of(old)?;
        (old - run.old + len <= run.len).then(|| run.new + (old - run.old))
    }

    pub fn runs(&self) -> usize {
        self.runs.len()
    }

    /// Whether anything moves.
    fn moves(&self) -> bool {
        self.runs.iter().any(|r| r.old != r.new)
    }
}

/// Where every mesh of the arena goes in a compaction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Relocation {
    pub vertices: StreamMap,
    pub indices: StreamMap,
}

impl Relocation {
    /// The new placement of a mesh, None when the arena does not hold it
    /// whole (the audits rule that out before a move). An empty mesh holds
    /// no range and stays as it is.
    pub fn mesh(&self, m: MeshAlloc) -> Option<MeshAlloc> {
        if m.vertex_count == 0 || m.index_count == 0 {
            return Some(m);
        }
        Some(MeshAlloc {
            vertex_offset: self.vertices.range(m.vertex_offset, m.vertex_count)?,
            index_offset: self.indices.range(m.index_offset, m.index_alloc_len())?,
            ..m
        })
    }

    /// The new first index and base vertex of a draw.
    pub fn draw(&self, first_index: u32, base_vertex: i32) -> Option<(u32, i32)> {
        let vertex = self.vertices.get(u32::try_from(base_vertex).ok()?)?;
        Some((self.indices.get(first_index)?, i32::try_from(vertex).ok()?))
    }
}

/// The placements the owners reported, checked to cover the arena's live
/// ranges exactly: what a view is checked against.
#[derive(Debug, Default)]
pub struct Owners {
    /// (start, length), sorted, disjoint.
    vertices: Vec<(u32, u32)>,
    indices: Vec<(u32, u32)>,
}

fn holder(ranges: &[(u32, u32)], at: u32) -> Option<(u32, u32)> {
    let i = ranges.partition_point(|&(start, _)| start <= at).checked_sub(1)?;
    let (start, len) = ranges[i];
    (at - start < len).then_some((start, len))
}

impl Owners {
    /// Whether one owner holds the `index_count` indices at `first_index`,
    /// and one the vertex at `base_vertex`.
    pub fn holds_draw(&self, first_index: u32, index_count: u32, base_vertex: i32) -> bool {
        let Ok(vertex) = u32::try_from(base_vertex) else {
            return false;
        };
        holder(&self.indices, first_index).is_some_and(|(start, len)| first_index - start + index_count <= len)
            && holder(&self.vertices, vertex).is_some()
    }

    pub fn holds_vertex(&self, vertex: u32) -> bool {
        holder(&self.vertices, vertex).is_some()
    }
}

/// The ranges of one stream sorted, or what is wrong with them: two owners
/// on the same elements, an owner on free elements, or elements in use
/// that no owner reported.
fn audited(what: &str, mut ranges: Vec<(u32, u32)>, allocator: &RangeAllocator) -> Result<Vec<(u32, u32)>, String> {
    ranges.sort_unstable();
    let mut held = 0u64;
    let mut reached = 0u64;
    for &(start, len) in &ranges {
        let end = u64::from(start) + u64::from(len);
        if u64::from(start) < reached {
            return Err(format!("two owners hold {what} {start}"));
        }
        if end > u64::from(allocator.capacity) {
            return Err(format!(
                "an owner holds {what} {start}..{end}, past the arena's {}",
                allocator.capacity
            ));
        }
        // the free range that starts before the end of this one must stop before it starts
        if let Some((&off, &flen)) = allocator.free.range(..end as u32).next_back()
            && off + flen > start
        {
            return Err(format!("an owner holds {what} {start}..{end}, free from {off}"));
        }
        held += u64::from(len);
        reached = end;
    }
    if held != u64::from(allocator.used) {
        return Err(format!(
            "the owners hold {held} {what} in {} ranges, the arena has {} in use",
            ranges.len(),
            allocator.used
        ));
    }
    Ok(ranges)
}

/// A compaction worked out and not yet done ([`GeometryArena::compact`]).
#[derive(Debug)]
pub struct Compaction {
    pub map: Relocation,
    /// The new capacities.
    vertices: u32,
    indices: u32,
    /// The allocators it was worked out from: (capacity, used) of each.
    from: [(u32, u32); 2],
}

impl Compaction {
    /// Bytes of the buffers afterwards.
    pub fn bytes(&self) -> u64 {
        geometry_bytes(self.vertices, self.indices)
    }

    /// Copies it takes: one per run, three buffers.
    pub fn copies(&self) -> usize {
        self.map.vertices.runs() * 2 + self.map.indices.runs()
    }
}

/// Capacity after a compaction for elements ending at `end`: a quarter
/// more, at least `floor` and the first size, in whole megabytes of
/// elements, and never more than now.
fn compact_capacity(old: u32, end: u32, floor: u32, initial: u32) -> u32 {
    const STEP: u32 = 1 << 20;
    let keep = end.saturating_add(end / 4).max(floor).max(initial);
    keep.div_ceil(STEP).saturating_mul(STEP).min(old)
}

impl RangeAllocator {
    /// The allocator after `map`: the holes it kept, and one free tail.
    fn compacted(&self, map: &StreamMap, capacity: u32) -> Self {
        let mut a = Self {
            free: BTreeMap::new(),
            by_len: BTreeSet::new(),
            capacity,
            used: self.used,
        };
        for &(off, len) in &map.holes {
            a.insert_free(off, len);
        }
        if capacity > map.end {
            a.insert_free(map.end, capacity - map.end);
        }
        a
    }
}

impl GeometryArena {
    /// Counts the compactions done: what holds offsets of an earlier one
    /// must not use them (the ray tracer, rt_shadows.rs).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Changes whenever a buffer is replaced, by a growth or a compaction:
    /// what was built from the buffers is built again (the ray tracer's
    /// bottom levels). A number, where the buffers' handles kept the old
    /// ones alive until the next frame traced, a loading screen later.
    pub fn buffers_key(&self) -> u64 {
        self.replaced
    }

    /// The owners' placements, if they cover the live ranges exactly:
    /// pairwise apart, none on free elements, none missing. Empty meshes
    /// hold no range.
    pub fn audit(&self, owners: &[MeshAlloc]) -> Result<Owners, String> {
        let live = owners.iter().filter(|m| m.vertex_count > 0 && m.index_count > 0);
        let vertices = live.clone().map(|m| (m.vertex_offset, m.vertex_count)).collect();
        let indices = live.map(|m| (m.index_offset, m.index_alloc_len())).collect();
        Ok(Owners {
            vertices: audited("vertices", vertices, &self.vertices)?,
            indices: audited("indices", indices, &self.indices)?,
        })
    }

    /// The compaction of the arena as it is now, keeping at least `floor`
    /// (vertices, indices) of capacity. None when it cannot be done now (a
    /// growth is backing off, or one stream waits for the other after a
    /// split growth) or would move and give back nothing.
    pub fn plan_compaction(&self, floor: (u32, u32)) -> Option<Compaction> {
        let old = self.vertices.capacity();
        let whole = self.vertex_buffer.size() == u64::from(old) * VERTEX_SIZE && self.skin_buffer.size() == u64::from(old) * SKIN_SIZE;
        if !whole || !self.backoff.ready(Instant::now()) {
            return None;
        }
        let map = Relocation {
            vertices: StreamMap::plan(&self.vertices),
            indices: StreamMap::plan(&self.indices),
        };
        let plan = Compaction {
            vertices: compact_capacity(old, map.vertices.end, floor.0, VERTICES.initial),
            indices: compact_capacity(self.indices.capacity(), map.indices.end, floor.1 & !1, INDICES.initial),
            from: [(old, self.vertices.used()), (self.indices.capacity(), self.indices.used())],
            map,
        };
        if plan.bytes() >= self.bytes() && !plan.map.vertices.moves() && !plan.map.indices.moves() {
            return None;
        }
        // wgpu checks a copy when its encoder is finished: on the render
        // thread, a frame later, once every holder already points into the
        // new buffers. Nothing may be wrong with one by then.
        let sound = |map: &StreamMap, from: u32, to: u32, even: bool| {
            map.end <= to
                && map.runs.iter().all(|r| {
                    r.len > 0
                        && u64::from(r.old) + u64::from(r.len) <= u64::from(from)
                        && u64::from(r.new) + u64::from(r.len) <= u64::from(to)
                        && r.new <= r.old
                        && (!even || (r.old | r.new | r.len) & 1 == 0)
                })
        };
        if !sound(&plan.map.vertices, old, plan.vertices, false)
            || !sound(&plan.map.indices, self.indices.capacity(), plan.indices, true)
            || plan.indices & 1 != 0
        {
            log::error!("geometry compaction: a run does not fit its buffers, nothing moves");
            return None;
        }
        Some(plan)
    }

    /// Do `plan`: new buffers, each run copied to its new place after the
    /// writes and staged uploads already recorded for the old ones, and the
    /// allocators rebuilt. Every owner and view must then follow
    /// `plan.map`, before anything else uses the arena. When a buffer
    /// cannot be made nothing has changed. Returns the bytes given back.
    pub fn compact(
        &mut self,
        device: &wgpu::Device,
        writes: &mut GpuWrites,
        uploads: &mut UploadQueue,
        plan: &Compaction,
    ) -> Result<u64, String> {
        let now = [
            (self.vertices.capacity(), self.vertices.used()),
            (self.indices.capacity(), self.indices.used()),
        ];
        if now != plan.from {
            return Err("the arena changed since the compaction was worked out".into());
        }
        let before = self.bytes();
        let vb = Self::try_make(
            device,
            "vertex arena",
            u64::from(plan.vertices) * VERTEX_SIZE,
            wgpu::BufferUsages::VERTEX,
        )?;
        let sb = Self::try_make(
            device,
            "skin arena",
            u64::from(plan.vertices) * SKIN_SIZE,
            wgpu::BufferUsages::VERTEX,
        )?;
        let ib = Self::try_make(device, "index arena", u64::from(plan.indices) * 2, wgpu::BufferUsages::INDEX)?;
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("compact arena"),
        });
        for r in &plan.map.vertices.runs {
            let (old, new, len) = (u64::from(r.old), u64::from(r.new), u64::from(r.len));
            enc.copy_buffer_to_buffer(&self.vertex_buffer, old * VERTEX_SIZE, &vb, new * VERTEX_SIZE, len * VERTEX_SIZE);
            enc.copy_buffer_to_buffer(&self.skin_buffer, old * SKIN_SIZE, &sb, new * SKIN_SIZE, len * SKIN_SIZE);
        }
        for r in &plan.map.indices.runs {
            let (old, new, len) = (u64::from(r.old), u64::from(r.new), u64::from(r.len));
            enc.copy_buffer_to_buffer(&self.index_buffer, old * 2, &ib, new * 2, len * 2);
        }
        // (after the writes and staged uploads to the old buffers)
        uploads.flush(writes, Some(enc));
        self.grown += vb.size() + sb.size() + ib.size();
        self.vertex_buffer = vb;
        self.skin_buffer = sb;
        self.index_buffer = ib;
        self.vertices = self.vertices.compacted(&plan.map.vertices, plan.vertices);
        self.indices = self.indices.compacted(&plan.map.indices, plan.indices);
        self.vertex_delay = GrowthDelay::default();
        self.index_delay = GrowthDelay::default();
        self.full = false;
        self.generation += 1;
        self.replaced += 1;
        Ok(before.saturating_sub(self.bytes()))
    }
}

impl RecordStore {
    /// The views the records hold, checked against the owners: the face of
    /// each record in the culling table, and the first vertex of a system
    /// avatar's part (`anim[0]` of a `LIP_SYNC` record in use).
    pub fn audit(&self, owners: &Owners) -> Result<(), String> {
        for id in 0..self.faces.len() {
            if let Some(f) = self.faces.get(id)
                && f.index_count > 0
                && !owners.holds_draw(f.first_index, f.index_count, f.base_vertex)
            {
                return Err(format!(
                    "the face of record {id} draws {} indices at {} from vertex {}, which no owner holds",
                    f.index_count, f.first_index, f.base_vertex
                ));
            }
        }
        let mut free = vec![false; self.mirror.len()];
        for &id in &self.free {
            free[id as usize] = true;
        }
        for (id, _) in free.iter().enumerate().filter(|(_, free)| !**free) {
            if let Some(rec) = self.mirror.get(id)
                && rec.flags[0] & LIP_SYNC != 0
                && rec.anim[2] > 0
                && !owners.holds_vertex(rec.anim[0])
            {
                return Err(format!("record {id} morphs from vertex {}, which no owner holds", rec.anim[0]));
            }
        }
        Ok(())
    }

    /// Every view follows `map`. A view the map does not hold draws
    /// nothing from then on (the audit rules it out): how many is returned.
    pub fn relocate(&mut self, map: &Relocation) -> usize {
        let mut lost = 0;
        for id in 0..self.faces.len() {
            let Some(mut f) = self.faces.get(id).copied().filter(|f| f.index_count > 0) else {
                continue;
            };
            match map.draw(f.first_index, f.base_vertex) {
                Some((first_index, base_vertex)) => {
                    f.first_index = first_index;
                    f.base_vertex = base_vertex;
                    self.faces.set(id, f);
                }
                None => {
                    lost += 1;
                    self.faces.set(id, CullFace::NONE);
                }
            }
        }
        let mut free = vec![false; self.mirror.len()];
        for &id in &self.free {
            free[id as usize] = true;
        }
        for (id, _) in free.iter().enumerate().filter(|(_, free)| !**free) {
            let Some(rec) = self.mirror.get_mut(id) else {
                continue;
            };
            if rec.flags[0] & LIP_SYNC == 0 || rec.anim[2] == 0 {
                continue;
            }
            match map.vertices.get(rec.anim[0]) {
                Some(vertex) if vertex != rec.anim[0] => {
                    rec.anim[0] = vertex;
                    self.mark(id);
                }
                Some(_) => {}
                None => {
                    // no vertex is in an empty range: the part stops morphing
                    lost += 1;
                    rec.anim[2] = 0;
                    self.mark(id);
                }
            }
        }
        lost
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh(vertex_offset: u32, vertex_count: u32, index_offset: u32, index_count: u32) -> MeshAlloc {
        MeshAlloc {
            vertex_offset,
            vertex_count,
            index_offset,
            index_count,
        }
    }

    #[test]
    fn runs_slide_down_over_the_holes_in_order() {
        let mut a = RangeAllocator::new(10_000);
        let x = a.alloc(1000).unwrap();
        let y = a.alloc(2000).unwrap();
        let z = a.alloc(3000).unwrap();
        let w = a.alloc(500).unwrap();
        a.free(x, 1000);
        a.free(z, 3000);
        let map = StreamMap::plan(&a);
        assert_eq!((map.runs(), map.end), (2, 2500));
        assert_eq!(map.get(y), Some(0));
        assert_eq!(map.get(y + 1999), Some(1999));
        assert_eq!(map.get(w), Some(2000));
        assert_eq!(map.range(w, 500), Some(2000));
        // free elements, and a range that leaves its run
        assert_eq!(map.get(x), None);
        assert_eq!(map.get(z + 10), None);
        assert_eq!(map.get(w + 500), None);
        assert_eq!(map.range(y, 2001), None);
        let b = a.compacted(&map, 4096);
        let mut b = b;
        assert_eq!((b.capacity(), b.used(), b.live_end()), (4096, 2500, 2500));
        assert_eq!(b.alloc(1596), Some(2500));
    }

    #[test]
    fn small_holes_stay_inside_their_run_as_free_ranges() {
        let mut a = RangeAllocator::new(100_000);
        let x = a.alloc(1000).unwrap();
        let small = a.alloc(100).unwrap();
        let y = a.alloc(1000).unwrap();
        let big = a.alloc(50_000).unwrap();
        let z = a.alloc(1000).unwrap();
        a.free(small, 100);
        a.free(big, 50_000);
        let map = StreamMap::plan(&a);
        assert_eq!(map.runs(), 2);
        // nothing before the small hole moves, and it is still free after
        assert_eq!((map.get(x), map.get(y), map.get(z)), (Some(x), Some(y), Some(2100)));
        assert_eq!(map.end, 3100);
        let mut b = a.compacted(&map, 4096);
        assert_eq!(b.used(), 3000);
        assert_eq!(b.alloc(100), Some(small));
        assert_eq!(b.alloc(996), Some(3100));
        assert_eq!(b.alloc(1), None);
    }

    #[test]
    fn many_holes_are_joined_until_the_copies_are_few() {
        let mut a = RangeAllocator::new(8 << 20);
        let mut held = Vec::new();
        for _ in 0..8192 {
            held.push((a.alloc(300).unwrap(), a.alloc(300).unwrap()));
        }
        for &(gone, _) in &held {
            a.free(gone, 300);
        }
        let map = StreamMap::plan(&a);
        assert_eq!(map.runs(), MAX_RUNS);
        // every mesh kept is in a run, apart from the others, in order
        let mut last = None;
        for &(_, kept) in &held {
            let at = map.range(kept, 300).expect("a live mesh is in a run");
            assert!(last.is_none_or(|end| at >= end));
            last = Some(at + 300);
        }
        assert!(map.end < a.live_end());
        assert_eq!(a.compacted(&map, 8 << 20).used(), a.used());
    }

    #[test]
    fn churn_keeps_every_mesh_whole_and_apart() {
        let mut seed = 0x2545_f491u32;
        let mut rnd = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        let mut a = RangeAllocator::new(1 << 20);
        let mut live: Vec<(u32, u32)> = Vec::new();
        for _ in 0..20_000 {
            if live.len() < 40 || rnd(3) > 0 {
                let len = 2 * (1 + rnd(400));
                if let Some(off) = a.alloc(len) {
                    live.push((off, len));
                }
            } else {
                let (off, len) = live.swap_remove(rnd(live.len() as u32) as usize);
                a.free(off, len);
            }
        }
        for _ in 0..live.len() * 3 / 4 {
            let (off, len) = live.swap_remove(rnd(live.len() as u32) as usize);
            a.free(off, len);
        }
        let map = StreamMap::plan(&a);
        let mut moved: Vec<(u32, u32)> = live.iter().map(|&(off, len)| (map.range(off, len).expect("whole"), len)).collect();
        moved.sort_unstable();
        for pair in moved.windows(2) {
            assert!(pair[0].0 + pair[0].1 <= pair[1].0, "{pair:?} overlap");
        }
        assert!(moved.iter().all(|&(off, len)| (off | len) & 1 == 0 && off + len <= map.end));
        let mut b = a.compacted(&map, 1 << 20);
        assert_eq!(b.used(), a.used());
        // what the new allocator hands out is not a moved mesh
        let fresh = b.alloc(2).expect("room");
        assert!(moved.iter().all(|&(off, len)| fresh + 2 <= off || fresh >= off + len));
    }

    #[test]
    fn a_mesh_and_a_draw_follow_both_streams() {
        let mut vertices = RangeAllocator::new(1000);
        let mut indices = RangeAllocator::new(1000);
        let (v0, i0) = (vertices.alloc(600).unwrap(), indices.alloc(700).unwrap());
        let (v1, i1) = (vertices.alloc(10).unwrap(), indices.alloc(30).unwrap());
        vertices.free(v0, 600);
        indices.free(i0, 700);
        let map = Relocation {
            vertices: StreamMap::plan(&vertices),
            indices: StreamMap::plan(&indices),
        };
        // an odd index count holds its padded range
        assert_eq!(map.mesh(mesh(v1, 10, i1, 29)), Some(mesh(0, 10, 0, 29)));
        assert_eq!(map.draw(i1, v1 as i32), Some((0, 0)));
        assert_eq!(map.draw(i1 + 4, v1 as i32), Some((4, 0)));
        // a freed mesh, a negative base vertex and an empty mesh
        assert_eq!(map.mesh(mesh(v0, 600, i0, 700)), None);
        assert_eq!(map.draw(i1, -1), None);
        assert_eq!(map.mesh(mesh(5, 0, 5, 0)), Some(mesh(5, 0, 5, 0)));
    }

    fn arena_ranges(meshes: &[MeshAlloc]) -> (RangeAllocator, RangeAllocator) {
        let (mut v, mut i) = (RangeAllocator::new(4096), RangeAllocator::new(4096));
        for m in meshes {
            assert_eq!(v.alloc(m.vertex_count), Some(m.vertex_offset));
            assert_eq!(i.alloc(m.index_alloc_len()), Some(m.index_offset));
        }
        (v, i)
    }

    fn audit(v: &RangeAllocator, i: &RangeAllocator, owners: &[MeshAlloc]) -> Result<Owners, String> {
        let live = owners.iter().filter(|m| m.vertex_count > 0 && m.index_count > 0);
        Ok(Owners {
            vertices: audited("vertices", live.clone().map(|m| (m.vertex_offset, m.vertex_count)).collect(), v)?,
            indices: audited("indices", live.map(|m| (m.index_offset, m.index_alloc_len())).collect(), i)?,
        })
    }

    #[test]
    fn the_owners_must_cover_the_live_ranges_exactly() {
        let meshes = [mesh(0, 100, 0, 299), mesh(100, 50, 300, 60), mesh(150, 10, 360, 12)];
        let (mut v, mut i) = arena_ranges(&meshes);
        let owners = audit(&v, &i, &meshes).expect("all reported");
        // an empty mesh holds nothing
        let mut with_empty = meshes.to_vec();
        with_empty.push(mesh(0, 0, 0, 0));
        assert!(audit(&v, &i, &with_empty).is_ok());
        // one owner missing, one twice
        assert!(audit(&v, &i, &meshes[..2]).unwrap_err().contains("in use"));
        let twice = [meshes[0], meshes[1], meshes[2], meshes[1]];
        assert!(audit(&v, &i, &twice).unwrap_err().contains("two owners"));
        // an owner of a freed mesh
        v.free(100, 50);
        i.free(300, 60);
        assert!(audit(&v, &i, &meshes).unwrap_err().contains("free"));
        assert!(audit(&v, &i, &[meshes[0], meshes[2]]).is_ok());
        // views: inside an owner, or not
        assert!(owners.holds_draw(0, 299, 0));
        assert!(owners.holds_draw(300, 60, 100));
        assert!(owners.holds_draw(310, 50, 120));
        assert!(!owners.holds_draw(310, 51, 100));
        assert!(!owners.holds_draw(372, 6, 150));
        assert!(!owners.holds_draw(0, 6, 160));
        assert!(!owners.holds_draw(0, 6, -1));
        assert!(owners.holds_vertex(159) && !owners.holds_vertex(160));
    }

    #[test]
    fn a_compaction_keeps_a_quarter_spare_and_never_grows() {
        let step = 1 << 20;
        assert_eq!(compact_capacity(64 * step, 3 * step, 0, 2 * step), 4 * step);
        assert_eq!(compact_capacity(64 * step, 0, 0, 2 * step), 2 * step);
        assert_eq!(compact_capacity(64 * step, 3 * step, 16 * step, 2 * step), 16 * step);
        assert_eq!(compact_capacity(4 * step, 60 * step, 0, 2 * step), 4 * step);
        assert_eq!(geometry_bytes(1, 1), VERTEX_SIZE + SKIN_SIZE + 2);
    }
}
