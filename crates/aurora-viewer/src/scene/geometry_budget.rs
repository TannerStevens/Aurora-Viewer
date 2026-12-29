// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer, Firestorm and Alchemy sources (indra/):
//   [Second Life viewer] newview/llvovolume.cpp
//     Copyright (C) 2010, Linden Research, Inc.
//     originally LGPL 2.1 only
//   [Firestorm] newview/llvovolume.cpp
//     Copyright (C) 2010, Linden Research, Inc.
//     originally LGPL 2.1 only
//   [Alchemy] newview/llvovolume.cpp
//     Copyright (C) 2010, Linden Research, Inc.
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Alchemy's changes to these sources: Copyright (C) Alchemy
// Viewer Project. Translated to Rust and modified by the Aurora Viewer
// contributors from October 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! Adaptive geometry follows the viewer's texture memory readings so a
//! second driver query or an independent pressure loop is not needed.
//! LLVOVolume::calcLOD (newview/llvovolume.cpp) uses the wearer's extents for rigged attachments
//! in the Second Life viewer, Firestorm and Alchemy. Keep that common
//! distance and the ordinary extent for the entire outfit, even on modest cards.

use super::geometry_need::textures_short;
use super::{FastMap, Renderer, Scene, World, list_index};
use std::time::{Duration, Instant};

fn pressure(enabled: bool, modest: bool, guarding: bool) -> u8 {
    match (enabled, modest, guarding) {
        (true, _, true) => 2,
        (true, true, _) => 1,
        _ => 0,
    }
}

/// What the arena grows by: the policy's level, and on any card the
/// tightest one while the textures are short of video memory. Without
/// adaptive loading (a card that is not modest) the arena doubled and grew
/// ahead with the textures at their minimum: 2.7 GB reserved for 1.4 GB of
/// meshes on a 2.8 GB budget. Only the growth: the detail levels of the
/// outfits keep following the policy.
fn arena_pressure(policy: u8, texture_step: u8) -> u8 {
    if textures_short(texture_step) { 2 } else { policy }
}

/// Texture uploads can briefly take the reading back below the limit
/// between two batches. On modest hardware wait for a stable recovery
/// before rebuilding distant outfits. Opting out always takes effect now.
fn stable_pressure(level: u8, until: &mut Option<Instant>, now: Instant) -> u8 {
    match level {
        2 => *until = Some(now + Duration::from_secs(3)),
        1 if until.is_some_and(|end| now < end) => return 2,
        _ => *until = None,
    }
    level
}

/// Keep a border for fast movement and large objects straddling the
/// far clip. Both the sync plan and the camera's event queue use it.
pub(super) fn far_edge(draw_distance: f32, radius: f32) -> f32 {
    draw_distance + 8.0 + 2.0 * radius
}

/// An explicit camera target asks for the high level, even on a tiny
/// rigid accessory. Distance zero also gives it close-up priority.
/// The lighter versions of a rigged high level use the real distance.
pub(super) fn outfit_distance(distance: f32, focused: bool) -> f32 {
    if focused { 0.0 } else { distance }
}

/// When the arena is competing with texture pages, do not spend the
/// highest level on distant clothes still behind a logo or a small card.
/// A full wearer, a close-up and an explicit camera target keep the
/// normal choice. A target's effective distance is zero.
pub(super) fn preview_only(pressure: u8, own: bool, state: u32, distance: f32, fov_y: f32) -> bool {
    pressure >= 2 && !own && state & super::avatar_state::FULL == 0 && super::worn_seen(distance, fov_y) >= 4.0
}

impl Scene {
    /// Camera focus can change while both the eye and the wearer are still.
    /// Revisit the old and new outfits without waiting for the rotating
    /// checks of attachments positioned by the GPU.
    fn focus_outfit(&mut self, focus: Option<usize>) {
        let old = self.impostors.focus;
        if old == focus {
            return;
        }
        self.impostors.focus = focus;
        for (idx, _) in self.list_index.with(list_index::AVATAR_PART) {
            let owner = self.gpu[idx].owner_avatar;
            if owner.is_some() && (owner == old || owner == focus) {
                self.sets.outfit_checks.push(idx);
            }
        }
    }

    /// The app's reading of the video memory, each frame.
    pub(crate) fn set_geometry_idle(&mut self, level: u8) {
        if self.geometry_idle != level {
            log::info!("geometry idle release: level={level}");
            if level == 0 {
                // what waited takes its level at once
                let waiting: Vec<usize> = self.refine.since.keys().copied().collect();
                self.sets.outfit_checks.extend(waiting);
                self.refine.clear();
            }
            self.geometry_idle = level;
        }
        let checks = &mut self.sets.outfit_checks;
        self.refine.due(self.frame, |idx| checks.push(idx));
    }

    pub(crate) fn set_geometry_policy(
        &mut self,
        renderer: &mut Renderer,
        world: &World,
        adaptive: bool,
        modest: bool,
        focus: Option<usize>,
    ) {
        let next = pressure(
            adaptive && !self.textures.full_resolution && self.held_at.is_none(),
            modest,
            self.textures.guarding_memory(),
        );
        let next = stable_pressure(next, &mut self.geometry_guard_until, Instant::now());
        let wearer = focus
            .filter(|_| next > 0 || self.geometry_idle > 0)
            .and_then(|idx| Self::wearer_avatar(world, idx));
        self.focus_outfit(wearer.map(|(_, idx)| idx));
        if next != self.geometry_pressure || (next > 0 && self.geometry_watch_distance != self.draw_distance) {
            self.sets.lod.invalidate();
        }
        self.geometry_watch_distance = self.draw_distance;
        if self.geometry_pressure != next {
            log::info!(
                "geometry policy: pressure={next} arena_mb={} draw_distance={:.0}",
                renderer.geometry.bytes() >> 20,
                self.draw_distance
            );
            self.geometry_pressure = next;
        }
        renderer.geometry.set_pressure(arena_pressure(next, self.textures.stats.pressure));
    }
}

/// How hard the geometries nothing draws are given back for the video
/// memory alone, whatever the card and the adaptive loading: 0 as ever, 1
/// while the textures are being lowered, 2 with the video memory at its
/// budget. No reference viewer has this: the Second Life viewer, Firestorm
/// and Alchemy count the vertex buffers in the video memory in use and
/// lower the textures only (LLViewerTexture::updateClass), which is the
/// report this answers (every texture blurry on a 3 GB card in a crowd).
/// Nothing drawn changes: only what is kept for an object that may want it
/// back.
pub fn idle_level(textures_short: bool, tight: bool) -> u8 {
    if tight { 2 } else { u8::from(textures_short) }
}

/// Frames an object waits before it takes a finer geometry while the video
/// memory is short (a second at 60 frames a second).
const REFINE_WAIT: u32 = 60;
/// Nearer than this, in metres, nothing waits: a close-up, and the outfit
/// the camera focuses on, whose distance counts as zero
/// (`outfit_distance`).
const REFINE_NEAR: f32 = 4.0;

/// The wait before a finer geometry while the video memory is short.
///
/// A moving camera asks for finer levels it leaves a moment later: in a
/// crowd, on a 2.8 GB budget, a zoom in and out changed the level of the
/// worn objects 96,000 times in 95 seconds, more than half of them back to
/// what the object drew within the ten seconds before, and 65 MB of
/// geometry a second was built again. Keeping those levels costs what the
/// textures lack (370 to 575 MB kept ten seconds; 96 MB spared nothing).
/// So an object only takes a finer level, or a heavier version of its high
/// level, once it has asked for it for [`REFINE_WAIT`] frames: a sweep
/// changes nothing, a view that settles gets its detail a second later.
/// Going coarser never waits, nor what is nearer than [`REFINE_NEAR`], nor
/// an object that draws nothing yet. No reference viewer has this, as none
/// lowers geometry for the video memory (`idle_level`).
#[derive(Default)]
pub struct Refine {
    /// Frame each object first asked for something finer.
    since: FastMap<usize, u32>,
    /// The same, oldest first: when to look at each one again.
    due: std::collections::VecDeque<(usize, u32)>,
    pub waited: u64,
    pub taken: u64,
    pub dropped: u64,
}

impl Refine {
    pub(super) fn waits(&self, idx: usize, distance: f32, frame: u32) -> bool {
        distance >= REFINE_NEAR && self.since.get(&idx).is_none_or(|&since| frame.wrapping_sub(since) < REFINE_WAIT)
    }

    /// Whether the wait of object `idx` is not what it asks for now: the
    /// full sync notes it (`note`).
    pub(super) fn out_of_step(&self, idx: usize, asks: bool) -> bool {
        asks != self.since.contains_key(&idx)
    }

    /// Object `idx` was synced: it asks for something finer or not.
    pub(super) fn note(&mut self, idx: usize, asks: bool, frame: u32) {
        match (asks, self.since.get(&idx).copied()) {
            (true, None) => {
                self.since.insert(idx, frame);
                self.due.push_back((idx, frame));
                self.waited += 1;
            }
            (false, Some(since)) => {
                self.since.remove(&idx);
                if frame.wrapping_sub(since) < REFINE_WAIT {
                    self.dropped += 1;
                } else {
                    self.taken += 1;
                }
            }
            _ => {}
        }
    }

    /// The objects whose wait is over, to sync again.
    pub(super) fn due(&mut self, frame: u32, mut check: impl FnMut(usize)) {
        while let Some((idx, since)) = self.due.pop_front_if(|(_, since)| frame.wrapping_sub(*since) >= REFINE_WAIT) {
            if self.since.get(&idx) == Some(&since) {
                check(idx);
            }
        }
    }

    pub(super) fn forget(&mut self, idx: usize) {
        self.since.remove(&idx);
    }

    fn clear(&mut self) {
        self.since.clear();
        self.due.clear();
    }

    pub fn line(&self) -> String {
        format!(
            "waited={} taken={} dropped={} waiting={}",
            self.waited,
            self.taken,
            self.dropped,
            self.since.len()
        )
    }
}

/// Bytes of unused geometry kept for a shortage of video memory alone
/// (`IdleGeometry::pop_capped`): None with the policy's own pressure, whose
/// cache is smaller and shorter (`pop_due`), or without a shortage.
/// `AURORA_GEOMETRY_IDLE_MB` (docs/TESTING.md) sets it for a test.
pub(super) fn idle_cap(pressure: u8, level: u8) -> Option<u64> {
    static SET: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let set = *SET.get_or_init(|| {
        std::env::var("AURORA_GEOMETRY_IDLE_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
    });
    idle_cap_of(pressure, level, set)
}

/// Megabytes kept without a test setting: what a crowd kept in ten seconds
/// with no limit was 370 to 575 MB, for 320 MB drawn.
const IDLE_CAP_MB: u64 = 96;

fn idle_cap_of(pressure: u8, level: u8, set_mb: Option<u64>) -> Option<u64> {
    (pressure == 0 && level > 0).then(|| set_mb.unwrap_or(IDLE_CAP_MB).min(4096) << 20)
}

/// Frames a geometry of the plain queue is kept at that level
/// ([`super::GEOM_KEEP_FRAMES`] without a shortage): what was left before
/// the shortage, or never drawn, is not counted in the cap.
pub(super) fn idle_keep_frames(level: u8) -> u32 {
    match level {
        0 => super::GEOM_KEEP_FRAMES,
        1 => 120,
        _ => 30,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finer_geometry_waits_a_second_and_a_sweep_takes_none() {
        let mut r = Refine::default();
        // never asked: it waits (the sync notes it next), but not close up
        assert!(r.waits(7, 20.0, 100));
        assert!(!r.waits(7, 1.0, 100));
        assert!(r.out_of_step(7, true) && !r.out_of_step(7, false));
        r.note(7, true, 100);
        assert!(!r.out_of_step(7, true) && r.out_of_step(7, false));
        assert!(r.waits(7, 20.0, 130));
        let mut due = Vec::new();
        r.due(130, |i| due.push(i));
        assert!(due.is_empty());
        r.due(160, |i| due.push(i));
        assert_eq!(due, [7]);
        assert!(!r.waits(7, 20.0, 160));
        // taken: the sync no longer asks for finer
        r.note(7, false, 160);
        assert_eq!((r.waited, r.taken, r.dropped), (1, 1, 0));
        // a sweep: asked, then not, before the second is over
        r.note(8, true, 200);
        r.note(8, false, 220);
        r.due(300, |i| due.push(i));
        assert_eq!(due, [7]);
        assert_eq!((r.waited, r.taken, r.dropped), (2, 1, 1));
        assert_eq!(r.line(), "waited=2 taken=1 dropped=1 waiting=0");
    }

    #[test]
    fn idle_geometry_is_given_back_for_the_video_memory_alone() {
        assert_eq!(idle_level(false, false), 0);
        assert_eq!(idle_level(true, false), 1);
        assert_eq!(idle_level(false, true), 2);
        assert_eq!(idle_level(true, true), 2);
        assert_eq!(idle_cap_of(0, 0, None), None);
        assert_eq!(idle_cap_of(0, 1, None), Some(96 << 20));
        assert_eq!(idle_cap_of(0, 2, Some(32)), Some(32 << 20));
        assert_eq!(idle_cap_of(1, 2, None), None);
        assert_eq!(idle_keep_frames(0), crate::scene::GEOM_KEEP_FRAMES);
        assert!(idle_keep_frames(2) < idle_keep_frames(1) && idle_keep_frames(1) < idle_keep_frames(0));
    }
    use crate::scene::{lod_for, sync_plan::AVATAR_LOD_RADIUS};

    #[test]
    fn small_cards_start_early_and_any_adaptive_card_can_react() {
        assert_eq!(pressure(false, true, true), 0);
        assert_eq!(pressure(true, false, false), 0);
        assert_eq!(pressure(true, true, false), 1);
        assert_eq!(pressure(true, false, true), 2);
        assert_eq!(pressure(true, true, true), 2);
    }

    #[test]
    fn short_textures_restrain_the_arena_on_any_card() {
        assert_eq!(arena_pressure(0, 0), 0);
        assert_eq!(arena_pressure(0, 1), 0);
        assert_eq!(arena_pressure(0, 2), 2);
        assert_eq!(arena_pressure(1, 7), 2);
        assert_eq!(arena_pressure(1, 1), 1);
        assert_eq!(arena_pressure(2, 0), 2);
    }

    #[test]
    fn recovery_needs_three_stable_seconds_but_disabling_is_immediate() {
        let start = Instant::now();
        let mut until = None;
        let mut step = |at, level| stable_pressure(level, &mut until, start + Duration::from_secs(at));
        assert_eq!(step(0, 1), 1);
        assert_eq!(step(1, 2), 2);
        assert_eq!(step(2, 1), 2);
        assert_eq!(step(3, 2), 2);
        assert_eq!(step(5, 1), 2);
        assert_eq!(step(6, 1), 1);
        assert_eq!(step(7, 2), 2);
        assert_eq!(step(7, 0), 0);
        assert_eq!(step(8, 1), 1);
    }

    #[test]
    fn a_slow_mesh_survives_collection_until_its_last_request_is_withdrawn() {
        use crate::scene::{GEOM_KEEP_FRAMES, GeomKey, GeomState};
        let (_, mut scene, _, _) = crate::scene::picking::tests::scene_with_two_objects();
        let idx = scene.gpu.len();
        scene.gpu.resize_with(idx + 2, Default::default);
        let id = uuid::Uuid::from_u128(41);
        let key = GeomKey::Mesh { id, lod: 2, alt: 0 };
        scene.meshes.want_variant(id, 2, 0);
        scene.geom_insert(key, GeomState::Pending);
        scene.update_mesh_demand(idx, Some(key), None);
        scene.update_mesh_demand(idx + 1, None, Some(key));
        scene.update_mesh_demand(idx, None, None);
        scene.cancel_superseded_meshes();
        for _ in 0..2 {
            scene.frame += GEOM_KEEP_FRAMES + 1;
            scene.collect_unused_geometry(|_| panic!("no ranges were allocated"));
            assert!(scene.geoms.contains_key(&key));
            assert!(scene.meshes.level_pending(&key));
        }
        scene.update_mesh_demand(idx + 1, None, None);
        scene.cancel_superseded_meshes();
        assert!(!scene.geoms.contains_key(&key));
        assert!(!scene.meshes.level_pending(&key));
    }

    #[test]
    fn an_outfit_keeps_its_extent_and_focus_brings_even_a_rigid_accessory_to_high() {
        let fov = 60_f32.to_radians();
        let at = |radius, distance, focused| lod_for(radius, outfit_distance(distance, focused), 1.125, fov);
        assert_eq!(at(AVATAR_LOD_RADIUS, 8.0, false), 3);
        assert!(at(AVATAR_LOD_RADIUS, 24.0, false) < 3);
        assert_eq!(at(AVATAR_LOD_RADIUS, 24.0, true), 3);
        assert!(at(0.05, 8.0, false) < 3);
        assert_eq!(at(0.05, 8.0, true), 3);
    }

    #[test]
    fn only_distant_outfits_behind_a_card_or_logo_use_a_preview_under_pressure() {
        use super::super::avatar_state::{FULL, LOADING};
        let fov = 60_f32.to_radians();
        for state in [0, LOADING] {
            assert!(preview_only(2, false, state, 8.0, fov));
            assert!(!preview_only(1, false, state, 8.0, fov));
            assert!(!preview_only(0, false, state, 8.0, fov));
            assert!(!preview_only(2, true, state, 8.0, fov));
            assert!(!preview_only(2, false, state | FULL, 8.0, fov));
            assert!(!preview_only(2, false, state, 8.0, fov / 3.0));
            assert!(!preview_only(2, false, state, outfit_distance(24.0, true), fov));
        }
    }

    #[test]
    fn changing_focus_rechecks_both_outfits_but_not_the_rest_of_the_crowd() {
        use crate::scene::{sync_plan::FrameState, sync_sets::LodChecks};

        let (mut world, mut scene, a, b) = crate::scene::picking::tests::scene_with_two_objects();
        let start = scene.gpu.len();
        let third = (0..start)
            .find(|&i| i != a && i != b && world.objects.get(i).is_some())
            .expect("demo object");
        for (i, idx) in [a, b, third].into_iter().enumerate() {
            let o = world.objects.get_mut_untracked(idx).expect("outfit");
            o.render.needs_records = false;
            o.shape_dirty = false;
            o.material_dirty = false;
            scene.gpu[idx].owner_avatar = Some(start + i);
            scene.list_index.set(idx, &scene.gpu[idx]);
        }
        let mut frame = |focus| {
            scene.focus_outfit(focus);
            let state = FrameState {
                gpu: &scene.gpu,
                anchors: &scene.anchors,
                geoms: &scene.geoms,
                textures: &scene.textures,
                mat_gen: 0,
                mat_changes: &scene.mat_changes,
                still_huds: true,
            };
            let checks = LodChecks::Events {
                anchored: &[],
                dt: 0.0,
                camera_moved: false,
            };
            let list = scene.sets.frame_list(&world.objects, world.agent_id, 0, start, &state, checks);
            list.items.into_iter().map(|(idx, _)| idx).collect::<Vec<_>>()
        };
        assert_eq!(frame(Some(start)), [a]);
        assert!(frame(Some(start)).is_empty());
        let both = frame(Some(start + 1));
        assert!(both.len() == 2 && both.contains(&a) && both.contains(&b));
        assert_eq!(frame(None), [b]);
    }

    #[test]
    fn edge_leaves_room_for_the_entire_object() {
        assert_eq!(far_edge(64.0, 12.0), 96.0);
    }
}
