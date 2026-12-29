//! Where the geometry arena's bytes go: by kind, by level of detail, by who
//! draws them and how far. Nothing here changes what is loaded: it is the
//! measurement a geometry memory budget is designed from (Dev Toolbox N3 and,
//! while profiling, one log line every ten seconds).
//!
//! A geometry is shared by every object of its key, so each one is counted
//! once, under the most demanding of its users: something of the world
//! before what an avatar drawn in full wears, before what an impostor wears,
//! before what a too complex avatar wears (which is not drawn at all).

use super::{FastMap, GeomKey, GeomState, Scene, avatar_state};
use aurora_render::arena::MeshSpace;
use std::fmt::Write as _;

/// Distances from the camera the nearest user of a mesh is sorted by, in
/// metres; one more bucket holds what is farther.
pub const RINGS: [f32; 4] = [16.0, 32.0, 64.0, 128.0];

/// Who draws a geometry, the most demanding first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum User {
    World,
    WornFull,
    WornImpostor,
    WornTooComplex,
    /// Referenced, by no object: a fade's old level, a pin, a small scene.
    Other,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Share {
    pub count: usize,
    pub bytes: u64,
}

impl Share {
    fn add(&mut self, bytes: u64) {
        self.count += 1;
        self.bytes += bytes;
    }
}

#[derive(Default, Clone, PartialEq, Eq, Debug)]
pub struct Census {
    pub total: Share,
    /// No reference: kept for an object that may want it back.
    pub idle: Share,
    pub prims: Share,
    pub avatar_bodies: Share,
    pub other_kinds: Share,
    /// Meshes by level of detail, 0 the coarsest; the generated lighter
    /// versions of the high level apart.
    pub mesh_levels: [Share; 4],
    pub mesh_high_lighter: Share,
    /// Referenced meshes by their most demanding user.
    pub world: Share,
    pub worn_full: Share,
    pub worn_impostor: Share,
    pub worn_too_complex: Share,
    pub other_users: Share,
    /// Referenced meshes of the high level by the distance of their nearest
    /// user ([`RINGS`], then farther).
    pub high_by_distance: [Share; RINGS.len() + 1],
}

/// Frames a geometry had been unused when it was asked for again, after
/// its release: the keep that would have spared building it (at 60 frames
/// a second: 2, 4, 10 and 60 seconds), then longer.
pub const AGAIN: [u32; 4] = [120, 240, 600, 3600];

/// What the release of unused geometries costs: the geometries uploaded,
/// and among them those released earlier and built again.
#[derive(Default)]
pub struct Rebuilds {
    /// Scene frame each released geometry had its last user leave.
    released: FastMap<GeomKey, u32>,
    /// The geometries in the scene an object has drawn.
    drawn: std::collections::HashSet<GeomKey>,
    pub uploads: Share,
    pub freed: Share,
    /// Released without ever having been drawn.
    pub never_drawn: Share,
    pub again: [Share; AGAIN.len() + 1],
}

impl Rebuilds {
    pub(super) fn released(&mut self, key: GeomKey, unused_since: u32, bytes: u64, frame: u32) {
        self.freed.add(bytes);
        if !self.drawn.remove(&key) {
            self.never_drawn.add(bytes);
        }
        if self.released.len() >= 65536 {
            let oldest = AGAIN[AGAIN.len() - 1] * 2;
            self.released.retain(|_, since| frame.wrapping_sub(*since) <= oldest);
        }
        self.released.insert(key, unused_since);
    }

    pub(super) fn drawn(&mut self, key: GeomKey) {
        self.drawn.insert(key);
    }

    pub(super) fn uploaded(&mut self, key: &GeomKey, bytes: u64, frame: u32) {
        self.uploads.add(bytes);
        if let Some(since) = self.released.remove(key) {
            let unused = frame.wrapping_sub(since);
            let slot = AGAIN.iter().position(|&a| unused <= a).unwrap_or(AGAIN.len());
            self.again[slot].add(bytes);
        }
    }

    /// One line, megabytes and counts since the start.
    pub fn line(&self) -> String {
        let mb = |s: &Share| s.bytes / (1024 * 1024);
        let mut out = format!(
            "uploaded={} ({}) released={} ({}) never_drawn={} ({}) | built again after unused",
            mb(&self.uploads),
            self.uploads.count,
            mb(&self.freed),
            self.freed.count,
            mb(&self.never_drawn),
            self.never_drawn.count
        );
        for (i, s) in self.again.iter().enumerate() {
            match AGAIN.get(i) {
                Some(frames) => {
                    let _ = write!(out, " <={}s={} ({})", frames / 60, mb(s), s.count);
                }
                None => {
                    let _ = write!(out, " longer={} ({})", mb(s), s.count);
                }
            }
        }
        out
    }
}

/// How an object changed the geometry it draws.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    /// Nothing drawn before (or since it was released).
    First,
    Finer,
    Coarser,
    /// Another version of the same level: as uploaded, generated, lighter.
    Variant,
    Other,
}

const CHANGES: usize = 5;

pub fn change(old: Option<GeomKey>, new: GeomKey) -> Change {
    let level = |k: GeomKey| match k {
        GeomKey::Mesh { id, lod, alt } => Some((id.as_u128(), lod, alt)),
        GeomKey::Prim { hash, lod } | GeomKey::Sculpt { hash, lod } => Some((u128::from(hash), lod, 0)),
        _ => None,
    };
    match (old.map(level), level(new)) {
        (None, _) => Change::First,
        (Some(Some((a, la, va))), Some((b, lb, vb))) if a == b => match lb.cmp(&la) {
            std::cmp::Ordering::Greater => Change::Finer,
            std::cmp::Ordering::Less => Change::Coarser,
            std::cmp::Ordering::Equal if va != vb => Change::Variant,
            std::cmp::Ordering::Equal => Change::Other,
        },
        _ => Change::Other,
    }
}

/// The changes of geometry of the objects, and among them those that go
/// back to what the object drew just before ([`AGAIN`]'s ten seconds): an
/// object that flips between two geometries has each one released and
/// built again.
#[derive(Default)]
pub struct Flips {
    /// Per object: what it drew before its last change, and the frame.
    before: FastMap<usize, (GeomKey, u32)>,
    /// By [`Change`], worn then of the world.
    pub changes: [[usize; CHANGES]; 2],
    pub back: [[usize; CHANGES]; 2],
    /// Objects released while they drew something, and drawn again with
    /// the same geometry within the ten seconds.
    pub released: usize,
    pub released_back: usize,
    samples: usize,
}

impl Flips {
    /// Object `idx` goes from `old` to `new`; the sample of a way back is
    /// what `told` writes.
    pub(super) fn changed(
        &mut self,
        idx: usize,
        old: Option<GeomKey>,
        new: GeomKey,
        worn: bool,
        frame: u32,
        told: impl FnOnce() -> String,
    ) {
        let kind = change(old, new);
        let who = usize::from(!worn);
        self.changes[who][kind as usize] += 1;
        let recent = |since: u32| frame.wrapping_sub(since) <= AGAIN[2];
        match self.before.get(&idx) {
            Some(&(before, since)) if before == new && recent(since) => {
                if old.is_none() {
                    self.released_back += 1;
                } else {
                    self.back[who][kind as usize] += 1;
                }
                if self.samples < 8 {
                    self.samples += 1;
                    log::info!(
                        "geometry flip: object {idx} back to {new:?} after {} frames, from {old:?} | {}",
                        frame.wrapping_sub(since),
                        told()
                    );
                }
            }
            _ => {}
        }
        match old {
            Some(old) => {
                self.before.insert(idx, (old, frame));
            }
            None => {
                self.before.remove(&idx);
            }
        }
    }

    pub(super) fn released(&mut self, idx: usize, drew: GeomKey, frame: u32) {
        self.released += 1;
        self.before.insert(idx, (drew, frame));
    }

    /// One line, counts since the start; lets the log sample again.
    pub fn line(&mut self) -> String {
        self.samples = 0;
        if self.before.len() > 262_144 {
            self.before.clear();
        }
        let mut out = String::new();
        for (who, name) in ["worn", "world"].iter().enumerate() {
            let (c, b) = (self.changes[who], self.back[who]);
            let _ = write!(
                out,
                "{name} first={} finer={}/{} coarser={}/{} variant={}/{} other={}/{} | ",
                c[0], c[1], b[1], c[2], b[2], c[3], b[3], c[4], b[4]
            );
        }
        let _ = write!(
            out,
            "released={}/{} (changes / of them back within 10 s)",
            self.released, self.released_back
        );
        out
    }
}

pub(super) fn bytes_of(geom: &super::GpuGeom) -> u64 {
    MeshSpace::from_faces(geom.faces.iter().flatten().map(|f| (f.vertex_count, f.index_count))).bytes()
}

fn ring(distance: f32) -> usize {
    RINGS.iter().position(|&r| distance < r).unwrap_or(RINGS.len())
}

impl Scene {
    pub fn geometry_census(&self) -> Census {
        let eye = self.loading.pose_eye;
        let mut users: FastMap<GeomKey, (User, f32)> = FastMap::default();
        for g in &self.gpu {
            let user = match g.owner_avatar.filter(|_| !g.is_avatar && !g.hud) {
                None => User::World,
                Some(owner) => match self.gpu.get(owner).map(|a| a.cull_state) {
                    Some(st) if st & avatar_state::TOO_COMPLEX != 0 => User::WornTooComplex,
                    Some(st) if st & avatar_state::FULL != 0 => User::WornFull,
                    Some(_) => User::WornImpostor,
                    None => User::World,
                },
            };
            let distance = (g.center.distance(eye) - g.radius).max(0.0);
            for key in [g.geom, g.stand_in].into_iter().flatten().chain(g.morph_geoms.iter().copied()) {
                let e = users.entry(key).or_insert((user, distance));
                e.0 = e.0.min(user);
                e.1 = e.1.min(distance);
            }
        }
        let mut c = Census::default();
        for (key, entry) in &self.geoms {
            let GeomState::Ready(geom) = &entry.state else {
                continue;
            };
            let bytes = bytes_of(geom);
            c.total.add(bytes);
            if entry.refs == 0 {
                c.idle.add(bytes);
            }
            let GeomKey::Mesh { lod, alt, .. } = *key else {
                match key {
                    GeomKey::Prim { .. } | GeomKey::Flexible { .. } | GeomKey::Sculpt { .. } | GeomKey::SculptPlaceholder { .. } => {
                        c.prims.add(bytes);
                    }
                    GeomKey::AvatarPart { .. } | GeomKey::AvatarMorph { .. } => c.avatar_bodies.add(bytes),
                    _ => c.other_kinds.add(bytes),
                }
                continue;
            };
            if lod >= 3 && alt > 0 {
                c.mesh_high_lighter.add(bytes);
            } else {
                c.mesh_levels[usize::from(lod.min(3))].add(bytes);
            }
            if entry.refs == 0 {
                continue;
            }
            let (user, distance) = users.get(key).copied().unwrap_or((User::Other, f32::MAX));
            match user {
                User::World => c.world.add(bytes),
                User::WornFull => c.worn_full.add(bytes),
                User::WornImpostor => c.worn_impostor.add(bytes),
                User::WornTooComplex => c.worn_too_complex.add(bytes),
                User::Other => c.other_users.add(bytes),
            }
            if lod >= 3 && user != User::Other {
                c.high_by_distance[ring(distance)].add(bytes);
            }
        }
        c
    }

    /// While profiling, the census in the log every ten seconds.
    pub(super) fn tell_geometry_census(&mut self, now: std::time::Instant) {
        static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
        if !crate::frame_profile::collecting() {
            return;
        }
        let Ok(mut last) = LAST.lock() else {
            return;
        };
        if last.is_some_and(|t| now.saturating_duration_since(t) < std::time::Duration::from_secs(10)) {
            return;
        }
        *last = Some(now);
        log::info!("geometry census: {}", self.geometry_census().line());
        log::info!("geometry rebuilds: {}", self.geom_rebuilds.line());
        log::info!("geometry flips: {}", self.geom_flips.line());
        log::info!("geometry refine: {}", self.refine.line());
    }
}

impl Census {
    /// One line, megabytes (and counts where they tell something).
    pub fn line(&self) -> String {
        let mb = |s: &Share| s.bytes / (1024 * 1024);
        let mut out = String::new();
        let _ = write!(
            out,
            "total={} ({}) idle={} | prims={} avatar_bodies={} other={} | mesh lod0={} lod1={} lod2={} lod3={} ({}) lod3_lighter={} ({}) \
             | used by world={} worn_full={} worn_impostor={} worn_too_complex={} other={} | lod3 by distance",
            mb(&self.total),
            self.total.count,
            mb(&self.idle),
            mb(&self.prims),
            mb(&self.avatar_bodies),
            mb(&self.other_kinds),
            mb(&self.mesh_levels[0]),
            mb(&self.mesh_levels[1]),
            mb(&self.mesh_levels[2]),
            mb(&self.mesh_levels[3]),
            self.mesh_levels[3].count,
            mb(&self.mesh_high_lighter),
            self.mesh_high_lighter.count,
            mb(&self.world),
            mb(&self.worn_full),
            mb(&self.worn_impostor),
            mb(&self.worn_too_complex),
            mb(&self.other_users),
        );
        for (i, s) in self.high_by_distance.iter().enumerate() {
            match RINGS.get(i) {
                Some(r) => {
                    let _ = write!(out, " <{r:.0}m={}", mb(s));
                }
                None => {
                    let _ = write!(out, " farther={}", mb(s));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rings_sort_by_distance() {
        assert_eq!(ring(0.0), 0);
        assert_eq!(ring(15.9), 0);
        assert_eq!(ring(16.0), 1);
        assert_eq!(ring(100.0), 3);
        assert_eq!(ring(500.0), RINGS.len());
        assert_eq!(ring(f32::MAX), RINGS.len());
    }

    #[test]
    fn a_geometry_built_again_is_counted_by_how_long_it_was_unused() {
        let key = |hash| GeomKey::Prim { hash, lod: 3 };
        let mut r = Rebuilds::default();
        r.uploaded(&key(1), 1 << 20, 10);
        r.drawn(key(1));
        r.released(key(1), 100, 1 << 20, 130);
        r.released(key(2), 100, 2 << 20, 130);
        // asked for again 3 s after its last user left, and 50 s after
        r.uploaded(&key(1), 1 << 20, 280);
        r.uploaded(&key(2), 2 << 20, 3100);
        // (and only once: it is in the scene again)
        r.uploaded(&key(1), 1 << 20, 290);
        assert_eq!(r.again[1], Share { count: 1, bytes: 1 << 20 });
        assert_eq!(r.again[3], Share { count: 1, bytes: 2 << 20 });
        assert_eq!(
            r.line(),
            "uploaded=5 (4) released=3 (2) never_drawn=2 (1) | built again after unused <=2s=0 (0) <=4s=1 (1) <=10s=0 (0) <=60s=2 (1) longer=0 (0)"
        );
    }

    #[test]
    fn an_object_going_back_to_its_geometry_is_a_flip() {
        let mesh = |lod, alt| GeomKey::Mesh {
            id: uuid::Uuid::from_u128(7),
            lod,
            alt,
        };
        assert_eq!(change(None, mesh(3, 0)), Change::First);
        assert_eq!(change(Some(mesh(2, 0)), mesh(3, 0)), Change::Finer);
        assert_eq!(change(Some(mesh(3, 0)), mesh(1, 0)), Change::Coarser);
        assert_eq!(change(Some(mesh(3, 0)), mesh(3, 2)), Change::Variant);
        let mut f = Flips::default();
        let no = String::new;
        f.changed(4, None, mesh(3, 0), true, 10, no);
        f.changed(4, Some(mesh(3, 0)), mesh(3, 1), true, 100, no);
        // back to the original two seconds later, then to the lighter again
        f.changed(4, Some(mesh(3, 1)), mesh(3, 0), true, 220, no);
        f.changed(4, Some(mesh(3, 0)), mesh(3, 1), true, 300, no);
        // (a change after a minute is not one)
        f.changed(4, Some(mesh(3, 1)), mesh(3, 0), true, 5000, no);
        assert_eq!(f.changes[0][Change::Variant as usize], 4);
        assert_eq!(f.back[0][Change::Variant as usize], 2);
        // released and drawn again with the same geometry
        f.released(9, mesh(2, 0), 100);
        f.changed(9, None, mesh(2, 0), false, 160, no);
        assert_eq!((f.released, f.released_back), (1, 1));
        assert!(
            f.line()
                .starts_with("worn first=1 finer=0/0 coarser=0/0 variant=4/2 other=0/0 | world first=1")
        );
    }

    #[test]
    fn the_most_demanding_user_wins() {
        assert!(User::World < User::WornFull && User::WornFull < User::WornImpostor);
        assert!(User::WornImpostor < User::WornTooComplex && User::WornTooComplex < User::Other);
    }

    #[test]
    fn the_line_names_every_share() {
        let mut c = Census::default();
        c.total.add(300 << 20);
        c.mesh_levels[3].add(200 << 20);
        c.worn_impostor.add(120 << 20);
        c.high_by_distance[RINGS.len()].add(64 << 20);
        let line = c.line();
        assert!(line.starts_with("total=300 (1) idle=0"), "{line}");
        assert!(line.contains("lod3=200 (1)") && line.contains("worn_impostor=120"), "{line}");
        assert!(line.ends_with("<16m=0 <32m=0 <64m=0 <128m=0 farther=64"), "{line}");
    }
}
