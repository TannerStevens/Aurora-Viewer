//! The whole path of a call against a made-up viewer.

mod activity;
mod callers;
mod queue;
mod selecting;
mod undo;
mod waiting;

use super::*;
use crate::approval::{Line, Shown};
use crate::budget::ObjectRoom;
use crate::diff::{Delta, Place as Spot, Worn};
use crate::job::MAX_KEPT;
use crate::land::tests::{REGION, cells};
use crate::output::tests::{ME, PROTECTED, Rules, STRANGER, picture};
use crate::policy::Attended;
use crate::spec::{Flags, Requirement, Scope};
use std::collections::{BTreeMap, VecDeque};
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
    /// The things each job sends at a time, for the tools of the inventory.
    chunk: u32,
    /// What can be undone.
    undoable: BTreeMap<JobId, u32>,
    /// Those something else came over.
    superseded: Vec<JobId>,
    /// What an undo comes to; empty: done at once.
    undos: VecDeque<Applied>,
    /// What each job did, for the log.
    did: BTreeMap<JobId, Vec<Value>>,
    /// The other end of the files of the log; None: there are none.
    files: Option<std::sync::mpsc::Receiver<Earlier>>,
    /// The items inside whatever folders are asked about.
    inside: Result<Vec<Uuid>, Refusal>,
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
            chunk: 0,
            undoable: BTreeMap::new(),
            superseded: Vec::new(),
            undos: VecDeque::new(),
            did: BTreeMap::new(),
            files: None,
            inside: Ok(Vec::new()),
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
    fn items_inside(&mut self, folders: &[Uuid]) -> Result<Vec<Uuid>, Refusal> {
        self.told.push(format!("inside {}", folders.len()));
        self.inside.clone()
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
                    query: vec![Condition::new("text", ConditionValue::Words(WORDS.into()))],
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
        self.applied.pop_front().unwrap_or_else(|| {
            self.undoable.insert(job, 3);
            Applied::Done(Output::Int(3))
        })
    }
    fn step(&mut self, job: JobId, call: &ApprovedCall, tick: &mut Tick<'_>) -> Step {
        if self.chunk > 0 {
            if let Some(token) = tick.grid_chunk(self.chunk) {
                self.tokens += token.things();
                if call.tool() == "arrange" {
                    *self.undoable.entry(job).or_default() += token.things();
                }
            }
        } else if tick.grid_token().is_some() {
            self.tokens += 1;
        }
        self.steps.pop_front().unwrap_or(Step::Working { done: 1, total: 2 })
    }
    fn cancel(&mut self, job: JobId) {
        self.told.push(format!("cancel {job}"));
    }
    fn undoable(&mut self, job: JobId) -> Option<Undoable> {
        self.undoable.get(&job).map(|things| Undoable {
            things: *things,
            superseded: self.superseded.contains(&job),
        })
    }
    fn undo(&mut self, _: JobId, target: JobId) -> Applied {
        self.told.push(format!("undo {target}"));
        self.undos.pop_front().unwrap_or(Applied::Done(Output::Label("undone")))
    }
    fn undone(&mut self, target: JobId) -> u32 {
        self.undoable.remove(&target);
        1
    }
    fn forget(&mut self, job: JobId) {
        self.undoable.remove(&job);
        self.told.push(format!("forget {job}"));
    }
    fn changes(&mut self, job: JobId) -> Vec<Value> {
        self.did.remove(&job).unwrap_or_default()
    }
    fn describe(&mut self, tool: &str, things: &[Value], friends_and_places: bool) -> Vec<Described> {
        self.told.push(format!("describe {} of {tool}", things.len()));
        let tell = |thing: &Value| match thing["what"].as_str() {
            Some("friend") if !friends_and_places => Described::FriendOrPlace,
            Some(name) => Described::Shown(Output::Map(vec![
                ("name", Output::yours(name)),
                ("asset", Output::Asset(PROTECTED)),
                ("whose", Output::Resident(STRANGER)),
            ])),
            None => Described::Unreadable,
        };
        things.iter().map(tell).collect()
    }
    fn earlier(&mut self, since: u64) -> Option<std::sync::mpsc::Receiver<Earlier>> {
        self.told.push(format!("read since {since}"));
        self.files.take()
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
        each: None,
        folders: false,
        sets_in: None,
        unasked: false,
    }
}

struct Test {
    core: Core,
    viewer: Viewer,
    start: Instant,
    /// Milliseconds since the start.
    time: u64,
    requests: RequestId,
    /// The connection that calls.
    from: ConnectionId,
}

impl Test {
    /// A session accepted, with the world read.
    fn new() -> Test {
        let mut test = Test::connected();
        let now = test.now();
        test.accept();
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
            ToolSpec {
                folders: true,
                ..tool("gather", &[Flag::ChangesLocal], &[], &[EntityKind::Item])
            },
            ToolSpec {
                schema: || json!({ "type": "object", "properties": { "where": { "type": "object" } } }),
                sets_in: Some("where"),
                ..tool("narrow", &[], &[], &[])
            },
            tool("sort", &[Flag::ChangesLocal], &[], &[EntityKind::Folder]),
            tool("build", &[Flag::ReachesGrid, Flag::VisibleToOthers], AREA, &[]),
            ToolSpec {
                scope: Scope::INVENTORY,
                unasked: true,
                ..tool("arrange", &[Flag::ReachesGrid], &[], &[EntityKind::Item])
            },
            ToolSpec {
                schema: || {
                    let entry = json!({ "type": "object", "properties": { "to": {} }, "required": ["to"] });
                    json!({ "type": "object", "properties": { "moves": { "type": "array", "items": entry } } })
                },
                each: Some("moves"),
                ..tool("scatter", &[Flag::ChangesLocal], &[], &[EntityKind::Item, EntityKind::Folder])
            },
            ToolSpec {
                scope: Scope::INVENTORY,
                ..tool("wear", &[Flag::ReachesGrid, Flag::ChangesOwnAvatar], &[], &[EntityKind::Item])
            },
            ToolSpec {
                scope: Scope::INVENTORY,
                unasked: true,
                ..tool("mark", &[Flag::ChangesLocal], &[], &[EntityKind::Item])
            },
            tool("portrait", &[Flag::SendsImage], &[], &[]),
            tool("run_script", &[Flag::RunsScripts], &[], &[]),
            tool("pay", &[Flag::CostsMoney], &[], &[]),
        ] {
            core.register(spec).expect("a sound tool");
        }
        let mut test = Test {
            core,
            viewer: Viewer::new(),
            start,
            time: 0,
            requests: 0,
            from: 0,
        };
        test.connect("Some Client");
        test
    }

    /// Another client connects, and has asked for the session, which is free.
    fn connect(&mut self, client: &str) {
        self.from += 1;
        self.core.opened(self.from, client);
        assert!(self.core.session().is_none());
        self.core.claim(self.from, self.now());
    }

    fn accept(&mut self) {
        let id = self.core.session().expect("a request").id();
        assert!(self.core.accept(id, self.now()));
    }

    /// The client goes away.
    fn leave(&mut self) {
        let now = self.now();
        self.core.closed(&mut self.viewer, self.from, now);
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
        self.core.call(&mut self.viewer, self.from, self.requests, name, arguments, now)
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

    /// A call that waits for its turn.
    fn queued(&mut self, name: &str, arguments: Value) -> JobId {
        match self.call(name, arguments) {
            Reply::Queued(job, _) => job,
            other => panic!("{name}: {other:?}"),
        }
    }

    /// The things the user's Undo would put back.
    fn undoable(&self) -> Option<u32> {
        self.core.can_undo().map(|undo| undo.things)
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

    /// The next picture tool approved ends at once with these pictures.
    fn portraits(&mut self, names: &[&'static str]) {
        let pictures = names.iter().map(|name| Output::Picture(picture(name, 50).expect("fits"))).collect();
        self.viewer.applied.push_back(Applied::Done(Output::List(pictures)));
    }

    fn follow(&mut self, job: JobId) -> Reply {
        self.call("job_status", json!({ "job": job.to_string() }))
    }

    fn one_item() -> Value {
        json!({ "ids": [ME.to_string()] })
    }
}

#[test]
fn nothing_runs_before_the_user_accepts_the_connection() {
    let mut t = Test::connected();
    assert!(
        t.core.tools().as_array().is_some_and(|tools| tools.len() == 21),
        "the list is no secret"
    );
    assert!(matches!(t.call("plain", json!({})), Reply::AwaitingConnection(_)));
    assert!(t.viewer.told().is_empty());
    t.accept();
    t.done("plain", json!({}));
    t.leave();
    assert_eq!(t.refused("plain", json!({})), Refusal::NoSession);
    // the next one starts from nothing
    t.connect("Another");
    assert!(matches!(t.call("plain", json!({})), Reply::AwaitingConnection(_)));
}

#[test]
fn a_tool_is_refused_before_the_viewer_hears_of_it() {
    let mut t = Test::new();
    assert_eq!(t.refused("missing", json!({})), Refusal::UnknownTool);
    assert_eq!(t.refused("run_script", json!({})), Refusal::RunsScripts);
    assert_eq!(t.refused("pay", json!({})), Refusal::CostsMoney);
    assert!(matches!(t.refused("plain", json!({ "who": 1 })), Refusal::BadArguments(_)));
    t.viewer.facts.rlva_held = true;
    for name in [
        "plain",
        "look",
        "tag",
        "build",
        "viewer_status",
        "job_status",
        "undo_last_batch",
        "activity_log",
    ] {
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
    for line in prompt.lines.iter().chain(prompt.query.iter().map(|outline| &outline.line)) {
        assert!(matches!(line.value, Shown::FromAssistant { .. }), "{line:?}");
    }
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
fn each_entry_of_a_list_names_its_own_things() {
    let mut t = Test::new();
    t.done("search", json!({}));
    let folder = Uuid::from_u128(0xF0);
    let moves = json!({ "moves": [
        { "to": 1, "set": "s1" },
        { "to": 2, "kind": "folder", "ids": [folder.to_string()] },
        { "to": 3, "set": "s1" },
    ] });
    t.viewer.proposal.things = Some(vec![folder, Uuid::from_u128(5)].into());
    let job = t.pending("scatter", moves);
    let call = t.viewer.seen.take().expect("the call");
    let read: Vec<_> = call.selections().iter().map(|s| (s.kind, s.ids.len())).collect();
    assert_eq!(read, [(EntityKind::Item, 214), (EntityKind::Folder, 1), (EntityKind::Item, 214)]);
    // of all that was given, each once; a search says how many it found
    let prompt = t.core.prompts().next().expect("a request").1;
    assert_eq!((prompt.count, prompt.given), (2, Some(215)));
    let query: Vec<_> = prompt.query.iter().map(|outline| (outline.depth, outline.line.label)).collect();
    assert_eq!(query, [(0, "search_found"), (1, "text")]);
    assert_eq!(prompt.query[0].line.value, Shown::Number(214));
    t.answer(job, false);
    // what changes is among what was given
    t.viewer.proposal.things = Some(vec![Uuid::from_u128(0xF1)].into());
    let one = |entry: Value| json!({ "moves": [entry] });
    let given = one(json!({ "to": 1, "set": "s1" }));
    assert_eq!(t.refused("scatter", given), Refusal::NothingToChange);
    t.viewer.told();
    for entry in [
        json!({ "to": 1 }),
        json!({ "to": 1, "kind": "item", "ids": [] }),
        json!({ "to": 1, "set": "s1", "kind": "item", "ids": [ME.to_string()] }),
        json!({ "set": "s1" }),
        json!({ "to": 1, "set": "s1", "also": true }),
        json!("s1"),
    ] {
        assert!(
            matches!(t.refused("scatter", one(entry.clone())), Refusal::BadArguments(_)),
            "{entry}"
        );
    }
    assert!(matches!(t.refused("scatter", json!({ "moves": "s1" })), Refusal::BadArguments(_)));
    let object = one(json!({ "to": 1, "kind": "object", "ids": [ME.to_string()] }));
    assert_eq!(t.refused("scatter", object), Refusal::WrongKind);
    assert!(t.viewer.told().is_empty(), "the tool did not hear of them");
}

#[test]
fn a_request_declined_or_left_is_forgotten() {
    let mut t = Test::new();
    let job = t.pending("tag", Test::one_item());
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
    let missing = Refusal::UnknownSet(MissingSet::NeverMade(9));
    assert_eq!(t.refused("tag", json!({ "set": "s9" })), missing);
    assert_eq!(t.refused("sort", json!({ "set": "s1" })), Refusal::WrongKind);
}

#[test]
fn a_set_lasts_as_long_as_the_session_and_one_dropped_is_said() {
    let mut t = Test::new();
    for _ in 0..crate::result_set::MAX_SETS {
        t.time += 1000;
        assert!(t.done("search", json!({})).get("sets_kept").is_none());
    }
    t.time += 3 * 60 * 60 * 1000;
    let job = t.pending("tag", json!({ "set": "s1" }));
    t.answer(job, false);
    // one more: the oldest goes, and the answer says what is left
    let body = t.done("search", json!({}));
    assert_eq!(body["set"]["id"], "s65");
    let kept = body["sets_kept"].as_array().expect("the sets");
    assert_eq!(kept.len(), crate::result_set::MAX_SETS);
    assert_eq!(kept[0], json!({ "id": "s65", "count": 214, "age_seconds": 0 }));
    assert_eq!(kept[63]["id"], "s2");
    let gone = t.refused("tag", json!({ "set": "s1" }));
    assert_eq!(gone, Refusal::UnknownSet(MissingSet::Gone(1)));
    let told = Reply::Refused(gone).body();
    assert_eq!(
        (&told["refused"], &told["set"], &told["sets_kept_at_most"]),
        (&json!("unknown_set"), &json!("s1"), &json!(64))
    );
    // the session's own
    t.leave();
    t.connect("Again");
    t.accept();
    let other = t.refused("tag", json!({ "set": "s2" }));
    assert_eq!(other, Refusal::UnknownSet(MissingSet::NeverMade(2)));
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
    t.viewer.steps.push_back(Step::Done(Output::Int(3)));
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
    // the call that waited for the land is told so
    assert_eq!(t.poll(5000), [(t.requests, Reply::Refused(Refusal::UserDisconnected))]);
    assert!(t.viewer.told().is_empty());
    assert!(!t.answer(asking, true) && t.core.jobs().next().is_none());
    assert_eq!(t.refused("plain", json!({})), Refusal::UserDisconnected);
    // a new session does not see the old one's sets nor jobs
    t.connect("Again");
    t.accept();
    assert_eq!(t.refused("job_status", json!({ "job": running.to_string() })), Refusal::UnknownJob);
}

#[test]
fn a_local_change_must_come_with_its_undo() {
    let mut t = Test::new();
    t.viewer.applied.push_back(Applied::Done(Output::None));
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
    assert_eq!(
        t.core.prompts().next().map(|(_, prompt)| prompt.count),
        Some(3),
        "what would go back"
    );
    assert!(t.viewer.told().is_empty(), "asked first");
    t.answer(undo, true);
    assert_eq!(t.viewer.told(), [format!("undo {job}")]);
    assert!(matches!(t.state(undo), State::Done(_)));
    assert_eq!(t.refused("undo_last_batch", json!({})), Refusal::NothingToUndo, "once");

    // the user's own button, even after the session
    let job = t.pending("tag", Test::one_item());
    t.answer(job, true);
    t.leave();
    t.connect("Again");
    t.accept();
    assert_eq!(t.refused("undo_last_batch", json!({})), Refusal::NothingToUndo, "another session's");
    let now = t.now();
    t.leave();
    assert_eq!(t.undoable(), Some(3));
    t.viewer.told();
    t.core.take_records();
    assert!(t.core.undo_last(&mut t.viewer, now).is_ok());
    assert_eq!(t.viewer.told(), [format!("undo {job}")]);
    assert_eq!(t.core.can_undo(), None);
    let records = t.core.take_records();
    assert!(records.iter().any(|r| r.event == Event::Undone { job, left: 1 }));
}

const TEN_MINUTES: JobSpec = JobSpec {
    timeout: Duration::from_secs(600),
};

/// What a change of `count` items of the inventory proposes.
fn arranging(t: &mut Test, count: u32) -> Value {
    let ids: Vec<Uuid> = (0..u128::from(count)).map(Uuid::from_u128).collect();
    t.viewer.proposal = Proposal {
        things: Some(ids.as_slice().into()),
        grid_actions: count,
        ..Proposal::default()
    };
    arguments_of(count)
}

fn arguments_of(count: u32) -> Value {
    let ids: Vec<String> = (0..u128::from(count)).map(|n| Uuid::from_u128(n).to_string()).collect();
    json!({ "ids": ids })
}

/// Lets small changes run, and a change of `count` things ends at once.
fn small_changes(t: &mut Test) {
    t.core.choose(Choice::SmallChanges, true, t.now());
}

/// Whether a change of `count` things waits for the user.
fn asks(t: &mut Test, count: u32) -> bool {
    let arguments = arranging(t, count);
    let job = t.pending("arrange", arguments);
    let asks = *t.state(job) == State::Asking;
    if asks {
        t.answer(job, false);
    } else {
        assert!(matches!(t.state(job), State::Done(_)), "{:?}", t.state(job));
    }
    asks
}

#[test]
fn no_tool_changes_anything_on_a_bare_call_without_the_choice() {
    // every choice but the one that lets small changes run
    let mut t = Test::new();
    t.core.choose(Choice::TextsOfOthers, true, t.now());
    t.core.choose(Choice::FriendsAndPlaces, true, t.now());
    let arguments = arranging(&mut t, 1);
    t.viewer.proposal.preview = true;
    let changes: Vec<&'static str> = t.core.tools.iter().filter(|(s, _)| s.flags.writes()).map(|(s, _)| s.name).collect();
    assert!(changes.contains(&"arrange") && changes.contains(&"wear") && changes.contains(&"undo_last_batch"));
    // something to undo, so that the undo is asked too
    let done = t.pending("arrange", arguments.clone());
    t.answer(done, true);
    for name in changes {
        t.viewer.told();
        let takes = t.core.tools.iter().any(|(s, _)| s.name == name && !s.accepts.is_empty());
        t.time += 1000;
        match t.call(name, if takes { arguments.clone() } else { json!({}) }) {
            Reply::Pending(job) => {
                assert_eq!(*t.state(job), State::Asking, "{name}");
                t.answer(job, false);
            }
            Reply::Refused(_) => {}
            other => panic!("{name}: {other:?}"),
        }
        let told = t.viewer.told();
        assert!(
            told.iter().all(|t| !t.starts_with("apply") && !t.starts_with("undo")),
            "{name}: {told:?}"
        );
    }
    // and with it, only the inventory's own
    small_changes(&mut t);
    t.viewer.proposal.things = None;
    for name in ["tag", "wear", "build", "undo_last_batch"] {
        let given = matches!(name, "tag" | "wear");
        let job = t.pending(name, if given { Test::one_item() } else { json!({}) });
        assert_eq!(*t.state(job), State::Asking, "{name}");
        t.answer(job, false);
    }
}

#[test]
fn small_changes_run_up_to_the_cap_since_the_last_approval() {
    let mut t = Test::new();
    assert!(asks(&mut t, 1), "off by default");
    small_changes(&mut t);
    assert!(asks(&mut t, SOFT_CAP + 1), "over it at once");
    assert!(!asks(&mut t, 20));
    assert_eq!(t.done("viewer_status", json!({}))["small_changes_left"], json!(5));
    assert!(asks(&mut t, 6), "a declined request changes nothing to the count");
    assert!(!asks(&mut t, 5), "exactly the cap");
    // not one more, however small, whatever the choice or the session
    assert!(asks(&mut t, 1));
    t.core.choose(Choice::SmallChanges, false, t.now());
    small_changes(&mut t);
    assert!(asks(&mut t, 1));
    t.leave();
    t.connect("Again");
    t.accept();
    assert!(asks(&mut t, 1), "off again, with the session");
    small_changes(&mut t);
    assert!(asks(&mut t, 1));
    // the user's approval starts the count again
    let arguments = arranging(&mut t, 300);
    let job = t.pending("arrange", arguments);
    t.answer(job, true);
    assert!(!asks(&mut t, SOFT_CAP));
    assert!(asks(&mut t, 1));
}

#[test]
fn many_small_changes_are_not_a_way_around_the_cap() {
    let mut t = Test::new();
    small_changes(&mut t);
    let ran = (0..60)
        .take_while(|_| {
            t.time += 1000;
            !asks(&mut t, 1)
        })
        .count();
    assert_eq!(ran, SOFT_CAP as usize);
}

#[test]
fn a_change_that_must_be_read_always_asks() {
    let mut t = Test::new();
    small_changes(&mut t);
    // the tool says so of this call
    let arguments = arranging(&mut t, 1);
    t.viewer.proposal.ask = true;
    let job = t.pending("arrange", arguments);
    assert_eq!(*t.state(job), State::Asking);
    // and one more small change does not slip past the request that waits
    let arguments = arranging(&mut t, 1);
    let behind = t.queued("arrange", arguments);
    assert_eq!(*t.state(behind), State::Queued);
    let now = t.now();
    t.core.cancel_job(&mut t.viewer, behind, now);
    // what goes along counts too
    t.answer(job, false);
    let arguments = arranging(&mut t, 1);
    t.viewer.proposal.carried = SOFT_CAP;
    let job = t.pending("arrange", arguments);
    assert_eq!(*t.state(job), State::Asking);
    // and what it sends, not only the things it names
    t.answer(job, false);
    let arguments = arranging(&mut t, 1);
    t.viewer.proposal.grid_actions = SOFT_CAP + 1;
    let job = t.pending("arrange", arguments);
    assert_eq!(*t.state(job), State::Asking);
}

#[test]
fn a_new_folder_costs_one_and_every_tool_of_the_inventory_shares_the_count() {
    let mut t = Test::new();
    let own = |name| ToolSpec {
        scope: Scope::INVENTORY,
        unasked: true,
        ..tool(name, &[Flag::ReachesGrid], &[], &[])
    };
    t.core.register(own("make")).expect("sound");
    // a group of its own, of data kept here
    let tags = ToolSpec {
        scope: Scope("tags"),
        flags: Flags::of(&[Flag::ChangesLocal]),
        ..own("tags_make")
    };
    t.core.register(tags).expect("sound");
    // and one that says it must be asked
    let merge = ToolSpec {
        unasked: false,
        ..own("merge")
    };
    t.core.register(merge).expect("sound");
    t.core.choose(Choice::Scope(Scope("tags")), true, t.now());
    small_changes(&mut t);

    let new = |name: &str| Spot::NewFolder {
        name: Shown::Name(name.into()),
        within: Box::new(Spot::Folder(Uuid::from_u128(900))),
    };
    let making = |makes: Vec<Spot>| Proposal {
        diff: Some(Vec::new()),
        makes,
        ..Proposal::default()
    };
    t.core.take_records();
    t.viewer.proposal = making(vec![new(WORDS)]);
    t.viewer.proposal.grid_actions = 1;
    let job = t.pending("make", json!({ "tag": WORDS }));
    assert!(
        matches!(t.state(job), State::Done(_)),
        "a name of the assistant's is no reason to ask"
    );
    assert_eq!(t.core.small_changes_left(), SOFT_CAP - 1);
    // no request showed the name: the activity has it
    let told = t.core.take_records().into_iter().find_map(|record| match record.event {
        Event::Unasked { tool, cost, names, .. } => Some((tool, cost, names)),
        _ => None,
    });
    let quoted: String = WORDS.chars().take(crate::approval::QUOTE).collect();
    assert_eq!(told, Some(("make", 1, vec![quoted])));

    // two folders and three things, one of them with ten in it
    let arguments = arranging(&mut t, 3);
    let to = new("Hats");
    let moved = |n| Delta::own(Uuid::from_u128(n), Spot::Nowhere, to.clone());
    t.viewer.proposal = making(vec![to.clone(), new("Shoes")]);
    t.viewer.proposal.diff = Some((0..3).map(moved).collect());
    t.viewer.proposal.carried = 10;
    t.pending("arrange", arguments);
    assert_eq!(t.core.small_changes_left(), SOFT_CAP - 16);
    // what is sent nowhere counts the same
    t.viewer.proposal = making(vec![new("a"), new("b")]);
    let job = t.pending("tags_make", json!({}));
    assert!(matches!(t.state(job), State::Done(_)));
    assert_eq!(t.core.small_changes_left(), SOFT_CAP - 18);

    t.viewer.proposal = making(vec![new("a")]);
    let job = t.pending("merge", json!({}));
    assert_eq!(*t.state(job), State::Asking, "it opted out");
    t.answer(job, false);
    // eight folders no longer fit, seven do, then nothing does
    let many = |count| making((0..count).map(|n| new(&format!("f{n}"))).collect());
    t.viewer.proposal = many(8);
    let job = t.pending("make", json!({}));
    assert_eq!(*t.state(job), State::Asking);
    t.answer(job, false);
    t.viewer.proposal = many(7);
    let job = t.pending("make", json!({}));
    assert!(matches!(t.state(job), State::Done(_)));
    assert_eq!(t.core.small_changes_left(), 0);
    assert!(asks(&mut t, 1));
    t.viewer.proposal = many(1);
    let job = t.pending("make", json!({}));
    assert_eq!(*t.state(job), State::Asking);
    t.answer(job, true);
    assert_eq!(t.core.small_changes_left(), SOFT_CAP, "approved: the count starts again");
}

#[test]
fn no_small_change_while_the_user_is_away() {
    let mut t = Test::new();
    small_changes(&mut t);
    for attended in [Attended::Away, Attended::Unknown] {
        t.viewer.facts.attended = attended;
        let arguments = arranging(&mut t, 1);
        assert_eq!(t.refused("arrange", arguments), Refusal::Away);
    }
    assert!(t.viewer.told().is_empty());
}

/// Asks to wear `count` items, as one action.
fn wearing(t: &mut Test, count: u32) -> JobId {
    let arguments = arranging(t, count);
    t.viewer.proposal.grid_actions = 1;
    let point = |n| Spot::Worn(Worn::Point(n));
    let ids = (0..u128::from(count)).map(Uuid::from_u128);
    let mut diff: Vec<Delta> = ids.map(|id| Delta::own(id, Spot::Nowhere, point(2))).collect();
    diff.push(Delta {
        along: true,
        ..Delta::own(Uuid::from_u128(500), point(2), Spot::Nowhere)
    });
    t.viewer.proposal.diff = Some(diff);
    t.viewer.applied.push_back(Applied::Later(TEN_MINUTES));
    t.pending("wear", arguments)
}

#[test]
fn an_outfit_is_asked_every_time_and_counts_as_one_action() {
    let mut t = Test::new();
    small_changes(&mut t);
    let job = wearing(&mut t, 12);
    assert_eq!(*t.state(job), State::Asking, "the choice for small changes is not for it");
    let (_, prompt) = t.core.prompts().next().expect("a request");
    assert_eq!((prompt.kind, prompt.count, prompt.diff.len()), (Kind::Batch, 12, 13));
    t.answer(job, true);
    for _ in 0..3 {
        t.poll(1000);
    }
    assert_eq!(t.viewer.tokens, 1, "however many things go on");
    assert_eq!(t.core.daily().actions, 1, "others see it: counted for the day");
}

#[test]
fn an_outfit_does_not_change_while_the_user_is_away_or_restricted() {
    for (attended, rlva_held, why) in [
        (Attended::Away, false, Refusal::Away),
        (Attended::Unknown, false, Refusal::Away),
        (Attended::Present, true, Refusal::RlvaHeld),
    ] {
        let mut t = Test::new();
        t.viewer.facts.attended = attended;
        t.viewer.facts.rlva_held = rlva_held;
        assert_eq!(t.refused("wear", Test::one_item()), why);
        assert!(t.viewer.told().is_empty());
    }
}

#[test]
fn a_change_of_nothing_or_of_other_things_is_refused() {
    let mut t = Test::new();
    let arguments = arranging(&mut t, 3);
    t.viewer.proposal.things = Some([].into());
    assert_eq!(t.refused("arrange", arguments.clone()), Refusal::NothingToChange);
    t.viewer.proposal.things = Some([Uuid::from_u128(99)].into());
    assert_eq!(
        t.refused("arrange", arguments.clone()),
        Refusal::NothingToChange,
        "not among those given"
    );
    // the request says both numbers
    t.viewer.proposal.things = Some([Uuid::from_u128(1)].into());
    t.pending("arrange", arguments);
    let asked = t.core.prompts().next().map(|(job, p)| (job, p.count, p.given)).expect("a request");
    assert_eq!((asked.1, asked.2), (1, Some(3)));
    t.answer(asked.0, false);
    // the same of what a diff names; what comes along was not given
    let to = |n| Delta::own(Uuid::from_u128(n), Spot::Nowhere, Spot::Worn(Worn::Point(1)));
    t.viewer.proposal.diff = Some(Vec::new());
    assert_eq!(
        t.refused("arrange", arguments_of(3)),
        Refusal::NothingToChange,
        "whatever `things` says"
    );
    let mut diff = vec![to(1), to(99)];
    t.viewer.proposal.diff = Some(diff.clone());
    assert_eq!(t.refused("arrange", arguments_of(3)), Refusal::NothingToChange);
    diff[1].along = true;
    t.viewer.proposal.diff = Some(diff);
    let job = t.pending("arrange", arguments_of(3));
    assert_eq!(t.core.prompts().next().map(|(asked, p)| (asked, p.count)), Some((job, 1)));
}

/// A change of `count` things that runs, 50 at a time.
fn moving(t: &mut Test, count: u32) -> JobId {
    let arguments = arranging(t, count);
    t.viewer.chunk = 50;
    t.viewer.applied.push_back(Applied::Later(TEN_MINUTES));
    t.pending("arrange", arguments)
}

#[test]
fn the_inventory_goes_in_groups_with_no_limit_of_the_day() {
    let mut t = Test::new();
    let job = moving(&mut t, 200);
    t.answer(job, true);
    t.poll(100);
    assert_eq!(t.viewer.tokens, 50);
    t.poll(100);
    assert_eq!(t.viewer.tokens, 50, "one group a second");
    for _ in 0..10 {
        t.poll(1000);
    }
    assert_eq!(t.viewer.tokens, 200, "and no more than was approved");
    assert_eq!(t.core.daily().actions, 0);
    let now = t.now();
    t.core.cancel_job(&mut t.viewer, job, now);
    let status = t.done("job_status", json!({ "job": job.to_string() }));
    assert_eq!(
        status,
        json!({ "job": "j1", "state": "cancelled", "done": 1, "total": 2 }),
        "how far it went"
    );
    assert_eq!(t.undoable(), Some(200), "stopped, it can still be undone");
}

#[test]
fn an_undo_that_lasts_takes_the_rate_and_waits_for_the_user() {
    let mut t = Test::new();
    let job = moving(&mut t, 50);
    t.answer(job, true);
    t.poll(100);
    // Undo stops what runs, and works once the session is over
    t.viewer.undos.push_back(Applied::Later(TEN_MINUTES));
    t.viewer.told();
    let now = t.now();
    let undo = t.core.undo_last(&mut t.viewer, now).expect("something to undo");
    assert_eq!(t.viewer.told(), [format!("cancel {job}"), format!("undo {job}")]);
    assert_eq!(t.core.can_undo(), None, "it runs");
    assert_eq!(t.core.undo_last(&mut t.viewer, now), Err(Refusal::ChangeRunning(None)));
    let follow = json!({ "job": undo.to_string() });
    assert_eq!(t.refused("job_cancel", follow), Refusal::UnknownJob, "the user's own");
    t.leave();
    let paused = |t: &Test| matches!(t.state(undo), State::Running { paused: Some(_), .. });
    t.viewer.facts.rlva_held = true;
    t.poll(2000);
    assert!(paused(&t));
    t.viewer.facts.rlva_held = false;
    t.viewer.facts.attended = Attended::Away;
    t.poll(2000);
    assert!(paused(&t));
    assert_eq!(t.viewer.tokens, 50);
    t.viewer.facts.attended = Attended::Present;
    t.poll(2000);
    t.poll(2000);
    assert_eq!(t.viewer.tokens, 100, "no more than the change was");
    t.viewer.steps.push_back(Step::Done(Output::Label("undone")));
    t.poll(100);
    assert!(matches!(t.state(undo), State::Done(_)));
    assert!(t.viewer.undoable.is_empty() && t.core.can_undo().is_none());
}

#[test]
fn one_undo_covers_every_change_that_ran_unasked() {
    let mut t = Test::new();
    small_changes(&mut t);
    let first = t.pending("tag", Test::one_item());
    t.answer(first, true);
    let small: Vec<JobId> = (0..3)
        .map(|_| {
            let arguments = arranging(&mut t, 2);
            t.pending("arrange", arguments)
        })
        .collect();
    t.viewer.told();
    let undo = t.pending("undo_last_batch", json!({}));
    assert_eq!(t.core.prompts().next().map(|(_, prompt)| prompt.count), Some(9));
    t.answer(undo, true);
    assert_eq!(
        t.viewer.told(),
        [2, 1, 0].map(|n: usize| format!("undo {}", small[n])),
        "the newest first"
    );
    // then the one the user approved
    let now = t.now();
    assert!(t.core.undo_last(&mut t.viewer, now).is_ok());
    assert_eq!(t.viewer.told(), [format!("undo {first}")]);
}

#[test]
fn a_change_of_this_pc_alone_runs_unasked_only_when_its_tool_is_made_for_it() {
    let mut t = Test::new();
    small_changes(&mut t);
    let asks = |t: &Test, job| *t.state(job) == State::Asking;
    // "tag" does not say so: always asked, however small
    let job = t.pending("tag", Test::one_item());
    assert!(asks(&t, job));
    t.answer(job, false);
    // what each thing gets counts: 3 things here, and 22 more
    t.viewer.proposal.carried = 22;
    t.viewer.proposal.count = 1;
    let job = t.pending("mark", Test::one_item());
    assert!(matches!(t.state(job), State::Done(_)));
    assert_eq!(t.core.small_changes_left(), 2);
    t.viewer.proposal.carried = 2;
    let job = t.pending("mark", Test::one_item());
    assert!(asks(&t, job), "3 is past what is left");
    t.answer(job, true);
    assert_eq!(t.core.small_changes_left(), 25);
    // a tag to make counts like the rest: one rule
    t.viewer.proposal.carried = 0;
    t.viewer.proposal.makes = vec![crate::diff::Place::Tag(crate::diff::TagPlace::new("object.prim", "object"))];
    let job = t.pending("mark", Test::one_item());
    assert!(matches!(t.state(job), State::Done(_)));
    assert_eq!(t.core.small_changes_left(), 23);
}

#[test]
fn a_change_someone_came_over_holds_no_other_back() {
    let mut t = Test::new();
    small_changes(&mut t);
    let approved = moving(&mut t, 50);
    t.answer(approved, true);
    t.viewer.steps.push_back(Step::Done(Output::Int(1)));
    t.poll(100);
    t.viewer.proposal = Proposal {
        count: 1,
        ..Proposal::default()
    };
    let local = t.pending("mark", Test::one_item());
    assert!(matches!(t.state(local), State::Done(_)));
    assert_eq!((t.undoable(), t.core.undo_superseded()), (Some(3), false));
    // the user changed the same since: it is passed over, and may come back
    t.viewer.superseded.push(local);
    t.poll(100);
    assert_eq!((t.undoable(), t.core.undo_superseded()), (Some(50), true));
    t.viewer.superseded.clear();
    t.poll(100);
    assert_eq!((t.undoable(), t.core.undo_superseded()), (Some(3), false));
    // alone, the refusal says why
    t.viewer.superseded.push(local);
    let now = t.now();
    assert!(t.core.undo_last(&mut t.viewer, now).is_ok());
    assert_eq!(t.viewer.told().last(), Some(&format!("undo {approved}")));
    assert_eq!(t.refused("undo_last_batch", json!({})), Refusal::ChangedSince);
    assert_eq!(t.core.undo_last(&mut t.viewer, now), Err(Refusal::ChangedSince));
    // taken back in a window of the viewer: nothing of it is left here
    t.viewer.undoable.remove(&local);
    t.poll(100);
    assert!(!t.core.undo_superseded());
    assert_eq!(t.refused("undo_last_batch", json!({})), Refusal::NothingToUndo);
}

#[test]
fn an_undo_of_this_pc_alone_does_not_wait_for_the_grid() {
    let mut t = Test::new();
    let job = t.pending("tag", Test::one_item());
    t.answer(job, true);
    t.core.pause_grid();
    let undo = t.pending("undo_last_batch", json!({}));
    t.answer(undo, true);
    assert!(matches!(t.state(undo), State::Done(_)));
    let job = t.pending("tag", Test::one_item());
    t.answer(job, true);
    let now = t.now();
    assert!(t.core.undo_last(&mut t.viewer, now).is_ok());
}

#[test]
fn an_undo_that_stops_keeps_what_is_left() {
    let mut t = Test::new();
    small_changes(&mut t);
    let small: Vec<JobId> = (0..3)
        .map(|_| {
            let arguments = arranging(&mut t, 2);
            t.pending("arrange", arguments)
        })
        .collect();
    t.viewer.undos = [Applied::Done(Output::None), Applied::Refused(Refusal::Tool("no"))].into();
    let now = t.now();
    let undo = t.core.undo_last(&mut t.viewer, now).expect("something");
    assert_eq!(*t.state(undo), State::Failed(Refusal::Tool("no")));
    // the one that failed is passed over: the other one is next
    let next = t.core.can_undo().expect("two left");
    assert_eq!((next.things, next.more, next.failed), (3, 1, false));
    t.viewer.told();
    assert!(t.core.undo_last(&mut t.viewer, now).is_ok());
    assert_eq!(t.viewer.told(), [format!("undo {}", small[0])]);
    // and it is tried again once it is all there is
    let last = t.core.can_undo().expect("the one that failed");
    assert_eq!((last.things, last.more, last.failed), (3, 0, true));
    // one that has nothing left goes
    t.viewer.undos = [Applied::Refused(Refusal::Tool("no"))].into();
    t.viewer.undoable.remove(&small[1]);
    assert!(t.core.undo_last(&mut t.viewer, now).is_ok());
    assert_eq!(t.viewer.told(), [format!("undo {}", small[1]), format!("forget {}", small[1])]);
    assert_eq!(t.core.can_undo(), None);
}

#[test]
fn the_choice_taken_back_stops_a_change_it_let_run() {
    let mut t = Test::new();
    small_changes(&mut t);
    let job = moving(&mut t, 10);
    t.viewer.chunk = 5;
    t.poll(100);
    assert!(matches!(t.state(job), State::Running { .. }));
    t.core.choose(Choice::SmallChanges, false, t.now());
    t.poll(100);
    assert_eq!(*t.state(job), State::Failed(Refusal::ChoiceTakenBack));
    assert_eq!(t.undoable(), Some(5));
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
    assert_eq!(status["world_actions_left_today"], json!(1500));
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
                pictures: Vec::new(),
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
    assert!(events.contains(&Event::JobEnded {
        job,
        state: "done",
        why: None
    }));
    assert_eq!(events.last(), Some(&Event::Ended(End::Stopped)));
    assert!(t.core.take_records().is_empty());
}

#[test]
fn pictures_are_asked_for_every_time() {
    let mut t = Test::new();
    let now = t.now();
    t.core.choose(Choice::SmallChanges, true, now);
    for _ in 0..3 {
        let job = t.pending("portrait", json!({}));
        assert_eq!(t.state(job), &State::Asking);
        assert_eq!(t.core.prompts().next().map(|(_, prompt)| prompt.kind), Some(Kind::Look));
        t.portraits(&["front"]);
        assert!(t.answer(job, true));
        assert_eq!(t.state(job).name(), "done");
        t.time += 10_000;
    }
    // refused, nothing is taken
    t.viewer.told.clear();
    let job = t.pending("portrait", json!({}));
    t.answer(job, false);
    assert_eq!(t.viewer.told, [format!("prepare {job}"), format!("discard {job}")]);
    assert_eq!(t.follow(job).pictures(), []);
}

#[test]
fn pictures_are_sent_once_and_not_kept() {
    let mut t = Test::new();
    let job = t.pending("portrait", json!({}));
    t.portraits(&["back", "front"]);
    t.answer(job, true);
    t.core.take_records();
    let first = t.follow(job);
    let names = |reply: &Reply| reply.pictures().iter().map(|p| p.name()).collect::<Vec<_>>();
    assert_eq!(names(&first), ["back", "front"], "in the order asked");
    assert_eq!(first.body()["result"]["result"][1]["picture"], "front");
    let sent = t.core.take_records().into_iter().any(|record| match record.event {
        Event::Sent { pictures, .. } => pictures == first.pictures(),
        _ => false,
    });
    assert!(sent, "the log has what left");
    let again = t.follow(job);
    assert_eq!(names(&again), [""; 0]);
    assert_eq!(again.body()["state"], "done");
    assert!(again.body()["note"].is_string());
    assert!(t.core.jobs.iter().all(|job| job.pictures.is_empty()));
    // those nobody came for go when newer ones are made
    t.time += 10_000;
    let left = t.pending("portrait", json!({}));
    t.portraits(&["left"]);
    t.answer(left, true);
    t.time += 10_000;
    let newer = t.pending("portrait", json!({}));
    t.portraits(&["face"]);
    t.answer(newer, true);
    assert_eq!(names(&t.follow(left)), [""; 0]);
    assert_eq!(names(&t.follow(newer)), ["face"]);
}

#[test]
fn pictures_have_a_rate_of_their_own() {
    let mut t = Test::new();
    let job = t.pending("portrait", json!({}));
    t.answer(job, false);
    t.time += 9_000;
    assert_eq!(t.refused("portrait", json!({})), Refusal::LooksTooSoon);
    assert!(t.viewer.told.last().is_some_and(|told| told.starts_with("discard")));
    // connecting again gives none back
    t.leave();
    t.connect("Again");
    t.accept();
    assert_eq!(t.refused("portrait", json!({})), Refusal::LooksTooSoon);
    t.done("plain", json!({}));
    t.time += 1_500;
    t.pending("portrait", json!({}));
}

#[test]
fn a_picture_changes_nothing() {
    let mut t = Test::new();
    let change = t.pending("tag", Test::one_item());
    t.answer(change, true);
    let before = t.core.can_undo();
    assert!(before.is_some());
    t.core.unasked = 7;
    let job = t.pending("portrait", json!({}));
    t.portraits(&["front"]);
    t.answer(job, true);
    assert_eq!(t.core.can_undo(), before, "the change before can still be undone");
    assert_eq!(t.core.unasked, 7, "and the count of small changes goes on");
}

#[test]
fn no_picture_is_asked_for_or_taken_while_the_user_is_away() {
    let mut t = Test::new();
    for attended in [Attended::Away, Attended::Unknown] {
        t.viewer.facts.attended = attended;
        assert_eq!(t.refused("portrait", json!({})), Refusal::Away);
    }
    t.viewer.facts.attended = Attended::Present;
    let job = t.pending("portrait", json!({}));
    t.viewer.facts.rlva_held = true;
    t.answer(job, true);
    assert_eq!(t.state(job), &State::Failed(Refusal::RlvaHeld));
}
