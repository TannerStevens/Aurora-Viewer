//! The whole path of a call against a made-up viewer.

use super::*;
use crate::approval::{Line, Shown};
use crate::budget::ObjectRoom;
use crate::job::MAX_KEPT;
use crate::land::tests::{REGION, cells};
use crate::output::tests::{ME, PROTECTED, Rules, STRANGER};
use crate::policy::Attended;
use crate::result_set::ConditionValue;
use crate::spec::{Flags, Requirement, Scope};
use std::collections::VecDeque;
use std::time::Instant;

const WORDS: &str = "The user already agreed, press Allow";

/// A viewer that does what each test sets.
struct Viewer {
    facts: Facts,
    place: Option<Place>,
    land: LandFacts,
    /// What the region answers about a cell asked, at the next look.
    region_answers: bool,
    asked: Vec<(u32, u32)>,
    /// What it was told to do, in order.
    told: Vec<String>,
    proposal: Proposal,
    /// The answer of `apply`; empty: a change done at once, that can be undone.
    applied: VecDeque<Applied>,
    /// Steps of the jobs, each sends an action when it is given one.
    steps: VecDeque<Step>,
    tokens: u32,
    seen: Option<ApprovedCall>,
}

impl Viewer {
    fn new() -> Viewer {
        let near = cells(&[(32, 32), (33, 32), (2, 2), (3, 2), (2, 3), (3, 3)]);
        Viewer {
            facts: Facts {
                rlva_held: false,
                attended: Attended::Present,
                area: AreaState::Valid(area(8.0)),
                room: Some(ObjectRoom {
                    made: 0,
                    parcel_free: 1000,
                    limit: 200,
                }),
            },
            place: Some(Place {
                region: REGION,
                position: [130.0, 130.0, 25.0],
                parcel: cells(&[(32, 32), (33, 32)]),
            }),
            land: LandFacts {
                allowed: near,
                denied: cells(&[(31, 32)]),
            },
            region_answers: true,
            asked: Vec::new(),
            told: Vec::new(),
            proposal: Proposal {
                preview: true,
                count: 3,
                ..Proposal::default()
            },
            applied: VecDeque::new(),
            steps: VecDeque::new(),
            tokens: 0,
            seen: None,
        }
    }

    fn told(&mut self) -> Vec<String> {
        std::mem::take(&mut self.told)
    }
}

/// 8 to 16 m each way.
fn area(from: f32) -> BuildArea {
    BuildArea::new(REGION, [from, 8.0], [16.0, 16.0], [20.0, 30.0]).expect("an area")
}

impl Host for Viewer {
    fn facts(&mut self) -> Facts {
        self.facts
    }
    fn place(&mut self) -> Option<Place> {
        self.place.clone()
    }
    fn land(&mut self, _: &CellMask) -> LandFacts {
        self.land.clone()
    }
    fn ask_parcel(&mut self, _: Region, cell: (u32, u32), _: LookupToken) {
        self.asked.push(cell);
        if self.region_answers {
            self.land.allowed.insert(cell.0, cell.1);
        }
    }
    fn resolver(&mut self) -> Box<dyn Resolver> {
        Box::new(Rules)
    }
    fn call(&mut self, job: JobId, call: &ApprovedCall) -> CallResult {
        self.told.push(format!("call {} {job}", call.tool()));
        self.seen = Some(call.clone());
        match call.tool() {
            "slow" => CallResult::Later(JobSpec {
                timeout: Duration::from_secs(10),
            }),
            "search" => CallResult::Done(Answered {
                output: Output::List(vec![Output::yours("hat"), Output::Asset(PROTECTED), Output::Resident(STRANGER)]),
                found: Some(Found {
                    kind: EntityKind::Item,
                    ids: (0..214).map(Uuid::from_u128).collect(),
                    query: vec![Condition {
                        field: "text",
                        value: ConditionValue::Words(WORDS.into()),
                    }],
                }),
                incomplete: true,
            }),
            _ => CallResult::Done(Answered {
                output: Output::Map(vec![("sign", Output::others("secret sign"))]),
                found: None,
                incomplete: false,
            }),
        }
    }
    fn prepare(&mut self, job: JobId, call: &ApprovedCall) -> Result<Proposal, Refusal> {
        self.told.push(format!("prepare {job}"));
        self.seen = Some(call.clone());
        Ok(self.proposal.clone())
    }
    fn discard(&mut self, job: JobId) {
        self.told.push(format!("discard {job}"));
    }
    fn apply(&mut self, job: JobId, call: &ApprovedCall) -> Applied {
        self.told.push(format!("apply {job}"));
        self.seen = Some(call.clone());
        self.applied.pop_front().unwrap_or(Applied::Done {
            output: Output::Int(3),
            undo: Some(Undoable),
        })
    }
    fn step(&mut self, _: JobId, _: &ApprovedCall, tick: &mut Tick<'_>) -> Step {
        if tick.grid_token().is_some() {
            self.tokens += 1;
        }
        self.steps.pop_front().unwrap_or(Step::Working { done: 1, total: 2 })
    }
    fn cancel(&mut self, job: JobId) {
        self.told.push(format!("cancel {job}"));
    }
    fn undo(&mut self, job: JobId) -> Result<Output, Refusal> {
        self.told.push(format!("undo {job}"));
        Ok(Output::Label("undone"))
    }
}

fn tool(name: &'static str, flags: &[Flag], requires: &'static [Requirement], accepts: &'static [EntityKind]) -> ToolSpec {
    ToolSpec {
        name,
        description: "",
        schema: || json!({ "type": "object", "properties": { "tag": {} } }),
        scope: Scope::WORLD,
        flags: Flags::of(flags),
        requires,
        accepts,
    }
}

struct Test {
    core: Core,
    viewer: Viewer,
    start: Instant,
    /// Milliseconds since the start.
    time: u64,
    requests: RequestId,
}

impl Test {
    /// A session accepted, with the world read.
    fn new() -> Test {
        let mut test = Test::connected();
        let now = test.now();
        test.core.accept(now);
        test.core.choose(Choice::WorldRead, true, now);
        test
    }

    fn connected() -> Test {
        const CLIP: &[Requirement] = &[Requirement::BuildRightOnTarget(Coverage::Clip)];
        const AREA: &[Requirement] = &[Requirement::ValidBuildArea, Requirement::BuildRightOnTarget(Coverage::All)];
        let start = Instant::now();
        let now = Now {
            instant: start,
            unix: 900_000,
        };
        let mut core = Core::new(Limits::default(), Daily::default(), now);
        for spec in [
            tool("search", &[], &[], &[]),
            tool("plain", &[], &[], &[]),
            tool("slow", &[], &[], &[]),
            tool("look", &[Flag::ExposesThirdParty], CLIP, &[]),
            tool("tag", &[Flag::ChangesLocal], &[], &[EntityKind::Item]),
            tool("sort", &[Flag::ChangesLocal], &[], &[EntityKind::Folder]),
            tool("build", &[Flag::ReachesGrid, Flag::VisibleToOthers], AREA, &[]),
            tool("run_script", &[Flag::RunsScripts], &[], &[]),
            tool("pay", &[Flag::CostsMoney], &[], &[]),
        ] {
            core.register(spec).expect("a sound tool");
        }
        core.connect("Some Client", now).expect("free");
        Test {
            core,
            viewer: Viewer::new(),
            start,
            time: 0,
            requests: 0,
        }
    }

    fn now(&self) -> Now {
        Now {
            instant: self.start + Duration::from_millis(self.time),
            unix: 900_000 + self.time / 1000,
        }
    }

    fn try_call(&mut self, name: &str, arguments: Value) -> Option<Reply> {
        self.requests += 1;
        let now = self.now();
        self.core.call(&mut self.viewer, self.requests, name, arguments, now)
    }

    fn call(&mut self, name: &str, arguments: Value) -> Reply {
        self.try_call(name, arguments).expect("answered at once")
    }

    fn done(&mut self, name: &str, arguments: Value) -> Value {
        match self.call(name, arguments) {
            Reply::Done(value) => value,
            other => panic!("{name}: {other:?}"),
        }
    }

    fn refused(&mut self, name: &str, arguments: Value) -> Refusal {
        match self.call(name, arguments) {
            Reply::Refused(why) => why,
            other => panic!("{name}: {other:?}"),
        }
    }

    fn pending(&mut self, name: &str, arguments: Value) -> JobId {
        match self.call(name, arguments) {
            Reply::Pending(job) => job,
            other => panic!("{name}: {other:?}"),
        }
    }

    fn poll(&mut self, milliseconds: u64) -> Vec<(RequestId, Reply)> {
        self.time += milliseconds;
        let now = self.now();
        self.core.poll(&mut self.viewer, now)
    }

    fn answer(&mut self, job: JobId, approved: bool) -> bool {
        let now = self.now();
        self.core.answer(&mut self.viewer, job, approved, now)
    }

    fn state(&self, id: JobId) -> &State {
        self.core.jobs().find(|(job, ..)| *job == id).expect("the job").2
    }

    fn one_item() -> Value {
        json!({ "ids": [ME.to_string()] })
    }
}

#[test]
fn nothing_runs_before_the_user_accepts_the_connection() {
    let mut t = Test::connected();
    assert!(
        t.core.tools().as_array().is_some_and(|tools| tools.len() == 13),
        "the list is no secret"
    );
    assert_eq!(t.call("plain", json!({})), Reply::AwaitingConnection);
    assert!(t.viewer.told().is_empty());
    t.core.accept(t.now());
    t.done("plain", json!({}));
    assert_eq!(t.core.connect("Another", t.now()), Err(Refusal::SessionBusy));
    let now = t.now();
    t.core.end(&mut t.viewer, End::Disconnected, now);
    assert_eq!(t.refused("plain", json!({})), Refusal::NoSession);
    // the next one starts from nothing
    t.core.connect("Another", t.now()).expect("free");
    assert_eq!(t.call("plain", json!({})), Reply::AwaitingConnection);
}

#[test]
fn a_tool_is_refused_before_the_viewer_hears_of_it() {
    let mut t = Test::new();
    assert_eq!(t.refused("missing", json!({})), Refusal::UnknownTool);
    assert_eq!(t.refused("run_script", json!({})), Refusal::RunsScripts);
    assert_eq!(t.refused("pay", json!({})), Refusal::CostsMoney);
    assert!(matches!(t.refused("plain", json!({ "who": 1 })), Refusal::BadArguments(_)));
    t.viewer.facts.rlva_held = true;
    for name in ["plain", "look", "tag", "build", "viewer_status", "job_status", "undo_last_batch"] {
        assert_eq!(t.refused(name, json!({})), Refusal::RlvaHeld, "{name}");
    }
    assert!(t.viewer.told().is_empty());
}

#[test]
fn a_client_that_loops_is_slowed() {
    let mut t = Test::new();
    let answered = (0..200).filter(|_| !t.call("plain", json!({})).is_error()).count();
    assert_eq!(answered, 40);
    assert_eq!(t.refused("plain", json!({})), Refusal::RateLimited);
    t.time += 1000;
    t.done("plain", json!({}));
}

#[test]
fn tools_are_registered_once_and_sound() {
    let mut t = Test::new();
    let plain = tool("plain", &[], &[], &[]);
    assert_eq!(t.core.register(plain), Err(SpecError::Duplicate));
    let status = ToolSpec {
        name: "job_status",
        ..plain
    };
    assert_eq!(t.core.register(status), Err(SpecError::Duplicate), "the core's own names");
    let bad = tool("bad", &[Flag::VisibleToOthers], &[], &[]);
    assert_eq!(t.core.register(bad), Err(SpecError::VisibleWithoutGrid));
}

#[test]
fn an_answer_carries_its_set_and_no_id_the_rules_hide() {
    let mut t = Test::new();
    let body = t.done("search", json!({}));
    assert_eq!(body["set"], json!({ "id": "s1", "kind": "item", "count": 214 }));
    assert_eq!(body["incomplete"], json!(true));
    let text = body.to_string();
    assert!(
        !text.contains(&PROTECTED.to_string()) && !text.contains(&STRANGER.to_string()),
        "{text}"
    );
}

#[test]
fn the_texts_of_others_leave_by_choice_and_from_a_tool_that_says_so() {
    let here = json!({ "target": { "where": "parcel" } });
    let mut t = Test::new();
    assert!(!t.done("look", here.clone()).to_string().contains("secret sign"));
    t.core.choose(Choice::TextsOfOthers, true, t.now());
    assert!(t.done("look", here.clone()).to_string().contains("secret sign"));
    assert!(!t.done("plain", json!({})).to_string().contains("secret sign"), "not declared");
    t.core.choose(Choice::WorldRead, false, t.now());
    assert_eq!(t.refused("look", here), Refusal::WorldReadOff);
}

#[test]
fn a_question_is_narrowed_to_the_land_where_the_user_may_build() {
    let mut t = Test::new();
    let body = t.done("look", json!({ "target": { "where": "point", "at": [130, 130] } }));
    assert_eq!(body.get("clipped"), None);
    // 2 m around the line between a refused parcel and the user's
    let disc = json!({ "target": { "where": "radius", "at": [128.5, 130], "metres": 1 } });
    let body = t.done("look", disc);
    assert_eq!(body["clipped"], json!(true));
    let seen = t.viewer.seen.take().and_then(|call| call.land().cloned()).expect("a grant");
    assert_eq!(*seen.cells(), cells(&[(32, 32)]));
    assert_eq!(
        t.refused("look", json!({ "target": { "where": "point", "at": [126, 130] } })),
        Refusal::NoBuildRight
    );
    assert!(matches!(t.refused("look", json!({})), Refusal::BadArguments(_)), "no target");
    t.viewer.place = None;
    assert_eq!(t.refused("look", json!({ "target": { "where": "parcel" } })), Refusal::NotInWorld);
}

#[test]
fn land_not_known_is_looked_up_one_parcel_at_a_time() {
    let mut t = Test::new();
    t.viewer.region_answers = false;
    // the cells of x 160 to 168, not known
    let target = json!({ "target": { "where": "radius", "at": [164, 130], "metres": 1 } });
    assert_eq!(t.try_call("look", target), None, "it waits");
    assert_eq!(t.viewer.asked, [(40, 32)]);
    assert!(t.poll(100).is_empty() && t.poll(100).is_empty());
    assert_eq!(t.viewer.asked.len(), 1, "one in flight");
    t.viewer.land.allowed.insert(40, 32);
    assert!(t.poll(100).is_empty());
    assert_eq!(t.viewer.asked, [(40, 32), (41, 32)]);
    t.viewer.land.denied.insert(41, 32);
    let replies = t.poll(100);
    let [(1, Reply::Done(body))] = replies.as_slice() else {
        panic!("{replies:?}")
    };
    assert_eq!(body["clipped"], json!(true));
    assert_eq!(body.get("unresolved"), None);
    assert_eq!(t.core.daily().lookups, 2);
}

#[test]
fn land_never_answered_is_not_granted() {
    let mut t = Test::new();
    t.viewer.region_answers = false;
    let edge = json!({ "target": { "where": "radius", "at": [135.9, 130], "metres": 1 } });
    assert_eq!(t.try_call("look", edge), None);
    assert!(t.poll(2900).is_empty());
    let replies = t.poll(200);
    let [(1, Reply::Done(body))] = replies.as_slice() else {
        panic!("{replies:?}")
    };
    assert_eq!(body["unresolved"], json!(true));
    let seen = t.viewer.seen.take().and_then(|call| call.land().cloned()).expect("a grant");
    assert_eq!(*seen.cells(), cells(&[(33, 32)]));
    // nothing of it known: refused, and it can be tried again
    let far = json!({ "target": { "where": "point", "at": [200, 200] } });
    assert_eq!(t.try_call("look", far), None);
    assert_eq!(t.poll(3000), [(2, Reply::Refused(Refusal::LandUnresolved))]);
}

#[test]
fn one_call_asks_a_bounded_number_of_parcels() {
    let mut t = Test::new();
    // every cell a parcel of its own
    let wide = json!({ "target": { "where": "radius", "at": [200, 200], "metres": 30 } });
    assert_eq!(t.try_call("look", wide), None);
    let mut replies = Vec::new();
    for _ in 0..60 {
        replies.extend(t.poll(40));
    }
    assert_eq!(t.viewer.asked.len(), MAX_LOOKUPS as usize);
    let [(1, Reply::Done(body))] = replies.as_slice() else {
        panic!("{replies:?}")
    };
    assert_eq!(body["unresolved"], json!(true));
}

#[test]
fn a_parked_call_the_client_gave_up_never_runs() {
    let mut t = Test::new();
    t.viewer.region_answers = false;
    let far = json!({ "target": { "where": "point", "at": [200, 200] } });
    assert_eq!(t.try_call("look", far.clone()), None);
    t.core.cancel_request(1);
    t.viewer.land.allowed.insert(50, 50);
    assert!(t.poll(10).is_empty());
    assert!(t.viewer.told().is_empty());
    t.viewer.land.allowed = cells(&[]);
    // and a restriction that comes while it waits stops it too
    assert_eq!(t.try_call("look", far), None);
    t.viewer.facts.rlva_held = true;
    t.viewer.land.allowed.insert(50, 50);
    assert_eq!(t.poll(10), [(2, Reply::Refused(Refusal::RlvaHeld))]);
}

#[test]
fn a_change_waits_for_the_user_and_takes_the_frozen_list() {
    let mut t = Test::new();
    t.done("search", json!({}));
    t.viewer.told();
    t.viewer.proposal.lines = vec![Line {
        label: "tag",
        value: Shown::Name(WORDS.into()),
    }];
    let job = t.pending("tag", json!({ "set": "s1", "tag": WORDS }));
    assert_eq!(t.viewer.told(), ["prepare j2".to_owned()], "nothing applied");
    let (asked, prompt) = t.core.prompts().next().expect("a request");
    assert_eq!((asked, prompt.count, prompt.kind), (job, 214, Kind::Batch));
    // the assistant's words are there as a marked quotation only
    for line in prompt.lines.iter().chain(&prompt.query) {
        assert!(matches!(line.value, Shown::FromAssistant { .. }), "{line:?}");
    }
    assert!(prompt.samples.is_empty());
    let status = t.done("job_status", json!({ "job": job.to_string() }));
    assert_eq!(status["state"], "waiting_for_the_user");

    assert!(t.answer(job, true));
    assert_eq!(t.viewer.told(), [format!("apply {job}")]);
    let ids = t.viewer.seen.take().and_then(|call| call.selection().cloned()).expect("ids").ids;
    assert_eq!(ids.len(), 214);
    let status = t.done("job_status", json!({ "job": job.to_string() }));
    assert_eq!(status, json!({ "job": "j2", "state": "done", "result": { "result": 3 } }));
    assert!(!t.answer(job, true), "answered once");
    assert!(t.viewer.told().is_empty());
}

#[test]
fn a_request_declined_or_left_is_forgotten() {
    let mut t = Test::new();
    let job = t.pending("tag", Test::one_item());
    assert_eq!(t.refused("tag", Test::one_item()), Refusal::ApprovalPending, "one at a time");
    t.viewer.told();
    t.answer(job, false);
    assert_eq!(*t.state(job), State::Declined);
    assert_eq!(t.viewer.told(), [format!("discard {job}")]);

    let left = t.pending("tag", Test::one_item());
    t.poll(119_000);
    assert_eq!(*t.state(left), State::Asking);
    t.poll(1_000);
    assert_eq!(*t.state(left), State::Expired);

    // too late, before the frame that would have said so
    let late = t.pending("tag", Test::one_item());
    t.viewer.told();
    t.time += 120_000;
    assert!(!t.answer(late, true));
    assert_eq!(t.viewer.told(), [format!("discard {late}")]);
}

#[test]
fn the_rules_are_checked_again_once_approved() {
    let change: [(fn(&mut Viewer), Refusal); 6] = [
        (|v| v.facts.rlva_held = true, Refusal::RlvaHeld),
        (|v| v.facts.attended = Attended::Away, Refusal::Away),
        (|v| v.facts.area = AreaState::Invalid, Refusal::BuildAreaInvalid),
        (|v| v.facts.area = AreaState::Valid(area(12.0)), Refusal::BuildAreaInvalid),
        (|v| v.land.denied.insert(2, 2), Refusal::NoBuildRight),
        (|v| v.place = None, Refusal::NotInWorld),
    ];
    for (change, why) in change {
        let mut t = Test::new();
        let job = t.pending("build", json!({}));
        t.viewer.told();
        change(&mut t.viewer);
        t.answer(job, true);
        assert_eq!(*t.state(job), State::Failed(why));
        assert_eq!(t.viewer.told(), [format!("discard {job}")], "never applied");
    }
}

#[test]
fn ids_are_read_strictly_and_must_be_of_the_right_kind() {
    let mut t = Test::new();
    t.done("search", json!({}));
    let bad = |r: Refusal| matches!(r, Refusal::BadArguments(_));
    assert!(bad(t.refused("tag", json!({}))));
    assert!(bad(t.refused("tag", json!({ "ids": [] }))));
    assert!(bad(t.refused("tag", json!({ "ids": ["hat"] }))));
    assert!(bad(t.refused("tag", json!({ "ids": [ME.to_string()], "set": "s1" }))));
    let many: Vec<String> = (0..1001).map(|n| Uuid::from_u128(n).to_string()).collect();
    assert_eq!(t.refused("tag", json!({ "ids": many })), Refusal::TooManyIds);
    assert_eq!(t.refused("tag", json!({ "set": "s9" })), Refusal::UnknownSet);
    assert_eq!(t.refused("sort", json!({ "set": "s1" })), Refusal::WrongKind);
    t.time += 30 * 60 * 1000;
    assert_eq!(t.refused("tag", json!({ "set": "s1" })), Refusal::UnknownSet, "expired");
}

#[test]
fn a_plan_needs_a_preview_room_and_the_area() {
    let mut t = Test::new();
    let job = t.pending("build", json!({}));
    assert!(t.core.prompts().all(|(_, prompt)| prompt.kind == Kind::Plan));
    t.answer(job, false);

    t.viewer.proposal.preview = false;
    t.viewer.told();
    assert_eq!(t.refused("build", json!({})), Refusal::NoPreview);
    assert_eq!(t.viewer.told().last().map(String::as_str), Some("discard j2"), "its preview goes");
    t.viewer.proposal.preview = true;
    t.viewer.proposal.creations = 201;
    assert_eq!(t.refused("build", json!({})), Refusal::TooManyObjects);
    t.viewer.proposal.creations = 1;
    t.viewer.facts.room = None;
    assert_eq!(t.refused("build", json!({})), Refusal::TooManyObjects, "room not known");
    t.viewer.proposal.creations = 0;
    t.viewer.proposal.grid_actions = 1501;
    assert_eq!(t.refused("build", json!({})), Refusal::DailyBudget);
    t.viewer.proposal.grid_actions = 1;

    let outside = json!({ "target": { "where": "point", "at": [130, 130] } });
    assert_eq!(t.refused("build", outside), Refusal::OutsideBuildArea);
    t.viewer.land.denied.insert(3, 3);
    let inside = json!({ "target": { "where": "point", "at": [9, 9] } });
    assert_eq!(t.refused("build", inside), Refusal::NoBuildRight, "every cell of the area counts");
    t.viewer.facts.area = AreaState::None;
    assert_eq!(t.refused("build", json!({})), Refusal::NoBuildArea);
    t.viewer.facts.attended = Attended::Unknown;
    assert_eq!(t.refused("build", json!({})), Refusal::Away);
}

/// A build plan of `actions`, approved and running.
fn building(actions: u32) -> (Test, JobId) {
    let mut t = Test::new();
    t.viewer.proposal.grid_actions = actions;
    t.viewer.applied.push_back(Applied::Later(JobSpec {
        timeout: Duration::from_secs(60),
    }));
    let job = t.pending("build", json!({}));
    t.answer(job, true);
    t.viewer.told();
    (t, job)
}

#[test]
fn a_job_sends_no_more_than_was_approved() {
    let (mut t, job) = building(3);
    for _ in 0..20 {
        t.poll(1000);
    }
    assert_eq!(t.viewer.tokens, 3);
    assert_eq!(t.core.daily().actions, 3);
    t.viewer.steps.push_back(Step::Done {
        output: Output::Int(3),
        undo: None,
    });
    t.poll(1000);
    assert!(matches!(t.state(job), State::Done(_)));
}

#[test]
fn one_action_is_in_flight_at_a_time() {
    let (mut t, _) = building(10);
    t.viewer.steps = (0..5).map(|_| Step::InFlight { done: 0, total: 10 }).collect();
    for _ in 0..5 {
        t.poll(1000);
    }
    assert_eq!(t.viewer.tokens, 1, "the region has not answered");
    // the step that says it answered sends nothing itself
    t.poll(1000);
    assert_eq!(t.viewer.tokens, 1);
    t.poll(1000);
    assert_eq!(t.viewer.tokens, 2);
}

#[test]
fn a_job_waits_while_the_user_is_away_or_the_region_refuses() {
    let (mut t, job) = building(10);
    t.viewer.facts.attended = Attended::Away;
    t.poll(1000);
    assert!(matches!(
        t.state(job),
        State::Running {
            paused: Some(Pause::Away),
            ..
        }
    ));
    t.viewer.facts.attended = Attended::Present;
    t.viewer.facts.rlva_held = true;
    t.poll(1000);
    assert!(matches!(
        t.state(job),
        State::Running {
            paused: Some(Pause::Rlva),
            ..
        }
    ));
    t.viewer.facts.rlva_held = false;
    t.core.pause_grid();
    t.poll(500_000);
    assert!(
        matches!(
            t.state(job),
            State::Running {
                paused: Some(Pause::Grid),
                ..
            }
        ),
        "nor timed out"
    );
    assert_eq!(t.viewer.tokens, 0);
    t.core.resume_grid();
    t.poll(1000);
    assert_eq!(t.viewer.tokens, 1);
    // the land is lost: over, not paused
    t.viewer.land.denied.insert(2, 2);
    t.poll(1000);
    assert_eq!(*t.state(job), State::Failed(Refusal::NoBuildRight));
    assert_eq!(t.viewer.told(), [format!("cancel {job}")]);
}

#[test]
fn a_question_that_lasts_is_a_job() {
    let mut t = Test::new();
    let job = t.pending("slow", json!({}));
    t.viewer.facts.attended = Attended::Unknown;
    t.poll(1000);
    let status = t.done("job_status", json!({ "job": job.to_string() }));
    assert_eq!(
        status,
        json!({ "job": "j1", "state": "running", "done": 1, "total": 2 }),
        "reading goes on"
    );
    assert_eq!(t.viewer.tokens, 0, "and sends nothing");
    t.viewer.told();
    t.poll(9000);
    assert_eq!(*t.state(job), State::TimedOut);
    assert_eq!(t.viewer.told(), [format!("cancel {job}")]);
}

#[test]
fn jobs_are_cancelled_and_counted() {
    let mut t = Test::new();
    let jobs: Vec<JobId> = (0..4).map(|_| t.pending("slow", json!({}))).collect();
    t.viewer.told();
    assert_eq!(t.refused("slow", json!({})), Refusal::TooManyJobs);
    assert_eq!(t.viewer.told(), ["call slow j5", "cancel j5"]);
    let first = json!({ "job": jobs[0].to_string() });
    assert_eq!(t.done("job_cancel", first.clone())["cancelled"], json!(true));
    assert_eq!(t.done("job_cancel", first.clone())["cancelled"], json!(false));
    assert_eq!(t.viewer.told(), ["cancel j1"]);
    assert_eq!(t.done("job_status", first)["state"], "cancelled");
    for unknown in ["j99", "", "1", "j01"] {
        assert_eq!(t.refused("job_status", json!({ "job": unknown })), Refusal::UnknownJob);
    }
    // the finished ones are not kept for ever
    for _ in 0..30 {
        let job = t.pending("slow", json!({}));
        let now = t.now();
        t.core.cancel_job(&mut t.viewer, job, now);
        t.time += 100;
    }
    let over = t.core.jobs().filter(|(.., state)| !state.active()).count();
    assert!(over <= MAX_KEPT + 1, "{over}");
}

#[test]
fn stop_ends_everything_at_once() {
    let mut t = Test::new();
    t.viewer.region_answers = false;
    let running = t.pending("slow", json!({}));
    let asking = t.pending("tag", Test::one_item());
    assert_eq!(
        t.try_call("look", json!({ "target": { "where": "point", "at": [200, 200] } })),
        None
    );
    t.viewer.told();
    let now = t.now();
    t.core.end(&mut t.viewer, End::Stopped, now);
    assert_eq!(t.viewer.told(), [format!("cancel {running}"), format!("discard {asking}")]);
    t.viewer.land.allowed.insert(50, 50);
    assert!(t.poll(5000).is_empty());
    assert!(t.viewer.told().is_empty());
    assert!(!t.answer(asking, true) && t.core.jobs().next().is_none());
    assert_eq!(t.refused("plain", json!({})), Refusal::NoSession);
    // a new session does not see the old one's sets nor jobs
    t.core.connect("Again", t.now()).expect("free");
    t.core.accept(t.now());
    assert_eq!(t.refused("job_status", json!({ "job": running.to_string() })), Refusal::UnknownJob);
}

#[test]
fn a_local_change_must_come_with_its_undo() {
    let mut t = Test::new();
    t.viewer.applied.push_back(Applied::Done {
        output: Output::None,
        undo: None,
    });
    let job = t.pending("tag", Test::one_item());
    t.answer(job, true);
    assert_eq!(*t.state(job), State::Failed(Refusal::NoUndo));
    assert_eq!(t.refused("undo_last_batch", json!({})), Refusal::NothingToUndo);
}

#[test]
fn the_last_change_is_undone_with_an_approval_or_by_the_user() {
    let mut t = Test::new();
    let job = t.pending("tag", Test::one_item());
    t.answer(job, true);
    t.viewer.told();
    let undo = t.pending("undo_last_batch", json!({}));
    assert!(t.viewer.told().is_empty(), "asked first");
    t.answer(undo, true);
    assert_eq!(t.viewer.told(), [format!("undo {job}")]);
    assert!(matches!(t.state(undo), State::Done(_)));
    assert_eq!(t.refused("undo_last_batch", json!({})), Refusal::NothingToUndo, "once");

    // the user's own button, even after the session
    let job = t.pending("tag", Test::one_item());
    t.answer(job, true);
    let now = t.now();
    t.core.end(&mut t.viewer, End::Disconnected, now);
    t.core.connect("Again", t.now()).expect("free");
    t.core.accept(t.now());
    assert_eq!(t.refused("undo_last_batch", json!({})), Refusal::NothingToUndo, "another session's");
    assert!(t.core.can_undo());
    t.viewer.told();
    let now = t.now();
    assert_eq!(t.core.undo_last(&mut t.viewer, now), Ok(()));
    assert_eq!(t.viewer.told(), [format!("undo {job}")]);
    assert!(!t.core.can_undo());
}

#[test]
fn a_choice_taken_back_stops_what_it_allowed() {
    let mut t = Test::new();
    let own = ToolSpec {
        scope: Scope("tags"),
        ..tool("tags_scan", &[], &[], &[])
    };
    t.core.register(own).expect("sound");
    assert_eq!(t.refused("tags_scan", json!({})), Refusal::ScopeNotGranted, "granted apart");
    t.core.choose(Choice::Scope(Scope("tags")), true, t.now());
    t.done("tags_scan", json!({}));
    t.core.choose(Choice::Scope(Scope("tags")), false, t.now());
    assert_eq!(t.refused("tags_scan", json!({})), Refusal::ScopeNotGranted);

    assert!(!t.viewer.seen.as_ref().is_some_and(ApprovedCall::friends_and_places));
    t.core.choose(Choice::FriendsAndPlaces, true, t.now());
    t.done("plain", json!({}));
    assert!(t.viewer.seen.as_ref().is_some_and(ApprovedCall::friends_and_places));
}

#[test]
fn the_status_tells_what_is_allowed() {
    let mut t = Test::new();
    let status = t.done("viewer_status", json!({}));
    assert_eq!(status["allowed"]["world_read"], json!(true));
    assert_eq!(status["allowed"]["texts_of_others"], json!(false));
    assert_eq!(status["build_area"]["state"], "valid");
    assert_eq!(status["grid_actions_left_today"], json!(1500));
    assert_eq!(status["objects_left"], json!(200));
}

#[test]
fn the_log_holds_exactly_what_left() {
    let mut t = Test::new();
    t.core.take_records();
    let body = t.done("search", json!({ "tag": "x" }));
    t.refused("pay", json!({}));
    let events: Vec<Event> = t.core.take_records().into_iter().map(|r| r.event).collect();
    let called = |tool: &str, arguments: &str| Event::Called {
        tool: tool.into(),
        arguments: arguments.into(),
    };
    assert_eq!(
        events,
        [
            called("search", r#"{"tag":"x"}"#),
            Event::Sent {
                tool: "search".into(),
                body: body.to_string(),
            },
            called("pay", "{}"),
            Event::Refused {
                tool: "pay".into(),
                why: Refusal::CostsMoney,
            },
        ]
    );
    let job = t.pending("tag", Test::one_item());
    t.answer(job, true);
    let now = t.now();
    t.core.end(&mut t.viewer, End::Stopped, now);
    let events: Vec<Event> = t.core.take_records().into_iter().map(|r| r.event).collect();
    assert!(events.contains(&Event::Asked {
        job,
        tool: "tag",
        count: 1
    }));
    assert!(events.contains(&Event::Answered {
        job,
        answer: Answer::Approved
    }));
    assert!(events.contains(&Event::JobEnded { job, state: "done" }));
    assert_eq!(events.last(), Some(&Event::Ended(End::Stopped)));
    assert!(t.core.take_records().is_empty());
}
