//! Through the core, with an application that draws nothing: the pictures
//! are made up.

use super::*;
use crate::mcp::{Around, Providers, Viewer, all_providers, image};
use crate::world::World;
use aurora_mcp::budget::Limits;
use aurora_mcp::job::State;
use aurora_mcp::output::{MAX_PICTURE_BYTES, Thumbnail};
use aurora_mcp::policy::Attended;
use aurora_mcp::session::Choice;
use aurora_mcp::{Core, Now, Reply};

struct Test {
    core: Core,
    providers: Providers,
    world: World,
    around: Around,
    desk: Desk,
    readiness: Readiness,
    start: Instant,
    milliseconds: u64,
}

fn picture(angle: Angle, bytes: usize) -> Picture {
    let thumbnail = Thumbnail {
        width: 1,
        height: 1,
        rgba: vec![0; 4].into(),
    };
    Picture::new(angle.name(), (1024, 1024), vec![7; bytes], thumbnail).expect("within the limit")
}

fn of(angles: &[&str]) -> Value {
    json!({ "angles": angles })
}

impl Test {
    fn new() -> Test {
        let start = Instant::now();
        let now = Now { instant: start, unix: 0 };
        let mut core = Core::new(Limits::default(), Default::default(), now);
        let providers = Providers::new(all_providers(), &mut core);
        let mut test = Test {
            core,
            providers,
            world: World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load())),
            around: Around {
                attended: Attended::Present,
                ..Around::default()
            },
            desk: Desk::default(),
            readiness: Readiness::Ready,
            start,
            milliseconds: 0,
        };
        test.with(crate::mcp::tests::connect);
        test
    }

    fn with<R>(&mut self, act: impl FnOnce(&mut Core, &mut Viewer<'_>, Now) -> R) -> R {
        let now = Now {
            instant: self.start + Duration::from_millis(self.milliseconds),
            unix: self.milliseconds / 1000,
        };
        self.desk.frame(self.readiness);
        let mut sends = Vec::new();
        let mut viewer = Viewer {
            providers: &mut self.providers,
            world: &mut self.world,
            around: &self.around,
            look: &mut self.desk,
            sends: &mut sends,
            log: None,
        };
        let result = act(&mut self.core, &mut viewer, now);
        assert!(sends.is_empty(), "a look sends nothing to the grid");
        result
    }

    /// Far enough from the call before for the rate.
    fn call(&mut self, args: Value) -> Reply {
        self.milliseconds += 11_000;
        self.with(|core, viewer, now| core.call(viewer, 1, 1, "look_at_me", args, now))
            .expect("no land needed")
    }

    fn asked(&mut self, angles: &[&str]) -> JobId {
        match self.call(of(angles)) {
            Reply::Pending(job) => job,
            other => panic!("{other:?}"),
        }
    }

    fn answer(&mut self, job: JobId, approved: bool) {
        self.with(|core, viewer, now| core.answer(viewer, job, approved, now));
    }

    fn frames(&mut self, seconds: u64) {
        for _ in 0..seconds * 4 {
            self.milliseconds += 250;
            self.with(|core, viewer, now| core.poll(viewer, now));
        }
    }

    fn status(&mut self, job: JobId) -> Reply {
        self.milliseconds += 1000;
        let args = json!({ "job": job.to_string() });
        self.with(|core, viewer, now| core.call(viewer, 1, 1, "job_status", args, now))
            .expect("an answer")
    }

    fn state(&self, id: JobId) -> &State {
        self.core.jobs().find(|(job, ..)| *job == id).expect("the job").2
    }
}

#[test]
fn only_a_list_of_known_angles_each_once_is_asked_for() {
    let mut t = Test::new();
    assert!(matches!(t.call(json!({})), Reply::Refused(Refusal::BadArguments(_))));
    for wrong in [
        of(&[]),
        of(&["front", "front"]),
        of(&["above"]),
        json!({ "angles": "front" }),
        json!({ "angles": [1] }),
        of(&["front", "back", "left", "right", "face", "front"]),
    ] {
        assert_eq!(t.call(wrong.clone()), Reply::Refused(ANGLES), "{wrong}");
    }
    let job = t.asked(&["back", "face"]);
    let (_, prompt) = t.core.prompts().next().expect("a request");
    assert_eq!(prompt.count, 2);
    let shown: Vec<&Shown> = prompt.lines.iter().map(|line| &line.value).collect();
    assert_eq!(shown, [&Shown::Label("back"), &Shown::Label("face")]);
    // nothing is taken before the answer, nor after a no
    t.frames(1);
    assert_eq!(t.desk.next(), None);
    t.answer(job, false);
    t.frames(1);
    assert_eq!((t.desk.next(), t.desk.job()), (None, None));
}

#[test]
fn the_pictures_come_in_the_order_asked_and_once() {
    let mut t = Test::new();
    let job = t.asked(&["face", "front"]);
    t.answer(job, true);
    t.frames(1);
    for angle in [Angle::Face, Angle::Front] {
        assert_eq!(t.desk.next(), Some((job, angle)));
        t.desk.put(job, Ok(picture(angle, 10)));
        t.frames(1);
    }
    assert_eq!(t.desk.job(), None, "the desk is free");
    let first = t.status(job);
    let names: Vec<&str> = first.pictures().iter().map(Picture::name).collect();
    assert_eq!(names, ["face", "front"]);
    assert!(t.status(job).pictures().is_empty());
}

#[test]
fn every_look_is_asked_whatever_the_user_allowed_before() {
    let mut t = Test::new();
    let now = Now { instant: t.start, unix: 0 };
    t.core.choose(Choice::SmallChanges, true, now);
    for _ in 0..3 {
        let job = t.asked(&["front"]);
        assert!(matches!(t.state(job), State::Asking));
        t.answer(job, true);
        t.frames(1);
        t.desk.put(job, Ok(picture(Angle::Front, 10)));
        t.frames(1);
        assert!(matches!(t.state(job), State::Done(_)));
    }
}

#[test]
fn what_cannot_be_drawn_is_refused_before_the_user_is_asked() {
    let mut t = Test::new();
    t.readiness = Readiness::No(NOT_DRAWN);
    assert_eq!(t.call(of(&["front"])), Reply::Refused(NOT_DRAWN));
    t.readiness = Readiness::Busy;
    assert_eq!(t.call(of(&["front"])), Reply::Refused(BUSY));
    t.readiness = Readiness::Ready;
    t.around.attended = Attended::Away;
    assert_eq!(t.call(of(&["front"])), Reply::Refused(Refusal::Away));
    assert!(t.core.prompts().next().is_none());
}

#[test]
fn it_waits_for_the_users_own_photo_but_not_forever() {
    let mut t = Test::new();
    let job = t.asked(&["front"]);
    t.answer(job, true);
    t.readiness = Readiness::Busy;
    t.frames(10);
    assert_eq!(t.desk.next(), None);
    t.readiness = Readiness::Ready;
    t.frames(1);
    assert_eq!(t.desk.next(), Some((job, Angle::Front)));
    t.readiness = Readiness::Busy;
    t.frames(16);
    assert!(matches!(t.state(job), State::Failed(why) if *why == BUSY));
    assert_eq!(t.desk.job(), None);
}

#[test]
fn a_window_minimized_or_a_failure_ends_it_at_once() {
    let mut t = Test::new();
    let job = t.asked(&["front"]);
    t.answer(job, true);
    t.frames(1);
    t.readiness = Readiness::No(NOT_DRAWN);
    t.frames(1);
    assert!(matches!(t.state(job), State::Failed(why) if *why == NOT_DRAWN));
    t.readiness = Readiness::Ready;
    let job = t.asked(&["front", "back"]);
    t.answer(job, true);
    t.frames(1);
    t.desk.put(job, Ok(picture(Angle::Front, 10)));
    t.desk.put(job, Err(FAILED));
    t.frames(1);
    assert!(matches!(t.state(job), State::Failed(why) if *why == FAILED));
    assert!(t.status(job).pictures().is_empty(), "not half of them");
    // a picture that comes after the end goes nowhere
    t.desk.put(job, Ok(picture(Angle::Back, 10)));
    assert_eq!(t.desk.job(), None);
}

#[test]
fn a_cut_link_or_a_restriction_draws_nothing_more() {
    let mut t = Test::new();
    let job = t.asked(&["front"]);
    t.answer(job, true);
    t.frames(1);
    assert!(t.desk.next().is_some());
    t.around.attended = Attended::Away;
    t.frames(1);
    let away = t.desk.next();
    t.around.attended = Attended::Present;
    t.frames(1);
    assert!(away.is_none() && t.desk.next().is_some());
    t.with(|core, viewer, now| core.end(viewer, aurora_mcp::audit::End::Stopped, now));
    assert_eq!((t.desk.next(), t.desk.job()), (None, None));
}

/// Five of the largest pictures and their text, in one answer of the link.
#[test]
fn a_whole_request_fits_in_one_answer() {
    let mut t = Test::new();
    let names = Angle::ALL.map(Angle::name);
    let job = t.asked(&names);
    t.answer(job, true);
    t.frames(1);
    for angle in Angle::ALL {
        t.desk.put(job, Ok(picture(angle, MAX_PICTURE_BYTES)));
    }
    t.frames(1);
    let reply = t.status(job);
    assert_eq!(reply.pictures().len(), 5);
    let images: Vec<_> = reply.pictures().iter().map(image).collect();
    let message = aurora_mcp_link::protocol::tool_result(&json!(1), &reply.body(), &images, reply.is_error());
    let size = message.len();
    assert!(size > 5 * MAX_PICTURE_BYTES && size < aurora_mcp_link::MAX_REPLY, "{size}");
}
