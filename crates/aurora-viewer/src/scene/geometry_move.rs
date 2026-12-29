//! The scene's side of a compaction of the geometry arena (aurora-render,
//! arena/compact.rs): the arena slides its live meshes down into smaller
//! buffers, and everything here that remembers where a mesh is follows in
//! the same frame, before anything is drawn or freed.
//!
//! Two kinds of holders:
//! - owners hold a `MeshAlloc` and free it one day: each geometry level
//!   ([`GeomFaces`]), the terrain chunks, the water, and the small scenes
//!   that upload a mesh of their own (portals, ban lines, loading logos,
//!   physics shapes, the creation preview, the tumbleweeds, the spinning
//!   cat, the Avatar Studio's stage);
//! - views are draw commands kept from one frame to the next: each
//!   object's faces (`ObjGpu::faces`) and the old faces of a level fading
//!   out (`lod_fade`).
//!
//! One walk per kind ([`Scene::walk_meshes`], [`Scene::walk_draws`]) serves
//! both the audit before the move and the move itself, so that the two
//! cannot disagree on who holds what. The audit is what makes the move
//! safe to try: the owners must cover the arena's live ranges exactly, and
//! every view must lie inside an owner (`Renderer::audit_geometry`). A
//! holder this file does not walk fails it, and nothing moves.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use aurora_render::{DrawCmd, MeshAlloc, Renderer};

use super::{GeomState, Scene};

/// Called with each mesh a holder owns, which becomes what it returns.
pub(crate) type MeshWalk<'a> = &'a mut dyn FnMut(MeshAlloc) -> MeshAlloc;
/// Called with each draw command a holder keeps.
pub(crate) type DrawWalk<'a> = &'a mut dyn FnMut(&mut DrawCmd);

/// One mesh of a holder through a [`MeshWalk`].
pub(crate) fn walk(mesh: &mut MeshAlloc, f: MeshWalk) {
    *mesh = f(*mesh);
}

struct FaceSlot {
    vertex_offset: AtomicU32,
    index_offset: AtomicU32,
    vertex_count: u32,
    index_count: u32,
}

impl FaceSlot {
    fn get(&self) -> MeshAlloc {
        MeshAlloc {
            vertex_offset: self.vertex_offset.load(Relaxed),
            vertex_count: self.vertex_count,
            index_offset: self.index_offset.load(Relaxed),
            index_count: self.index_count,
        }
    }
}

/// The faces of a geometry level in the arena, None for a face that has
/// none (omitted, or refused by the arena).
///
/// A level is shared (`Arc<GpuGeom>`: the pick caches, the sound jobs and
/// the far objects keep it, and three caches know it by its address), and a
/// compaction moves its faces: their offsets are atomics, written through
/// the shared level. Only the main thread reads or writes them.
#[derive(Default)]
pub struct GeomFaces(Vec<Option<FaceSlot>>);

impl GeomFaces {
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Face `i`, None when the level has no such face or no mesh for it.
    pub fn get(&self, i: usize) -> Option<MeshAlloc> {
        self.0.get(i)?.as_ref().map(FaceSlot::get)
    }

    /// Whether face `i` has a mesh.
    pub fn has(&self, i: usize) -> bool {
        self.0.get(i).is_some_and(Option::is_some)
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = Option<MeshAlloc>> + DoubleEndedIterator + '_ {
        self.0.iter().map(|f| f.as_ref().map(FaceSlot::get))
    }

    /// The faces that have a mesh.
    pub fn meshes(&self) -> impl Iterator<Item = MeshAlloc> + '_ {
        self.iter().flatten()
    }

    #[cfg(test)]
    pub fn push(&mut self, face: Option<MeshAlloc>) {
        self.0.extend(Self::from_iter([face]).0);
    }

    #[cfg(test)]
    pub fn to_vec(&self) -> Vec<Option<MeshAlloc>> {
        self.iter().collect()
    }

    fn walk(&self, f: MeshWalk) {
        for slot in self.0.iter().flatten() {
            let moved = f(slot.get());
            slot.vertex_offset.store(moved.vertex_offset, Relaxed);
            slot.index_offset.store(moved.index_offset, Relaxed);
        }
    }
}

impl Clone for GeomFaces {
    fn clone(&self) -> Self {
        self.iter().collect()
    }
}

impl std::fmt::Debug for GeomFaces {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl FromIterator<Option<MeshAlloc>> for GeomFaces {
    fn from_iter<I: IntoIterator<Item = Option<MeshAlloc>>>(faces: I) -> Self {
        Self(
            faces
                .into_iter()
                .map(|f| {
                    f.map(|m| FaceSlot {
                        vertex_offset: AtomicU32::new(m.vertex_offset),
                        index_offset: AtomicU32::new(m.index_offset),
                        vertex_count: m.vertex_count,
                        index_count: m.index_count,
                    })
                })
                .collect(),
        )
    }
}

impl From<Vec<Option<MeshAlloc>>> for GeomFaces {
    fn from(faces: Vec<Option<MeshAlloc>>) -> Self {
        faces.into_iter().collect()
    }
}

impl Scene {
    /// Every mesh the scene owns in the arena, each once.
    pub(crate) fn walk_meshes(&mut self, f: MeshWalk) {
        // (every level that is ready, the idle and the pinned ones
        // included; a level in the trash has given its faces back)
        for entry in self.geoms.values() {
            if let GeomState::Ready(geom) = &entry.state {
                geom.faces.walk(f);
            }
        }
        for region in self.regions.values_mut() {
            for chunk in region.chunks.values_mut() {
                walk(&mut chunk.alloc, f);
            }
        }
        self.water.walk_meshes(f);
        self.portals.walk_meshes(f);
        self.banlines.walk_meshes(f);
        self.loading_logos.walk_meshes(f);
        self.physics_shapes.walk_meshes(f);
        self.creation_preview.walk_meshes(f);
        self.tumbleweeds.walk_meshes(f);
        self.spinning_cat.walk_meshes(f);
        self.studio_stage.walk_meshes(f);
    }

    /// The draw commands kept from one frame to the next that always draw
    /// a mesh someone owns: the audit refuses one that does not.
    pub(crate) fn walk_draws(&mut self, f: DrawWalk) {
        for g in &mut self.gpu {
            for face in &mut g.faces {
                f(&mut face.cmd);
            }
        }
        self.lod_fade.walk_draws(f);
    }

    /// Draw commands a holder made for a frame and still has: made again
    /// before they are drawn, or of a mesh since freed. They follow when
    /// their mesh moved, and are not audited.
    pub(crate) fn walk_loose_draws(&mut self, f: DrawWalk) {
        self.portals.cmds.iter_mut().for_each(|(_, cmd)| f(cmd));
        self.spinning_cat.walk_loose_draws(f);
        self.build_hologram.walk_loose_draws(f);
        self.water_effects.walk_loose_draws(f);
    }
}

/// What the compactions did since the start (Dev Toolbox N3).
#[derive(Debug, Default, Clone)]
pub struct Moves {
    pub done: u32,
    /// Bytes given back in all.
    pub freed: u64,
    /// Compactions an audit or the video memory refused, and the last
    /// reason.
    pub refused: u32,
    pub why: String,
}

/// What one try did.
#[derive(Debug)]
pub enum Outcome {
    /// Nothing to move, or not worth it.
    Nothing,
    Refused(String),
    Done {
        freed: u64,
        copies: usize,
    },
}

fn owners_of(scene: &mut Scene, outside: &[MeshAlloc]) -> Vec<MeshAlloc> {
    let mut owners = outside.to_vec();
    scene.walk_meshes(&mut |m| {
        owners.push(m);
        m
    });
    owners
}

/// The first kept draw command that no owner holds.
fn stray_draw(scene: &mut Scene, owners: &aurora_render::Owners) -> Option<DrawCmd> {
    let mut stray = None;
    scene.walk_draws(&mut |cmd| {
        if stray.is_none() && cmd.index_count > 0 && !owners.holds_draw(cmd.first_index, cmd.index_count, cmd.base_vertex) {
            stray = Some(*cmd);
        }
    });
    stray
}

fn audit(scene: &mut Scene, outside: &[MeshAlloc], renderer: &Renderer) -> Result<(), String> {
    let mut owners = owners_of(scene, outside);
    let owners = renderer.audit_geometry(&mut owners)?;
    match stray_draw(scene, &owners) {
        Some(cmd) => Err(format!(
            "a face of record {} draws {} indices at {} from vertex {}, which no owner holds",
            cmd.record, cmd.index_count, cmd.first_index, cmd.base_vertex
        )),
        None => Ok(()),
    }
}

/// Compact the arena if `worth(bytes after, bytes now)` says so, keeping at
/// least `floor` (vertices, indices) of capacity, and move every mesh and
/// draw command of the scene and of `outside` (the owners the scene does
/// not hold). Called at the start of a frame, before the frame's results,
/// lists and draws.
pub fn compact(
    scene: &mut Scene,
    outside: &mut [MeshAlloc],
    renderer: &mut Renderer,
    floor: (u32, u32),
    worth: impl Fn(u64, u64) -> bool,
) -> Outcome {
    let Some(plan) = renderer.plan_geometry_compaction(floor) else {
        return Outcome::Nothing;
    };
    if !worth(plan.bytes(), renderer.geometry.bytes()) {
        return Outcome::Nothing;
    }
    if let Err(why) = audit(scene, outside, renderer) {
        return Outcome::Refused(why);
    }
    let freed = match renderer.compact_geometry(&plan) {
        Ok(freed) => freed,
        Err(why) => return Outcome::Refused(why),
    };
    // (the audit rules out a mesh or a face the map does not hold: one
    // that is draws nothing rather than another mesh)
    let mut lost = 0usize;
    let mut moved = |m: MeshAlloc| {
        plan.map.mesh(m).unwrap_or_else(|| {
            lost += 1;
            m
        })
    };
    scene.walk_meshes(&mut moved);
    for m in outside.iter_mut() {
        walk(m, &mut moved);
    }
    scene.walk_draws(&mut |cmd| {
        if cmd.index_count == 0 {
            return;
        }
        match plan.map.draw(cmd.first_index, cmd.base_vertex) {
            Some((first_index, base_vertex)) => (cmd.first_index, cmd.base_vertex) = (first_index, base_vertex),
            None => {
                lost += 1;
                cmd.index_count = 0;
            }
        }
    });
    scene.walk_loose_draws(&mut |cmd| {
        if let Some((first_index, base_vertex)) = plan.map.draw(cmd.first_index, cmd.base_vertex) {
            (cmd.first_index, cmd.base_vertex) = (first_index, base_vertex);
        }
    });
    if lost > 0 {
        log::error!("geometry compaction: {lost} meshes or faces were outside the meshes moved");
    }
    if let Err(why) = audit(scene, outside, renderer) {
        log::error!("geometry compaction: after the move, {why}");
    }
    Outcome::Done {
        freed,
        copies: plan.copies(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh(vertex_offset: u32, index_offset: u32) -> MeshAlloc {
        MeshAlloc {
            vertex_offset,
            vertex_count: 8,
            index_offset,
            index_count: 12,
        }
    }

    #[test]
    fn a_shared_level_moves_its_faces_and_keeps_its_holes() {
        let faces: GeomFaces = vec![Some(mesh(100, 400)), None, Some(mesh(108, 412))].into();
        let shared = std::sync::Arc::new(faces);
        let other = shared.clone();
        assert_eq!((shared.len(), shared.has(0), shared.has(1), shared.has(3)), (3, true, false, false));
        let mut seen = Vec::new();
        shared.walk(&mut |m| {
            seen.push(m);
            MeshAlloc {
                vertex_offset: m.vertex_offset - 100,
                index_offset: m.index_offset - 400,
                ..m
            }
        });
        assert_eq!(seen, [mesh(100, 400), mesh(108, 412)]);
        assert_eq!(other.to_vec(), [Some(mesh(0, 0)), None, Some(mesh(8, 12))]);
        assert_eq!(other.get(2), Some(mesh(8, 12)));
        assert_eq!((other.get(1), other.get(9)), (None, None));
        assert_eq!(other.meshes().count(), 2);
    }
}
