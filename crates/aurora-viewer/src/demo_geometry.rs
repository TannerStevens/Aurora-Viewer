//! AURORA_DEMO_GEOMETRY=<mb>[,<mb per second>[,<seconds>]]: geometry load test. As when
//! a crowded region arrives, meshes keep entering the geometry arena until
//! it holds `mb` megabytes of them (vertices and indices), at 25 MB a
//! second unless told otherwise (KB: about 22 MB a second for 35
//! s). The arena outgrows its buffers several times on the way: read the
//! `vertex arena grown to` lines of the log and, with AURORA_PROFILE=1,
//! `frame_max`, `r_acquire` and `r_resources` in `max:` around them. The
//! meshes are not drawn: only the arena's growth is measured, in the frames
//! of the ordinary demo.
//!
//! With `seconds`, the crowd leaves that long after the last mesh: all the
//! meshes are freed but one in sixteen, which stay scattered over the
//! arena as the meshes of the place one teleports to do. The arena is then
//! many times larger than what it holds, and its end is in use: what a
//! compaction is for (aurora-render, arena/compact.rs). Under a small
//! video memory budget (`AURORA_VRAM_BUDGET_MB`), read the texture
//! pressure before and after the `geometry arena compacted` line.

use aurora_render::{MeshAlloc, Renderer, Vertex};
use std::time::{Duration, Instant};

/// Not before this frame, nor before this long after the scenario was
/// first driven (the loading screen still covers the view).
const FIRST_FRAME: u64 = 300;
const FIRST_AFTER: Duration = Duration::from_secs(4);
/// One mesh: about the most a face holds with 16-bit indices.
const VERTICES: usize = 60_000;
const INDICES: usize = 180_000;
const MESH_BYTES: u64 = (VERTICES * std::mem::size_of::<Vertex>() + INDICES * 2) as u64;
const MB: f64 = 1024.0 * 1024.0;

pub struct GeometryDemo {
    total: u64,
    /// Bytes a second.
    rate: f64,
    armed: Option<Instant>,
    started: Option<Instant>,
    held: Vec<MeshAlloc>,
    done: bool,
    /// When the crowd leaves, once the load is done, and how long after.
    leave: Option<f64>,
    leaves_at: Option<Instant>,
    vertices: Vec<Vertex>,
    indices: Vec<u16>,
}

/// The meshes that stay when the crowd leaves: one in this many.
const STAY: usize = 16;

/// `<mb>[,<mb per second>[,<seconds>]]`: megabytes to load (800 if not a
/// number), how fast (25), and how long after the last one the crowd
/// leaves (never without it).
fn parse(value: &str) -> (f64, f64, Option<f64>) {
    let mut parts = value.split(',').map(|p| p.trim().parse::<f64>().ok().filter(|v| *v > 0.0));
    let total = parts.next().flatten().unwrap_or(800.0);
    let rate = parts.next().flatten().unwrap_or(25.0);
    (total, rate, parts.next().flatten())
}

impl GeometryDemo {
    /// The meshes it holds in the arena, which a compaction moves
    /// (scene/geometry_move.rs).
    pub fn held_mut(&mut self) -> &mut [MeshAlloc] {
        &mut self.held
    }

    pub fn from_env() -> Option<Self> {
        let (total, rate, leave) = parse(&std::env::var("AURORA_DEMO_GEOMETRY").ok()?);
        Some(GeometryDemo {
            total: (total * MB) as u64,
            rate: rate * MB,
            armed: None,
            started: None,
            held: Vec::new(),
            done: false,
            leave,
            leaves_at: None,
            vertices: (0..VERTICES)
                .map(|k| Vertex::new([k as f32 * 1e-3, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0]))
                .collect(),
            indices: (0..INDICES).map(|k| (k % VERTICES) as u16).collect(),
        })
    }

    pub fn tick(&mut self, frame: u64, renderer: &mut Renderer) {
        let armed = *self.armed.get_or_insert_with(Instant::now);
        if self.leaves_at.is_some_and(|at| Instant::now() >= at) {
            self.leaves_at = None;
            let before = self.held.len();
            let mut n = 0;
            self.held.retain(|&mesh| {
                n += 1;
                let stays = n % STAY == 0;
                if !stays {
                    renderer.free_mesh(mesh);
                }
                stays
            });
            log::info!(
                "demo geometry: the crowd left, {} meshes freed, {} stay",
                before - self.held.len(),
                self.held.len()
            );
        }
        if self.done || frame < FIRST_FRAME || armed.elapsed() < FIRST_AFTER {
            return;
        }
        let started = *self.started.get_or_insert_with(Instant::now);
        let due = ((started.elapsed().as_secs_f64() * self.rate) as u64).min(self.total);
        while self.held.len() as u64 * MESH_BYTES < due {
            let Some(mesh) = renderer.upload_mesh(&self.vertices, &self.indices) else {
                log::warn!("demo geometry: no room left in the arena after {} meshes", self.held.len());
                self.done = true;
                return;
            };
            self.held.push(mesh);
        }
        if self.held.len() as u64 * MESH_BYTES >= self.total {
            self.done = true;
            self.leaves_at = self.leave.map(|after| Instant::now() + Duration::from_secs_f64(after));
            log::info!(
                "demo geometry: {} meshes, {:.0} MB in the arena after {:.1} s",
                self.held.len(),
                (self.held.len() as u64 * MESH_BYTES) as f64 / MB,
                started.elapsed().as_secs_f64()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn value_gives_the_load_and_its_rate() {
        assert_eq!(super::parse("400"), (400.0, 25.0, None));
        assert_eq!(super::parse("1200, 100"), (1200.0, 100.0, None));
        assert_eq!(super::parse("1"), (1.0, 25.0, None));
        assert_eq!(super::parse("x,-3"), (800.0, 25.0, None));
        assert_eq!(super::parse("1200,100,8"), (1200.0, 100.0, Some(8.0)));
    }
}
