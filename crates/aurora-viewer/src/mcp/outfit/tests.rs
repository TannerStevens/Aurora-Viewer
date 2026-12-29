//! Through the core and the real tools, on the demo's outfit: its objects
//! are on an avatar, and a server that answers at once puts them on and
//! takes them off.

use super::*;
use crate::demo::{DEMO_AGENT, HANDLE, action_avatar, outfit_attachment};
use crate::mcp::{Around, Providers, Viewer, all_providers};
use crate::world::inventory::actions as rules;
use aurora_mcp::approval::Prompt;
use aurora_mcp::budget::Limits;
use aurora_mcp::job::State;
use aurora_mcp::policy::Attended;
use aurora_mcp::{Core, Now, Reply};
use aurora_net::{AttachRequest, NetEvent};
use std::collections::VecDeque;

// `appearance::seed_demo`
const SHAPE: u128 = 710;
const TATTOO: u128 = 714;
const JACKET: u128 = 715;
/// On the skull (2).
const HAIR: u128 = 717;
/// On the left foot (7).
const BOOTS: u128 = 720;
const SPARE_SHIRT: u128 = 722;
/// Last worn on the left hand (5).
const SPARE_OBJECT: u128 = 723;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

#[derive(Clone, Copy)]
enum Answer {
    Refuses,
    Silent,
    /// The outfit is written, and no object comes on.
    NoObject,
    /// The viewer itself could not.
    NotSent,
}

struct Test {
    core: Core,
    providers: Providers,
    world: World,
    around: Around,
    start: Instant,
    milliseconds: u64,
    sent: Vec<Change>,
    answers: VecDeque<Answer>,
}

impl Test {
    fn new() -> Test {
        let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        world.agent_id = DEMO_AGENT;
        world.inventory.owner = DEMO_AGENT;
        world.inventory.root = id(1);
        world.outfit = crate::world::outfit::OutfitRestore::finished();
        world.apply(NetEvent::MainRegionChanged { handle: HANDLE });
        appearance::seed_demo(&mut world.inventory, DEMO_AGENT);
        let start = Instant::now();
        let now = Now { instant: start, unix: 0 };
        let mut core = Core::new(Limits::default(), Default::default(), now);
        let providers = Providers::new(all_providers(), &mut core);
        assert!(core.connect("Test", now).is_ok());
        core.accept(now);
        let mut test = Test {
            core,
            providers,
            world,
            around: Around {
                attended: Attended::Present,
                ..Around::default()
            },
            start,
            milliseconds: 0,
            sent: Vec::new(),
            answers: VecDeque::new(),
        };
        test.world.apply(NetEvent::ObjectUpdates {
            handle: HANDLE,
            objects: vec![action_avatar(false)],
        });
        for n in 717..722 {
            test.rez(id(n), 0);
        }
        test
    }

    /// Another item like `of`, not worn.
    fn copy(&mut self, of: u128, n: u128, change: impl FnOnce(&mut aurora_net::inventory::InvItem)) -> Uuid {
        let mut item = self.world.inventory.items[&id(of)].clone();
        (item.id, item.name) = (id(n), format!("item {n}"));
        change(&mut item);
        self.world.inventory.add_items(vec![item]);
        id(n)
    }

    fn rez(&mut self, item: Uuid, point: u8) {
        self.kill(item);
        let it = &self.world.inventory.items[&item];
        let object = outfit_attachment(&AttachRequest {
            item_id: item,
            owner_id: DEMO_AGENT,
            point,
            add: true,
            flags: it.flags,
            group_mask: 0,
            everyone_mask: 0,
            next_owner_mask: 0,
            name: it.name.clone(),
            desc: String::new(),
        });
        self.world.apply(NetEvent::ObjectUpdates {
            handle: HANDLE,
            objects: vec![object],
        });
    }

    fn kill(&mut self, item: Uuid) {
        let object = self.world.worn_attachment(&item).and_then(|idx| self.world.objects.get(idx));
        if let Some(local_id) = object.map(|o| o.key.local_id) {
            self.world.apply(NetEvent::ObjectsKilled {
                handle: HANDLE,
                local_ids: vec![local_id],
            });
        }
    }

    /// What `App::change_outfit` and the servers do.
    fn send(&mut self, request: Uuid, change: &Change) {
        self.sent.push(change.clone());
        let outcome = match self.answers.pop_front() {
            Some(Answer::Silent) => return,
            Some(Answer::Refuses) => Dressed::Refused,
            Some(Answer::NotSent) => Dressed::NotSent,
            Some(Answer::NoObject) => {
                self.write(change);
                Dressed::Written
            }
            None => {
                for (item, point) in self.write(change) {
                    self.rez(item, point);
                }
                Dressed::Written
            }
        };
        for provider in &mut self.providers.list {
            provider.dressed(request, outcome);
        }
    }

    /// Writes the outfit and takes objects off; gives those to put on.
    fn write(&mut self, change: &Change) -> Vec<(Uuid, u8)> {
        let action = change.action();
        let worn = self.world.outfit_attachment_points();
        let requests = appearance::attachments_for_action(&self.world.inventory, DEMO_AGENT, &action);
        let (mutation, _) = appearance::plan(&self.world.inventory, action, &worn).expect("a plan");
        for item in dressing::difference(&self.world.inventory, &mutation, &requests, &worn).comes_off {
            self.kill(item);
        }
        assert!(appearance::demo_mutate(&mut self.world.inventory, DEMO_AGENT, &mutation).is_ok());
        requests.iter().map(|request| (request.item_id, request.point)).collect()
    }

    /// The user's own change, in their windows.
    fn by_hand(&mut self, change: Change) {
        for (item, point) in self.write(&change) {
            self.rez(item, point);
        }
    }

    fn with<R>(&mut self, act: impl FnOnce(&mut Core, &mut Viewer<'_>, Now) -> R) -> R {
        let now = Now {
            instant: self.start + Duration::from_millis(self.milliseconds),
            unix: self.milliseconds / 1000,
        };
        let mut sends = Vec::new();
        let mut viewer = Viewer {
            providers: &mut self.providers,
            world: &mut self.world,
            around: &self.around,
            look: &mut crate::mcp::look::Desk::default(),
            sends: &mut sends,
            log: None,
        };
        let result = act(&mut self.core, &mut viewer, now);
        for send in sends {
            let AgentCmd::Outfit { request, change, .. } = send else {
                panic!("{send:?}")
            };
            self.send(request, &change);
        }
        result
    }

    fn call(&mut self, tool: &str, args: Value) -> Reply {
        self.milliseconds += 1000;
        self.with(|core, viewer, now| core.call(viewer, 1, tool, args, now))
            .expect("no land needed")
    }

    fn read(&mut self, tool: &str) -> Value {
        match self.call(tool, json!({})) {
            Reply::Done(body) => body,
            other => panic!("{other:?}"),
        }
    }

    fn refused(&mut self, tool: &str, args: Value) -> Refusal {
        match self.call(tool, args) {
            Reply::Refused(why) => why,
            other => panic!("{other:?}"),
        }
    }

    fn asked(&mut self, tool: &str, args: Value) -> JobId {
        match self.call(tool, args) {
            Reply::Pending(job) => job,
            other => panic!("{other:?}"),
        }
    }

    fn prompt(&self) -> &Prompt {
        self.core.prompts().next().expect("a request").1
    }

    /// What the change takes along, from where to where.
    fn along(&self) -> Vec<(Thing, diff::Place, diff::Place)> {
        let along = self.prompt().diff.iter().filter(|delta| delta.along);
        along
            .map(|delta| (delta.thing.clone(), delta.from.clone(), delta.to.clone()))
            .collect()
    }

    fn answer(&mut self, job: JobId, approved: bool) {
        self.with(|core, viewer, now| core.answer(viewer, job, approved, now));
    }

    fn wait(&mut self, seconds: u64) {
        for _ in 0..seconds * 4 {
            self.milliseconds += 250;
            self.with(|core, viewer, now| core.poll(viewer, now));
        }
    }

    fn state(&self, id: JobId) -> &State {
        self.core.jobs().find(|(job, ..)| *job == id).expect("the job").2
    }

    fn result(&self, job: JobId) -> Value {
        match self.state(job) {
            State::Done(body) => body["result"].clone(),
            other => panic!("{other:?}"),
        }
    }

    fn approved(&mut self, tool: &str, args: Value) -> Value {
        let job = self.asked(tool, args);
        self.answer(job, true);
        self.wait(5);
        self.result(job)
    }

    fn undo(&mut self) -> Value {
        let job = self
            .with(|core, viewer, now| core.undo_last(viewer, now))
            .expect("something to undo");
        self.wait(5);
        // one result for each change it undid
        self.result(job)[0].clone()
    }

    fn worn(&self) -> Outfit {
        outfit(&self.world)
    }

    fn point(&self, n: u128) -> Option<u8> {
        self.worn().get(&id(n)).map(|place| place.slot)
    }
}

fn items(ids: &[u128]) -> Value {
    let ids: Vec<String> = ids.iter().map(|n| id(*n).to_string()).collect();
    json!({ "ids": ids })
}

fn on(worn: Worn) -> diff::Place {
    diff::Place::Worn(worn)
}

fn wear(ids: &[u128], replace: bool, point: Option<u8>) -> Value {
    let mut args = items(ids);
    args["replace"] = json!(replace);
    if let Some(point) = point {
        args["point"] = json!(point);
    }
    args
}

#[test]
fn the_outfit_is_told_with_its_points_and_layers() {
    let mut t = Test::new();
    let body = t.read("outfit_current");
    let rows = body["result"]["worn"].as_array().expect("rows").clone();
    assert_eq!(rows.len(), 12);
    let of = |kind: &str| rows.iter().filter(|row| row["kind"] == kind).count();
    assert_eq!((of("attachment"), of("clothing"), of("body_part")), (5, 3, 4));
    let hair = rows
        .iter()
        .find(|row| row["id"]["item"] == json!(id(HAIR).to_string()))
        .expect("hair");
    assert_eq!(hair["point"], json!({ "id": 2, "name": { "untrusted": "Skull" }, "on": "body" }));
    let jacket = rows.iter().find(|row| row["type"] == "jacket").expect("a jacket");
    assert_eq!(jacket["layer"], 0);
    assert!(body.get("incomplete").is_none_or(|v| v == false), "{body}");
    let points = t.read("attach_points");
    let points = points["result"]["points"].as_array().expect("points");
    let skull = points.iter().find(|point| point["id"] == 2).expect("the skull");
    assert_eq!(skull["holds"].as_array().map(Vec::len), Some(1));
    assert!(points.iter().any(|point| point["on"] == "hud"));
}

#[test]
fn an_outfit_that_loads_is_said_to_and_is_not_changed() {
    let mut t = Test::new();
    let cof = appearance::cof(&t.world.inventory).expect("the outfit");
    t.world.inventory.folders.get_mut(&cof).expect("the outfit").state = crate::world::inventory::FetchState::Fetching;
    assert_eq!(t.read("outfit_current")["incomplete"], true);
    assert_eq!(t.refused("outfit_wear", wear(&[SPARE_SHIRT], false, None)), LOADING);
    assert_eq!(t.refused("outfit_take_off", items(&[JACKET])), LOADING);
}

#[test]
fn what_cannot_be_worn_refuses_the_call() {
    let mut t = Test::new();
    let trash = t.world.inventory.system_folder(14).expect("a Trash");
    t.copy(HAIR, 60, |it| it.parent = trash);
    t.copy(HAIR, 61, |it| it.asset_type = 21);
    t.copy(HAIR, 62, |it| it.asset_type = 24);
    t.copy(HAIR, 63, |it| it.asset_type = 7);
    t.copy(HAIR, 64, |it| it.flags = 0);
    t.copy(HAIR, 65, |it| it.flags |= 0x20_0000);
    appearance::seed_bridge(&mut t.world.inventory, DEMO_AGENT, id(66));
    let several = appearance::coalesced(&t.world.inventory.items[&id(65)]);
    assert!(several, "the flag of a coalesced object");
    for (args, why) in [
        (wear(&[60], false, None), IN_TRASH),
        (wear(&[61], false, None), GESTURE),
        (wear(&[62], false, None), LINK),
        (wear(&[63], false, None), KIND),
        (wear(&[999], false, None), UNKNOWN),
        (wear(&[64], true, None), NO_SAVED_POINT),
        (wear(&[65], false, None), SEVERAL),
        (wear(&[66], false, None), BRIDGE),
        // one bad item refuses the others with it
        (wear(&[SPARE_SHIRT, 60], false, None), IN_TRASH),
        (wear(&[SPARE_SHIRT], false, Some(2)), POINT_KIND),
        (wear(&[SPARE_OBJECT], false, Some(120)), NO_POINT),
        (wear(&[SPARE_OBJECT, 64], true, Some(2)), ONE_EACH),
        (wear(&[HAIR, JACKET, SHAPE], false, None), Refusal::NothingToChange),
        (wear(&(800..821).collect::<Vec<_>>(), false, None), TOO_MANY),
    ] {
        assert_eq!(t.refused("outfit_wear", args.clone()), why, "{args}");
    }
    assert_eq!(t.refused("outfit_take_off", items(&[SHAPE])), BODY_PART);
    assert_eq!(t.refused("outfit_take_off", items(&[SPARE_SHIRT])), Refusal::NothingToChange);
    assert!(t.sent.is_empty());
}

#[test]
fn no_more_objects_than_the_user_can_wear() {
    let mut t = Test::new();
    for n in 0..33 {
        t.copy(HAIR, 1000 + n, |_| {});
        t.by_hand(Change::Wear {
            items: vec![id(1000 + n)],
            replace: false,
            point: 0,
        });
    }
    assert_eq!(t.world.outfit_attachment_points().len(), 38);
    assert_eq!(t.refused("outfit_wear", wear(&[SPARE_OBJECT], false, None)), LIMIT);
    // in the place of another, there is room
    t.asked("outfit_wear", wear(&[SPARE_OBJECT], true, Some(7)));
}

#[test]
fn adding_is_the_default_and_can_be_undone() {
    let mut t = Test::new();
    let before = t.worn();
    let job = t.asked("outfit_wear", items(&[SPARE_SHIRT, SPARE_OBJECT, JACKET]));
    let prompt = t.prompt();
    assert_eq!((prompt.action, prompt.count, prompt.diff.len()), ("wear", 2, 2));
    // clothing goes among its type; the point of an object that is added is
    // the one it remembers, which only the simulator knows
    assert_eq!(
        prompt.diff,
        [
            Delta::own(id(SPARE_SHIRT), diff::Place::Nowhere, on(Worn::Layer(4))),
            Delta::own(id(SPARE_OBJECT), diff::Place::Nowhere, on(Worn::WhereLast)),
        ]
    );
    assert!(prompt.lines.iter().any(|line| line.label == "left_already_worn"));
    assert!(t.sent.is_empty(), "nothing before the answer");
    t.answer(job, true);
    t.wait(5);
    assert_eq!(t.result(job), json!({ "put_on": 2, "taken_off": 0, "moved": 0 }));
    assert_eq!((t.point(SPARE_SHIRT), t.point(SPARE_OBJECT)), (Some(4), Some(5)));
    assert_eq!(t.undo(), json!({ "put_back": 2, "left_as_they_are": 0 }));
    assert_eq!(t.worn(), before);
}

#[test]
fn the_request_names_what_comes_off_and_what_moves() {
    let mut t = Test::new();
    let before = t.worn();
    t.copy(SHAPE, 60, |_| {});
    let job = t.asked("outfit_wear", wear(&[60], false, None));
    let shape = (Thing::Own(id(SHAPE)), on(Worn::Layer(0)), diff::Place::Nowhere);
    assert_eq!(t.along(), [shape], "even when added");
    t.answer(job, true);
    t.wait(5);
    t.undo();
    assert_eq!(t.worn(), before, "the first shape again");
    let job = t.asked("outfit_wear", wear(&[BOOTS], true, Some(2)));
    let hair = (Thing::Own(id(HAIR)), on(Worn::Point(2)), diff::Place::Nowhere);
    assert_eq!(t.along(), [hair]);
    let prompt = t.prompt();
    assert_eq!((prompt.action, prompt.count, prompt.given), ("wear_replacing", 1, Some(1)));
    // the skull loses the hair and gets the boots
    let skull = prompt.places.iter().find(|at| at.place == on(Worn::Point(2))).expect("the skull");
    assert_eq!((skull.leaves.len(), skull.arrives.len()), (1, 1));
    assert_eq!(prompt.places.len(), 2, "and where the boots were");
    t.answer(job, true);
    t.wait(5);
    assert_eq!(t.result(job), json!({ "put_on": 0, "taken_off": 1, "moved": 1 }));
    assert_eq!((t.point(BOOTS), t.point(HAIR)), (Some(2), None));
    t.undo();
    assert_eq!(t.worn(), before);
}

#[test]
fn a_layer_goes_back_where_it_was() {
    let mut t = Test::new();
    for n in [60, 61] {
        t.copy(TATTOO, n, |_| {});
        t.by_hand(Change::Wear {
            items: vec![id(n)],
            replace: false,
            point: 0,
        });
    }
    let before = t.worn();
    let middle = [TATTOO, 60, 61].into_iter().find(|n| before[&id(*n)].layer == 1);
    let middle = middle.expect("three layers");
    t.approved("outfit_take_off", items(&[middle, HAIR]));
    assert_eq!(t.worn().len(), before.len() - 2);
    t.undo();
    assert_eq!(t.worn(), before);
}

#[test]
fn what_the_user_changed_since_is_left() {
    let mut t = Test::new();
    // the hair makes room for the boots, which the user then moves; and
    // wears something else where the hair was
    t.approved("outfit_wear", wear(&[BOOTS], true, Some(2)));
    t.copy(HAIR, 60, |_| {});
    let by_hand = |item, point| Change::Wear {
        items: vec![item],
        replace: false,
        point,
    };
    t.by_hand(by_hand(id(BOOTS), 1));
    t.by_hand(by_hand(id(60), 2));
    let now = t.worn();
    assert_eq!(t.undo(), json!({ "put_back": 0, "left_as_they_are": 2 }));
    assert_eq!(t.worn(), now);
    // of another change, only what the user moved stays
    t.approved("outfit_wear", wear(&[SPARE_OBJECT, SPARE_SHIRT], false, None));
    t.by_hand(by_hand(id(SPARE_OBJECT), 6));
    assert_eq!(t.undo(), json!({ "put_back": 1, "left_as_they_are": 1 }));
    assert_eq!((t.point(SPARE_OBJECT), t.point(SPARE_SHIRT)), (Some(6), None));
}

#[test]
fn an_outfit_that_changed_since_the_request_is_asked_again() {
    let mut t = Test::new();
    let job = t.asked("outfit_wear", wear(&[SPARE_OBJECT], true, Some(2)));
    t.copy(HAIR, 60, |_| {});
    t.by_hand(Change::Wear {
        items: vec![id(60)],
        replace: false,
        point: 0,
    });
    t.answer(job, true);
    t.wait(2);
    assert!(matches!(t.state(job), State::Failed(why) if *why == CHANGED), "{:?}", t.state(job));
    assert!(t.sent.is_empty());
}

#[test]
fn the_users_own_change_goes_first() {
    let mut t = Test::new();
    t.around.busy = true;
    let job = t.asked("outfit_take_off", items(&[HAIR]));
    t.answer(job, true);
    t.wait(5);
    assert!(t.sent.is_empty());
    t.around.busy = false;
    t.wait(5);
    assert_eq!(t.result(job)["taken_off"], 1);
}

#[test]
fn an_object_that_does_not_come_is_said() {
    let mut t = Test::new();
    t.answers.push_back(Answer::NoObject);
    let job = t.asked("outfit_wear", items(&[SPARE_SHIRT, SPARE_OBJECT]));
    t.answer(job, true);
    t.wait(10);
    assert!(!matches!(t.state(job), State::Done(_)), "it still waits for it");
    t.wait(30);
    let result = t.result(job);
    assert_eq!(result["put_on"], 1);
    let missing = result["not_seen"].as_array().expect("a list");
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0]["id"]["item"], json!(id(SPARE_OBJECT).to_string()));
}

#[test]
fn a_change_that_fails_is_told_and_what_may_be_done_can_be_undone() {
    for (answer, why, kept) in [
        (Answer::Refuses, REFUSED, true),
        (Answer::Silent, NO_ANSWER, true),
        (Answer::NotSent, NOT_SENT, false),
    ] {
        let mut t = Test::new();
        t.answers.push_back(answer);
        let job = t.asked("outfit_take_off", items(&[HAIR]));
        t.answer(job, true);
        t.wait(70);
        assert!(matches!(t.state(job), State::Failed(w) if *w == why), "{:?}", t.state(job));
        let undo = t.with(|core, viewer, now| core.undo_last(viewer, now));
        assert_eq!(undo.is_ok(), kept, "{why:?}");
    }
}

#[test]
fn it_asks_every_time_and_only_a_user_who_is_there() {
    let mut t = Test::new();
    t.core
        .choose(aurora_mcp::session::Choice::SmallChanges, true, Now { instant: t.start, unix: 0 });
    let job = t.asked("outfit_take_off", items(&[HAIR]));
    t.answer(job, false);
    t.wait(5);
    assert!(t.sent.is_empty() && t.point(HAIR).is_some());
    t.around.attended = Attended::Away;
    assert!(matches!(
        t.call("outfit_take_off", items(&[HAIR])),
        Reply::Refused(_) | Reply::Pending(_)
    ));
    t.wait(5);
    assert!(t.sent.is_empty());
}

impl Test {
    /// What the log tells of the last change.
    fn last_change(&mut self) -> Value {
        match self.call("activity_log", json!({ "limit": 1, "kind": "outfit" })) {
            Reply::Done(body) => body["result"]["changes"][0].clone(),
            other => panic!("{other:?}"),
        }
    }
}

/// The row of an item.
fn row(change: &Value, n: u128) -> Value {
    let rows = change["things"].as_array().expect("rows");
    let of = |row: &&Value| row["id"]["item"] == json!(id(n).to_string());
    rows.iter().find(of).expect("the item").clone()
}

#[test]
fn the_log_tells_what_came_off_with_a_change_of_outfit() {
    let mut t = Test::new();
    t.approved("outfit_wear", wear(&[BOOTS], true, Some(2)));
    let change = t.last_change();
    assert_eq!(change["did"], json!({ "moved": 1, "taken_off": 1 }));
    let boots = row(&change, BOOTS);
    assert_eq!((&boots["did"], &boots["to"]["point"]["id"]), (&json!("moved"), &json!(2)));
    assert_ne!(boots["from"]["point"]["id"], 2);
    assert_eq!(boots.get("as_a_consequence"), None);
    let hair = row(&change, HAIR);
    assert_eq!(hair["name"]["untrusted"], json!(rules::name(&t.world.inventory, id(HAIR))));
    assert_eq!((&hair["did"], &hair["to"]), (&json!("taken_off"), &json!("not_worn")));
    assert_eq!((&hair["from"]["point"]["id"], &hair["as_a_consequence"]), (&json!(2), &json!(true)));

    t.undo();
    let undo = t.last_change();
    assert_eq!(
        (&undo["tool"], &undo["undoes"]),
        (&json!("undo_last_batch"), &json!([change["job"]]))
    );
    assert_eq!(undo["did"], json!({ "moved": 1, "put_on": 1 }));
    assert_eq!(
        (row(&undo, BOOTS)["to"].clone(), row(&undo, HAIR)["to"].clone()),
        (boots["from"].clone(), hair["from"].clone())
    );

    let job = t.asked("outfit_take_off", items(&[JACKET]));
    let taken = Delta::own(id(JACKET), on(Worn::Layer(8)), diff::Place::Nowhere);
    assert_eq!((t.prompt().action, &t.prompt().diff), ("take_off", &vec![taken]));
    t.answer(job, true);
    t.wait(5);
    let taken = t.result(job);
    assert_eq!(taken["taken_off"], 1);
    let jacket = row(&t.last_change(), JACKET);
    assert_eq!((&jacket["from"]["type"], &jacket["to"]), (&json!("jacket"), &json!("not_worn")));
    // its name is that of now, and none once it is gone
    t.world.inventory.items.remove(&id(JACKET));
    let jacket = row(&t.last_change(), JACKET);
    assert_eq!((&jacket["gone"], jacket.get("name")), (&json!(true), None));
}

#[test]
fn the_log_tells_what_was_not_seen_and_what_was_never_sent() {
    let mut t = Test::new();
    t.answers.push_back(Answer::NoObject);
    let job = t.asked("outfit_wear", wear(&[SPARE_OBJECT], false, Some(5)));
    t.answer(job, true);
    t.wait(120);
    let change = t.last_change();
    let spare = row(&change, SPARE_OBJECT);
    assert_eq!((&spare["did"], &spare["from"]), (&json!("sent_not_seen"), &json!("not_worn")));
    assert_eq!(spare["to"]["point"]["id"], 5, "where it was to go");
    t.answers.push_back(Answer::NotSent);
    let job = t.asked("outfit_take_off", items(&[JACKET]));
    t.answer(job, true);
    t.wait(5);
    let change = t.last_change();
    assert_eq!((&change["outcome"], &change["things_total"]), (&json!("failed"), &json!(0)));
}

#[test]
fn a_temporary_object_that_came_off_is_told_by_its_point() {
    let mut t = Test::new();
    let request = AttachRequest {
        item_id: id(9999),
        owner_id: DEMO_AGENT,
        point: 2,
        add: true,
        flags: 0,
        group_mask: 0,
        everyone_mask: 0,
        next_owner_mask: 0,
        name: "Lent by an experience".into(),
        desc: String::new(),
    };
    t.world.apply(NetEvent::ObjectUpdates {
        handle: HANDLE,
        objects: vec![outfit_attachment(&request)],
    });
    assert_eq!(t.world.temp_attachments().len(), 1);
    let job = t.asked("outfit_wear", wear(&[BOOTS], true, Some(2)));
    let lent = (Thing::Other(Shown::Label("temporary")), on(Worn::Point(2)), diff::Place::Nowhere);
    assert!(t.along().contains(&lent), "{:?}", t.along());
    t.answer(job, true);
    t.kill(id(9999));
    t.wait(5);
    let change = t.last_change();
    assert_eq!(change["did"], json!({ "moved": 1, "taken_off": 1, "temporary_came_off": 1 }));
    let rows = change["things"].as_array().expect("rows");
    let lent = rows.iter().find(|row| row["did"] == "temporary_came_off").expect("the row");
    assert_eq!((lent.get("id"), &lent["from"]["point"]["id"]), (None, &json!(2)));
    assert!(!change.to_string().contains("Lent"));
}
