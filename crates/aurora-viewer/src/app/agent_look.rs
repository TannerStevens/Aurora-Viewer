//! The pictures Agent Link's assistant asked for and the user agreed to
//! (`mcp/look.rs`, docs/AGENT_LINK.md): the user's own avatar alone, from a
//! camera and in a light of their own, in one frame the window never shows.
//!
//! Nothing of the user's is written: the frame takes its view as the Avatar
//! Studio does, without the camera; the avatar is alone for that frame only
//! (`Isolation::set_alone`), and put back as soon as it is drawn, and again at
//! the next frame whatever happened to this one.

use super::App;
use crate::avatar_studio::{FOV, NEAR, View};
use crate::mcp::look::{self, Angle, Readiness};
use crate::snapshot::{portrait, save};
use crate::world::env::Environment;
use aurora_mcp::job::JobId;
use aurora_mcp::output::{Picture, Thumbnail};
use aurora_render::{FrameParams, Renderer};
use crossbeam_channel::{Receiver, TryRecvError};
use glam::{Vec2, Vec3};
use std::time::{Duration, Instant};

/// The light behind the camera, to its side and high, as the outfit
/// portraits' studio light.
const KEY_SIDE: f32 = 30.0;
const KEY_HEIGHT: f32 = 40.0;
/// The camera steps back this much from the portraits' framing: big hair, a
/// hat or horns are what the assistant is asked about, the joints do not say.
const ROOM: f32 = 1.12;
const ROOM_FACE: f32 = 1.25;
/// The plain background, neither dark nor light: hair and clothes of both
/// kinds stand out.
const BACKDROP: [u8; 3] = [0x7c, 0x84, 0x94];
/// Without a frame for this long, no picture is waited for.
const NO_FRAME: Duration = Duration::from_secs(3);
/// The best first; a picture of an avatar at 1024 pixels is far under the
/// limit with it.
const QUALITIES: [u8; 7] = [88, 78, 66, 50, 35, 20, 10];
/// Long side of the picture shown in the activity.
const THUMBNAIL: u32 = 128;

/// A picture asked of the renderer.
struct Asked {
    job: JobId,
    angle: Angle,
    view: View,
}

#[derive(Default)]
pub(super) struct AgentLook {
    asked: Option<Asked>,
    /// The view this frame is drawn from, when it is the picture's.
    carried: Option<View>,
    /// The frame after a picture's: nothing moved from one to the other.
    cut: bool,
    encoding: Option<(JobId, Receiver<Option<Picture>>)>,
    /// The last frame laid out, and whether a picture could be taken in it.
    last: Option<(Instant, Readiness)>,
}

impl AgentLook {
    /// This frame's view, when it is a picture's.
    pub(super) fn view(&self) -> Option<View> {
        self.carried
    }
}

/// The camera of a picture: fixed, level, from the angle asked.
fn view(joints: &portrait::Joints, angle: Angle) -> View {
    let (framing, turn) = angle.framing();
    let (eye, target) = portrait::frame_turned(joints, framing, turn, FOV);
    let room = if angle == Angle::Face { ROOM_FACE } else { ROOM };
    let eye = target + (eye - target) * room;
    let dir = (target - eye).normalize_or(Vec3::X);
    View {
        floor: joints.pelvis,
        eye,
        target,
        view: glam::camera::rh::view::look_to_mat4(eye, dir, Vec3::Z),
        proj: glam::camera::rh::proj::directx::perspective_infinite_reverse(FOV, 1.0, NEAR),
    }
}

/// Where the light comes from.
fn sun(view: &View) -> Vec3 {
    let toward = (view.eye - view.target).truncate();
    let yaw = toward.y.atan2(toward.x) + KEY_SIDE.to_radians();
    Vec3::new(yaw.cos(), yaw.sin(), KEY_HEIGHT.to_radians().tan()).normalize()
}

/// The pixels as the picture sent, on a worker: on a plain background (a
/// JPEG has no transparency), and small enough for the link. None: nothing
/// was drawn, or it cannot be made that small.
fn encode(name: &'static str, (width, height): (u32, u32), mut pixels: Vec<u8>) -> Option<Picture> {
    if pixels.as_chunks::<4>().0.iter().all(|px| px[3] == 0) {
        return None;
    }
    portrait::flatten(&mut pixels, BACKDROP);
    let (w, h, rgba) = save::downscale(width, height, &pixels, THUMBNAIL);
    let thumbnail = Thumbnail {
        width: w,
        height: h,
        rgba: rgba.into(),
    };
    QUALITIES.into_iter().find_map(|quality| {
        let jpeg = save::encode_jpeg(width, height, &pixels, quality)
            .inspect_err(|e| log::warn!("agent link: picture not encoded: {e}"))
            .ok()?;
        Picture::new(name, (width, height), jpeg, thumbnail.clone())
    })
}

impl App {
    /// Whether a picture could be taken now, as the last frame found it: the
    /// renderer is the frame's while the link runs.
    pub(super) fn agent_look_readiness(&self) -> Readiness {
        match self.agent_look.last {
            Some((at, readiness)) if at.elapsed() <= NO_FRAME => readiness,
            _ => Readiness::No(look::NOT_DRAWN),
        }
    }

    /// What the user does with the photo tools, the Director or the Avatar
    /// Studio goes first.
    fn agent_look_ready(&self, renderer: &Renderer, minimized: bool) -> Readiness {
        if renderer.vr_engaged() {
            return Readiness::No(look::IN_VR);
        }
        if minimized || self.drawing_paused() {
            return Readiness::No(look::NOT_DRAWN);
        }
        if self.agent_look_yields(renderer) {
            return Readiness::Busy;
        }
        let own = self.world.objects.index_of_uuid(&self.world.agent_id);
        if own.is_none() || self.scene.loading_avatars().contains_key(&self.world.agent_id) || self.portrait_joints().is_none() {
            return Readiness::No(look::LOADING);
        }
        Readiness::Ready
    }

    fn agent_look_yields(&self, renderer: &Renderer) -> bool {
        let covered = !matches!(self.screen, super::Screen::World) || self.tp_overlay.as_ref().is_some_and(|o| o.end.is_none());
        let photo = !self.snapshots.looking() && self.photo_work_pending(renderer);
        covered
            || photo
            || self.photo_busy()
            || self.capture_360.capturing()
            || self.director_playing()
            || self.director_filming()
            || self.outfit_portrait.is_some()
            || self.outfit_batch.is_some()
            || self.inventory_images.photo_pending()
            || self.avatar_studio.active
            || self.studio_transition.busy()
    }

    /// Before the frame's photo is laid out (`App::photo_frame`): the picture
    /// to take is asked as one.
    pub(super) fn agent_look_frame(&mut self, renderer: &mut Renderer, minimized: bool) {
        self.agent_look.last = Some((Instant::now(), self.agent_look_ready(renderer, minimized)));
        self.agent_look_restore();
        if std::mem::take(&mut self.agent_look.cut) {
            renderer.cut_motion_history();
        }
        let failed = self.snapshots.take_look_failed();
        if let Some((job, picture)) = self.agent_look_encoded() {
            self.mcp.look.put(job, picture.ok_or(look::FAILED));
        }
        // the user's own photo took its place: taken again once it is done
        if self.agent_look.asked.is_some() && !self.snapshots.looking() {
            // (its answer, still to come, is not theirs)
            renderer.drop_snapshot();
            let asked = self.agent_look.asked.take();
            if let Some(asked) = asked.filter(|_| failed) {
                self.mcp.look.put(asked.job, Err(look::FAILED));
            }
        }
        let next = self.mcp.look.next().filter(|_| !self.agent_look_yields(renderer));
        if let Some(asked) = &self.agent_look.asked {
            // its job ended or waits, or the user started something
            if next != Some((asked.job, asked.angle)) {
                self.agent_look.asked = None;
                self.snapshots.drop_look(renderer);
            }
            return;
        }
        // (a click on its way is looked for in the window's own view)
        if self.agent_look.encoding.is_some() || renderer.picks_waiting() {
            return;
        }
        let Some((job, angle)) = next else { return };
        let Some(joints) = self.portrait_joints() else {
            self.mcp.look.put(job, Err(look::LOADING));
            return;
        };
        self.photo_job(super::snapshot::Purpose::Look, renderer);
        if self.snapshots.looking() {
            self.agent_look.asked = Some(Asked {
                job,
                angle,
                view: view(&joints, angle),
            });
        }
    }

    /// Once the frame's photo is known: this frame is the picture's, or the
    /// window's. In the picture's, the avatar is alone.
    pub(super) fn agent_look_carry(&mut self, photo: bool, renderer: &mut Renderer) {
        let Some(asked) = self.agent_look.asked.as_ref().filter(|_| photo && self.snapshots.looking()) else {
            return;
        };
        self.agent_look.carried = Some(asked.view);
        self.agent_look.cut = true;
        self.world.photo_isolation.set_alone(Some(self.world.agent_id));
        renderer.cut_motion_history();
    }

    /// The user's view and isolation, as they are.
    pub(super) fn agent_look_restore(&mut self) {
        self.agent_look.carried = None;
        self.world.photo_isolation.set_alone(None);
    }

    /// The picture's light, whatever the region's.
    pub(super) fn agent_look_light(view: &View) -> Environment {
        Environment::from_eep(
            &crate::world::eep::SkyFrame::with_sun(sun(view)),
            &crate::world::eep::WaterFrame::default(),
            Vec2::ZERO,
            64.0,
        )
    }

    /// The avatar alone in its frame: nothing of the place, no overlay, no
    /// effect of the lens or the weather.
    pub(super) fn agent_look_render(&mut self, fp: &mut FrameParams) {
        fp.exposure = 1.0;
        fp.exposure_lock = true;
        fp.bloom = 0.0;
        fp.sun_rays = 0.0;
        fp.fog_density = 0.0;
        fp.dof = None;
        fp.motion_blur = None;
        fp.mirror = None;
        fp.cutout = true;
        fp.cutout_key = None;
        fp.cutout_alpha = false;
        fp.wireframe = false;
        fp.debug_glow = false;
        fp.debug = Default::default();
        fp.rain = 0.0;
        fp.debris = None;
        fp.fog = None;
        fp.clouds = None;
        fp.rlva_overlays.clear();
        let lists = &mut self.scene.lists;
        crate::scene::avatar_studio::hide_region_terrain(lists);
        lists.water.clear();
        lists.water_events.clear();
        lists.water_contacts.clear();
        lists.water_ground = Default::default();
        lists.particles.clear();
        lists.land_overlay.clear();
        lists.creation_preview.clear();
        lists.physics_shapes.clear();
    }

    /// The picture is drawn: encoded on a worker, then the assistant's.
    pub(super) fn agent_look_drawn(&mut self, size: (u32, u32), pixels: Vec<u8>) {
        let Some(asked) = self.agent_look.asked.take() else {
            return;
        };
        let (tx, rx) = crossbeam_channel::bounded(1);
        let name = asked.angle.name();
        std::thread::spawn(move || {
            let _ = tx.send(encode(name, size, pixels));
        });
        self.agent_look.encoding = Some((asked.job, rx));
    }

    fn agent_look_encoded(&mut self) -> Option<(JobId, Option<Picture>)> {
        let (job, rx) = self.agent_look.encoding.as_ref()?;
        let picture = match rx.try_recv() {
            Ok(picture) => picture,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
        };
        let job = *job;
        self.agent_look.encoding = None;
        Some((job, picture))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurora_mcp::output::MAX_PICTURE_BYTES;

    fn standing(facing: f32) -> portrait::Joints {
        portrait::Joints {
            skull: Vec3::new(0.0, 0.0, 1.70),
            head: Vec3::new(0.0, 0.0, 1.62),
            neck: Vec3::new(0.0, 0.0, 1.50),
            chest: Vec3::new(0.0, 0.0, 1.30),
            pelvis: Vec3::new(0.0, 0.0, 1.0),
            feet: vec![Vec3::new(0.05, 0.1, 0.08), Vec3::new(0.05, -0.1, 0.08)],
            arms: Vec::new(),
            facing,
        }
    }

    #[test]
    fn each_angle_looks_from_its_own_side() {
        // an avatar that faces +X has its left hand toward +Y
        for (angle, side) in [
            (Angle::Front, Vec3::X),
            (Angle::Back, Vec3::NEG_X),
            (Angle::Left, Vec3::Y),
            (Angle::Right, Vec3::NEG_Y),
            (Angle::Face, Vec3::X),
        ] {
            let v = view(&standing(0.0), angle);
            let toward = (v.eye - v.target).normalize();
            assert!(toward.dot(side) > 0.999, "{angle:?}: {toward}");
            // the target in the middle of the picture, ahead of the camera
            let at = v.view.transform_point3(v.target);
            assert!(at.x.abs() < 1e-4 && at.y.abs() < 1e-4 && at.z < 0.0, "{angle:?}: {at}");
            // and lit from the camera's side
            assert!(sun(&v).truncate().dot(toward.truncate()) > 0.5, "{angle:?}");
        }
        let distance = |angle| {
            let v = view(&standing(0.0), angle);
            v.eye.distance(v.target)
        };
        assert!(distance(Angle::Face) < distance(Angle::Front) * 0.5);
        // it turns with the avatar
        let turned = view(&standing(std::f32::consts::FRAC_PI_2), Angle::Front);
        assert!((turned.eye - turned.target).normalize().dot(Vec3::Y) > 0.999);
    }

    #[test]
    fn a_picture_is_flat_and_small_enough_or_there_is_none() {
        let side = 256u32;
        assert!(
            encode("front", (side, side), vec![0; (side * side * 4) as usize]).is_none(),
            "nothing drawn"
        );
        // noise, the worst there is for a JPEG
        let mut seed = 1u32;
        let noise = (0..1024 * 1024 * 4)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if i % 4 == 3 { 255 } else { (seed >> 24) as u8 }
            })
            .collect();
        let picture = encode("back", (1024, 1024), noise).expect("a lower quality fits");
        assert!(picture.jpeg().len() <= MAX_PICTURE_BYTES);
        assert_eq!(picture.name(), "back");
        let small = picture.thumbnail();
        assert_eq!((small.width, small.height), (THUMBNAIL, THUMBNAIL));
        // the empty part shows the plain background
        let mut half = vec![0u8; (side * side * 4) as usize];
        half[..4].copy_from_slice(&[255; 4]);
        let picture = encode("face", (side, side), half).expect("a picture");
        let last = picture.thumbnail().rgba.last_chunk::<4>().copied().expect("a pixel");
        let [r, g, b] = BACKDROP;
        assert_eq!(last, [r, g, b, 255]);
    }
}
