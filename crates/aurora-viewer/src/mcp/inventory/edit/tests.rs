//! Through the core and the real tools, against an inventory that applies
//! each change at once, as the demo's does.

use super::*;
use crate::mcp::{Around, Providers, Viewer, all_providers};
use crate::world::World;
use crate::world::inventory::Folder;
use crate::world::inventory::actions::{FULL, demo_mutate, parent};
use aurora_mcp::approval::{Prompt, Shown};
use aurora_mcp::budget::Limits;
use aurora_mcp::diff::{Delta, Holds, Place, Thing};
use aurora_mcp::job::State;
use aurora_mcp::policy::Attended;
use aurora_mcp::session::Choice;
use aurora_mcp::{Core, Now, Reply};
use aurora_net::inventory::{InvFolder, InvItem};

const ME: Uuid = Uuid::from_u128(0xA);
const ROOT: Uuid = Uuid::from_u128(1);
const LIBRARY: Uuid = Uuid::from_u128(2);
const TRASH: Uuid = Uuid::from_u128(3);
const OUTFIT: Uuid = Uuid::from_u128(4);
const OUTFITS: Uuid = Uuid::from_u128(5);
const INBOX: Uuid = Uuid::from_u128(6);
const LISTINGS: Uuid = Uuid::from_u128(7);
const RLV: Uuid = Uuid::from_u128(8);
const CLOTHING: Uuid = Uuid::from_u128(9);
const HATS: Uuid = Uuid::from_u128(20);
const BOXES: Uuid = Uuid::from_u128(21);
/// In BOXES.
const INNER: Uuid = Uuid::from_u128(22);
const KEPT: [Uuid; 7] = [LIBRARY, TRASH, OUTFIT, OUTFITS, INBOX, LISTINGS, RLV];

fn folder(world: &mut World, id: Uuid, parent: Uuid, name: &str, kind: i32) {
    let info = InvFolder {
        id,
        parent,
        name: name.into(),
        type_default: kind,
        ..InvFolder::default()
    };
    let folder = Folder {
        info,
        children: Vec::new(),
        items: Vec::new(),
        state: FetchState::Fetched,
        library: id == LIBRARY || parent == LIBRARY,
    };
    world.inventory.folders.insert(id, folder);
    if let Some(parent) = world.inventory.folders.get_mut(&parent) {
        parent.children.push(id);
    }
    world.inventory.generation += 1;
}

fn item(world: &mut World, n: u128, parent: Uuid) -> Uuid {
    let id = Uuid::from_u128(n);
    let item = InvItem {
        id,
        parent,
        name: format!("item {n}"),
        asset_type: 6,
        inv_type: 6,
        asset_id: Uuid::from_u128(n + 0x10_0000),
        owner: ME,
        owner_mask: FULL,
        ..InvItem::default()
    };
    world.inventory.items.insert(id, item);
    if let Some(parent) = world.inventory.folders.get_mut(&parent) {
        parent.items.push(id);
    }
    world.inventory.generation += 1;
    id
}

struct Test {
    core: Core,
    providers: Providers,
    world: World,
    around: Around,
    start: Instant,
    milliseconds: u64,
    /// The changes sent.
    sent: Vec<Change>,
    /// How the server answers the next ones; empty: it accepts.
    answers: VecDeque<Answer>,
}

#[derive(Clone, Copy)]
enum Answer {
    Refuses,
    /// "Accepted", yet nothing moves.
    Forgets,
    Silent,
}

impl Test {
    /// Items 100 to 109 at the top, a session accepted, the user present.
    fn new() -> Test {
        let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        world.agent_id = ME;
        world.inventory.owner = ME;
        world.inventory.root = ROOT;
        world.inventory.lib_root = LIBRARY;
        folder(&mut world, ROOT, Uuid::nil(), "My Inventory", 8);
        folder(&mut world, LIBRARY, Uuid::nil(), "Library", 8);
        for (id, name, kind) in [
            (TRASH, "Trash", 14),
            (OUTFIT, "Current Outfit", 46),
            (OUTFITS, "My Outfits", 48),
            (INBOX, "Received Items", 50),
            (LISTINGS, "Marketplace Listings", 53),
            (RLV, "#RLV", -1),
            (CLOTHING, "Clothing", 5),
            (HATS, "Hats", -1),
            (BOXES, "Boxes", -1),
        ] {
            folder(&mut world, id, ROOT, name, kind);
        }
        folder(&mut world, INNER, BOXES, "Inner", -1);
        for n in 100..110 {
            item(&mut world, n, ROOT);
        }
        let start = Instant::now();
        let now = Now { instant: start, unix: 0 };
        let mut core = Core::new(Limits::default(), Default::default(), now);
        let providers = Providers::new(all_providers(), &mut core);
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
        test.with(crate::mcp::tests::connect);
        test
    }

    fn now(&self) -> Now {
        Now {
            instant: self.start + Duration::from_millis(self.milliseconds),
            unix: self.milliseconds / 1000,
        }
    }

    fn with<R>(&mut self, act: impl FnOnce(&mut Core, &mut Viewer<'_>, Now) -> R) -> R {
        let now = self.now();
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
            let AgentCmd::Inventory {
                request, change, token, ..
            } = send
            else {
                panic!("{send:?}")
            };
            assert!(change.things() as u32 <= token.things());
            self.send(request, change);
        }
        result
    }

    /// What `App::send_agent` does, with the demo's server.
    fn send(&mut self, request: Uuid, change: Change) {
        let inv = &mut self.world.inventory;
        let mutation = mutation(inv, &change, &self.around.protected, &HashSet::new()).expect("the rules let it through");
        self.sent.push(change);
        let (accepted, made) = match self.answers.pop_front() {
            None => {
                let reply = demo_mutate(inv, ME, mutation).expect("done");
                (true, reply.created.values().next().copied())
            }
            Some(Answer::Refuses) => (false, None),
            Some(Answer::Forgets) => (true, None),
            Some(Answer::Silent) => return,
        };
        for provider in &mut self.providers.list {
            provider.edited(request, accepted, made);
        }
    }

    fn call(&mut self, tool: &str, args: Value) -> Reply {
        self.milliseconds += 1000;
        self.with(|core, viewer, now| core.call(viewer, 1, 1, tool, args, now))
            .expect("no land needed")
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

    fn answer(&mut self, job: JobId, approved: bool) {
        self.with(|core, viewer, now| core.answer(viewer, job, approved, now));
    }

    /// `seconds` go by.
    fn wait(&mut self, seconds: u64) {
        for _ in 0..seconds * 4 {
            self.milliseconds += 250;
            self.with(|core, viewer, now| core.poll(viewer, now));
        }
    }

    fn state(&self, id: JobId) -> &State {
        self.core.jobs().find(|(job, ..)| *job == id).expect("the job").2
    }

    /// Approved, and run to its end; gives its result.
    fn approved(&mut self, tool: &str, args: Value) -> Value {
        let job = self.asked(tool, args);
        self.answer(job, true);
        self.wait(40);
        self.result(job)
    }

    fn result(&self, job: JobId) -> Value {
        match self.state(job) {
            State::Done(body) => body["result"].clone(),
            other => panic!("{other:?}"),
        }
    }

    fn undo(&mut self) -> JobId {
        self.with(|core, viewer, now| core.undo_last(viewer, now))
            .expect("something to undo")
    }

    fn at(&self, n: u128) -> Uuid {
        parent(&self.world.inventory, Uuid::from_u128(n)).expect("it is there")
    }

    fn left(&self, label: &str) -> Option<Shown> {
        self.prompt()
            .lines
            .iter()
            .find(|line| line.label == label)
            .map(|line| line.value.clone())
    }
}

fn items(ids: impl IntoIterator<Item = u128>, to: Uuid) -> Value {
    things("item", ids.into_iter().map(Uuid::from_u128), to)
}

fn folders(ids: impl IntoIterator<Item = Uuid>, to: Uuid) -> Value {
    things("folder", ids, to)
}

fn things(kind: &str, ids: impl IntoIterator<Item = Uuid>, to: Uuid) -> Value {
    let ids: Vec<String> = ids.into_iter().map(|id| id.to_string()).collect();
    json!({ "kind": kind, "ids": ids, "to": to.to_string() })
}

fn into_new(ids: impl IntoIterator<Item = u128>, parent: Uuid, name: &str) -> Value {
    let mut args = items(ids, ROOT);
    let map = args.as_object_mut().expect("a map");
    map.remove("to");
    map.insert("new_folder_in".into(), json!(parent.to_string()));
    map.insert("new_folder_name".into(), json!(name));
    args
}

#[test]
fn nothing_goes_into_a_folder_kept_for_a_use() {
    let mut t = Test::new();
    for (n, kept) in KEPT.into_iter().enumerate() {
        let under = Uuid::from_u128(0x500 + n as u128);
        folder(&mut t.world, under, kept, "Under", -1);
        for to in [kept, under] {
            assert_eq!(t.refused("inventory_move", items([100], to)), CLOSED, "{to}");
            assert_eq!(t.refused("inventory_move", into_new([100], to, "New")), CLOSED, "{to}");
            let make = json!({ "in": to.to_string(), "name": "New" });
            assert_eq!(t.refused("inventory_create_folder", make), CLOSED, "{to}");
        }
    }
    let nowhere = Uuid::from_u128(0xDEAD);
    assert!(matches!(
        t.refused("inventory_move", items([100], nowhere)),
        Refusal::BadArguments(_)
    ));
    // a folder that hangs from nothing is not in the inventory
    folder(&mut t.world, nowhere, Uuid::from_u128(0xBEEF), "Lost", -1);
    assert_eq!(t.refused("inventory_move", items([100], nowhere)), CLOSED);
    assert!(t.sent.is_empty());
}

#[test]
fn nothing_leaves_a_folder_kept_for_a_use() {
    let mut t = Test::new();
    let mut under = Vec::new();
    for (n, kept) in KEPT.into_iter().enumerate() {
        under.push(0x600 + n as u128);
        item(&mut t.world, 0x600 + n as u128, kept);
        folder(&mut t.world, Uuid::from_u128(0x700 + n as u128), kept, "Under", -1);
    }
    assert_eq!(t.refused("inventory_move", items(under, HATS)), Refusal::NothingToChange);
    let inside = (0..KEPT.len()).map(|n| Uuid::from_u128(0x700 + n as u128));
    // nor the folders themselves, nor one Second Life made, nor a locked one
    t.around.protected.insert(BOXES);
    let all: Vec<Uuid> = inside.chain(KEPT).chain([CLOTHING, BOXES, ROOT]).collect();
    assert_eq!(t.refused("inventory_move", folders(all, HATS)), Refusal::NothingToChange);
    assert!(t.sent.is_empty());
    // what a locked folder holds is ordinary, as in the window
    t.approved("inventory_move", folders([INNER], HATS));
    assert_eq!(parent(&t.world.inventory, INNER), Some(HATS));
}

#[test]
fn the_request_counts_what_moves_and_what_does_not() {
    let mut t = Test::new();
    item(&mut t.world, 0x200, HATS);
    item(&mut t.world, 0x201, TRASH);
    let mut ids: Vec<u128> = (100..105).collect();
    ids.extend([0x200, 0x201, 0x999, HATS.as_u128()]);
    let job = t.asked("inventory_move", items(ids, HATS));
    let prompt = t.prompt();
    assert_eq!((prompt.count, prompt.given), (5, Some(9)));
    assert_eq!(prompt.action, "move_items");
    // what moves, from where to where, and nothing of what stays
    let row = |n| Delta::own(Uuid::from_u128(n), Place::Folder(ROOT), Place::Folder(HATS));
    assert_eq!(prompt.diff, (100..105).map(row).collect::<Vec<_>>());
    for reason in ["left_already_there", "left_protected", "left_unknown", "left_wrong_kind"] {
        assert_eq!(t.left(reason), Some(Shown::Number(1)), "{reason}");
    }
    assert_eq!(t.left("left_inside"), None);
    t.answer(job, false);
    assert_eq!(t.refused("inventory_move", items([0x200], HATS)), Refusal::NothingToChange);
    assert!(t.sent.is_empty());
}

#[test]
fn a_move_into_a_new_folder_says_so_and_the_log_says_the_same_of_each_thing() {
    let mut t = Test::new();
    item(&mut t.world, 0x200, BOXES);
    let job = t.asked("inventory_move", into_new([100, 0x200], HATS, "Tidied"));
    let request = t.prompt().clone();
    let new = Place::NewFolder {
        name: Shown::FromAssistant {
            quoted: "Tidied".into(),
            characters: 6,
        },
        within: Box::new(Place::Folder(HATS)),
    };
    assert_eq!((request.action, request.count), ("move_items", 2));
    assert!(request.diff.iter().all(|delta| delta.to == new));
    let places: Vec<&Place> = request.places.iter().map(|at| &at.place).collect();
    assert_eq!(places, [&Place::Folder(ROOT), &Place::Folder(BOXES), &new]);
    assert_eq!(crate::mcp::place_name(&t.world, &new), "Hats");
    t.answer(job, true);
    t.wait(5);
    let made = t.world.inventory.folders[&HATS].children[0];
    let body = t.call("activity_log", json!({ "limit": 1 })).body();
    let rows = body["result"]["changes"][0]["things"].as_array().expect("rows").clone();
    let moved: Vec<&Value> = rows.iter().filter(|row| row["did"] == "moved").collect();
    assert_eq!(moved.len(), request.diff.len());
    for (row, delta) in moved.into_iter().zip(&request.diff) {
        let (Thing::Own(id), Place::Folder(from)) = (&delta.thing, &delta.from) else {
            panic!("{delta:?}")
        };
        assert_eq!(row["id"]["item"], json!(id.to_string()));
        assert_eq!(row["from"]["id"]["folder"], json!(from.to_string()));
        assert_eq!(row["to"]["id"]["folder"], json!(made.to_string()));
    }
}

#[test]
fn a_folder_takes_along_what_it_holds_and_never_goes_into_itself() {
    let mut t = Test::new();
    for n in 0..30 {
        item(&mut t.world, 0x300 + n, INNER);
    }
    // INNER goes along with BOXES
    let job = t.asked("inventory_move", folders([BOXES, INNER], HATS));
    assert_eq!(t.prompt().count, 1);
    assert_eq!(t.left("left_inside"), Some(Shown::Number(1)));
    let holds = Holds {
        items: 30,
        folders: 1,
        partly: false,
    };
    assert_eq!(t.prompt().diff[0].holds, Some(holds), "at any depth");
    t.answer(job, false);
    assert_eq!(t.refused("inventory_move", folders([BOXES], INNER)), Refusal::NothingToChange);
    // one folder, yet no small change: it counts with all it holds
    t.core.choose(Choice::SmallChanges, true, t.now());
    let job = t.asked("inventory_move", folders([BOXES], HATS));
    assert_eq!(*t.state(job), State::Asking);
    t.answer(job, false);
    // nor when what it holds is not known
    let inv = &mut t.world.inventory;
    inv.folders.get_mut(&INNER).expect("there").items.clear();
    inv.folders.get_mut(&INNER).expect("there").state = FetchState::Unknown;
    let job = t.asked("inventory_move", folders([BOXES], HATS));
    assert_eq!(*t.state(job), State::Asking);
    assert!(t.prompt().diff[0].holds.is_some_and(|holds| holds.partly), "and it says so");
}

#[test]
fn calling_cards_and_landmarks_stay_unless_the_user_shares_them() {
    let mut t = Test::new();
    let card = item(&mut t.world, 0x210, ROOT);
    let mut changed = t.world.inventory.items[&card].clone();
    (changed.asset_type, changed.inv_type) = (3, 3);
    t.world.inventory.items.insert(card, changed);
    assert_eq!(t.refused("inventory_move", items([0x210], HATS)), Refusal::NothingToChange);
    t.core.choose(Choice::FriendsAndPlaces, true, t.now());
    t.approved("inventory_move", items([0x210], HATS));
    assert_eq!(t.at(0x210), HATS);
}

#[test]
fn a_new_name_is_kept_as_it_was_approved_or_refused() {
    let mut t = Test::new();
    let long = "a".repeat(QUOTE + 1);
    for bad in ["", "  ", "#RLV", "a|b", "Été", "tab\there", long.as_str()] {
        let make = json!({ "in": ROOT.to_string(), "name": bad });
        assert!(
            matches!(t.refused("inventory_create_folder", make), Refusal::BadArguments(_)),
            "{bad:?}"
        );
    }
    let twice = json!({ "in": ROOT.to_string(), "name": "hats" });
    assert!(matches!(t.refused("inventory_create_folder", twice), Refusal::Tool(_)));
    // the whole of the longest one is in the request, as the assistant's
    let name = "b".repeat(QUOTE);
    let job = t.asked("inventory_create_folder", json!({ "in": HATS.to_string(), "name": name }));
    let quoted = Shown::FromAssistant {
        quoted: name.clone(),
        characters: QUOTE,
    };
    assert_eq!(t.prompt().action, "create_folder");
    let make = Delta {
        thing: Thing::Other(quoted),
        from: Place::Nowhere,
        to: Place::Folder(HATS),
        along: false,
        holds: None,
    };
    assert_eq!((t.prompt().count, &t.prompt().diff), (1, &vec![make]));
    t.answer(job, true);
    t.wait(3);
    let made = t.world.inventory.folders[&HATS].children[0];
    assert_eq!(t.world.inventory.folders[&made].info.name, name);
}

#[test]
fn both_destinations_or_none_is_refused() {
    let mut t = Test::new();
    let mut both = into_new([100], ROOT, "New");
    both["to"] = json!(HATS.to_string());
    let mut half = into_new([100], ROOT, "New");
    half.as_object_mut().expect("a map").remove("new_folder_name");
    for args in [both, half, json!({ "kind": "item", "ids": [HATS.to_string()] })] {
        assert!(matches!(t.refused("inventory_move", args), Refusal::BadArguments(_)));
    }
}

#[test]
fn a_plan_has_a_thousand_things_at_most() {
    let mut t = Test::new();
    for n in 0..1001 {
        item(&mut t.world, 0x2000 + n, BOXES);
    }
    let found = t
        .call("inventory_search", json!({ "folder": BOXES.to_string(), "limit": 1 }))
        .body();
    let set = |t: &mut Test, args: Value| {
        let mut args = args;
        args["to"] = json!(HATS.to_string());
        t.call("inventory_move", args)
    };
    assert_eq!(
        set(&mut t, json!({ "set": found["set"]["id"] })),
        Reply::Refused(Refusal::TooManyIds)
    );
    t.world.inventory.items.remove(&Uuid::from_u128(0x2000));
    let result = {
        let Reply::Pending(job) = set(&mut t, json!({ "set": found["set"]["id"] })) else {
            panic!("asked")
        };
        assert_eq!((t.prompt().count, t.left("left_unknown")), (1000, Some(Shown::Number(1))));
        t.answer(job, true);
        t.wait(18);
        assert!(matches!(t.state(job), State::Running { .. }), "fifty a second at most");
        t.wait(10);
        t.result(job)
    };
    assert_eq!(result["done"], json!(1000));
    assert_eq!(t.sent.len(), 20);
    assert!(t.sent.iter().all(|change| change.things() == 50));
}

#[test]
fn a_new_folder_is_made_first_and_all_go_back() {
    let mut t = Test::new();
    for n in 0..120 {
        item(&mut t.world, 0x3000 + n, if n % 2 == 0 { ROOT } else { BOXES });
    }
    let result = t.approved("inventory_move", into_new((0..120).map(|n| 0x3000 + n), HATS, "Tidy"));
    assert_eq!((&result["done"], &result["left_as_they_are"]), (&json!(121), &json!(0)));
    let made = t.at(0x3000);
    assert_eq!(result["folder"], json!({ "folder": made.to_string() }));
    assert_eq!(parent(&t.world.inventory, made), Some(HATS));
    assert_eq!(t.sent.iter().map(Change::things).collect::<Vec<_>>(), [1, 50, 50, 20]);
    assert!(!t.world.inventory.undo.busy(), "not in the user's own history");

    assert_eq!(t.core.can_undo().map(|undo| undo.things), Some(121));
    let undo = t.undo();
    t.wait(10);
    assert_eq!(t.result(undo)[0], json!({ "put_back": 121, "left_as_they_are": 0 }));
    assert_eq!((t.at(0x3000), t.at(0x3001)), (ROOT, BOXES));
    assert_eq!(parent(&t.world.inventory, made), Some(TRASH));
    assert_eq!(t.core.can_undo(), None);
}

#[test]
fn an_undo_leaves_what_changed_since() {
    let mut t = Test::new();
    t.approved("inventory_move", into_new(100..105, ROOT, "Tidy"));
    let made = t.at(100);
    // the user moved one, deleted another, put one in the new folder, and
    // one of them back by hand
    let inv = &mut t.world.inventory;
    let hand = |inv: &mut Inventory, id: u128, to| {
        let change = rules::move_selection(inv, &[Uuid::from_u128(id)], to, &HashSet::new(), &HashSet::new());
        demo_mutate(inv, ME, change.expect("allowed")).expect("done");
    };
    hand(inv, 100, HATS);
    hand(inv, 101, TRASH);
    hand(inv, 102, ROOT);
    hand(inv, 109, made);
    let undo = t.undo();
    t.wait(5);
    assert_eq!(t.result(undo)[0], json!({ "put_back": 3, "left_as_they_are": 3 }));
    assert_eq!([100, 101, 102, 103, 104].map(|n| t.at(n)), [HATS, TRASH, ROOT, ROOT, ROOT]);
    assert_eq!(parent(&t.world.inventory, made), Some(ROOT), "no longer empty: kept");
    let records = t.core.take_records();
    let undone = |e: &aurora_mcp::audit::Event| matches!(e, aurora_mcp::audit::Event::Undone { left: 3, .. });
    assert!(records.iter().any(|r| undone(&r.event)));
}

#[test]
fn a_new_folder_the_user_renamed_stays() {
    let mut t = Test::new();
    t.approved("inventory_create_folder", json!({ "in": ROOT.to_string(), "name": "Tidy" }));
    let inv = &mut t.world.inventory;
    let made = *inv.folders[&ROOT]
        .children
        .iter()
        .find(|id| inv.folders[id].info.name == "Tidy")
        .expect("made");
    inv.folders.get_mut(&made).expect("there").info.name = "Mine now".into();
    t.undo();
    t.wait(3);
    assert_eq!(parent(&t.world.inventory, made), Some(ROOT));
}

#[test]
fn a_refusal_of_the_server_stops_the_job_and_what_was_done_can_be_undone() {
    let mut t = Test::new();
    for n in 0..120 {
        item(&mut t.world, 0x3000 + n, ROOT);
    }
    let job = t.asked("inventory_move", items((0..120).map(|n| 0x3000 + n), HATS));
    t.answer(job, true);
    t.wait(1);
    t.answers.push_back(Answer::Refuses);
    t.wait(5);
    assert_eq!(*t.state(job), State::Failed(REFUSED));
    let there = |t: &Test| (0..120).filter(|n| t.at(0x3000 + n) == HATS).count();
    assert_eq!((there(&t), t.sent.len()), (50, 2), "no more was sent");
    let status = t.call("job_status", json!({ "job": job.to_string() })).body();
    assert_eq!((&status["done"], &status["total"]), (&json!(50), &json!(120)));
    t.undo();
    t.wait(5);
    assert_eq!(there(&t), 0);
}

#[test]
fn a_folder_that_was_refused_leaves_nothing_to_undo() {
    let mut t = Test::new();
    for (answer, why) in [(Answer::Refuses, REFUSED), (Answer::Forgets, REFUSED)] {
        t.answers.push_back(answer);
        let job = t.asked("inventory_move", into_new([100], ROOT, "Tidy"));
        t.answer(job, true);
        t.wait(3);
        assert_eq!(*t.state(job), State::Failed(why));
        assert_eq!(t.core.can_undo(), None);
    }
    assert_eq!(t.at(100), ROOT);
}

#[test]
fn accepted_is_not_done_until_the_inventory_says_so() {
    let mut t = Test::new();
    t.answers.push_back(Answer::Forgets);
    let result = t.approved("inventory_move", items(100..103, HATS));
    assert_eq!((&result["done"], &result["left_as_they_are"]), (&json!(0), &json!(3)));
}

#[test]
fn a_server_that_never_answers_ends_the_job() {
    let mut t = Test::new();
    t.answers.push_back(Answer::Silent);
    let job = t.asked("inventory_move", items([100], HATS));
    t.answer(job, true);
    t.wait(59);
    assert!(matches!(t.state(job), State::Running { .. }));
    t.wait(3);
    assert_eq!(*t.state(job), State::Failed(NO_ANSWER));
    // and does not hold the next one
    t.approved("inventory_move", items([101], HATS));
    assert_eq!(t.at(101), HATS);
}

#[test]
fn the_users_own_change_goes_first() {
    let mut t = Test::new();
    let job = t.asked("inventory_move", items([100, 101], HATS));
    t.answer(job, true);
    t.around.busy = true;
    t.wait(5);
    assert!(t.sent.is_empty());
    // meanwhile the user moved one of them, and locked nothing
    let inv = &mut t.world.inventory;
    let change = rules::move_selection(inv, &[Uuid::from_u128(100)], BOXES, &HashSet::new(), &HashSet::new());
    demo_mutate(inv, ME, change.expect("allowed")).expect("done");
    t.around.busy = false;
    t.wait(5);
    let result = t.result(job);
    assert_eq!((&result["done"], &result["left_as_they_are"]), (&json!(1), &json!(1)));
    assert_eq!(t.at(100), BOXES);
}

#[test]
fn small_moves_run_up_to_the_cap_and_one_undo_takes_all_back() {
    let mut t = Test::new();
    for n in 0..40 {
        item(&mut t.world, 0x3000 + n, ROOT);
    }
    t.core.choose(Choice::SmallChanges, true, t.now());
    for round in 0..5 {
        let job = t.asked("inventory_move", items((0..5).map(|n| 0x3000 + round * 5 + n), HATS));
        t.wait(3);
        assert_eq!(t.result(job)["done"], json!(5));
    }
    let job = t.asked("inventory_move", items([0x3000 + 30], HATS));
    assert_eq!(*t.state(job), State::Asking, "the 26th");
    t.answer(job, false);
    assert_eq!(t.core.can_undo().map(|undo| undo.things), Some(25));
    t.undo();
    t.wait(20);
    assert!((0..40).all(|n| t.at(0x3000 + n) == ROOT));
    assert_eq!(t.core.can_undo(), None);
}

/// A folder, a plan and a move into a new folder that nobody was asked about:
/// each folder and each thing costs one, and one undo takes all of it back.
#[test]
fn folders_and_plans_run_unasked_and_go_back_as_approved_ones_do() {
    let mut t = Test::new();
    for n in 0..20 {
        item(&mut t.world, 0x3000 + n, ROOT);
    }
    let before = t.arrangement();
    let (root, hats) = (ROOT.to_string(), HATS.to_string());
    t.core.choose(Choice::SmallChanges, true, t.now());

    let job = t.asked("inventory_create_folder", json!({ "in": root, "name": "Tidy" }));
    t.wait(3);
    let tidy: Uuid = t.result(job)["folder"]["folder"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .expect("the folder made");
    assert_eq!(t.core.small_changes_left(), 24);
    let change = t.last_change();
    assert_eq!(
        (&change["started_by"], &change["did"]),
        (&json!("unasked"), &json!({ "folder_made": 1 }))
    );
    assert_eq!(change["things"][0]["folder"], told_folder(tidy, "Tidy"), "its name is in the log");

    // two folders and three things
    let plan = plan_of(
        [("w", "Work", &tidy.to_string()), ("d", "Done", "w")],
        vec![go_items([0x3000, 0x3001], "d"), go_items([0x3002], &hats)],
    );
    let job = t.asked("inventory_organize", plan);
    t.wait(5);
    let made = Test::made(&t.result(job));
    assert_eq!((t.at(0x3000), t.at(0x3002)), (made[1], HATS));
    assert_eq!(t.core.small_changes_left(), 19);
    let did = json!({ "folder_made": 2, "moved": 3 });
    assert_eq!((&t.last_change()["started_by"], &t.last_change()["did"]), (&json!("unasked"), &did));

    // a new folder and four things
    let job = t.asked("inventory_move", into_new((3..7).map(|n| 0x3000 + n), tidy, "Old"));
    t.wait(5);
    assert_eq!(t.result(job)["done"], json!(5));
    assert_eq!(t.core.small_changes_left(), 14);

    // fifteen are one too many, folder included; and nothing of it is done
    let sent = t.sent.len();
    let plan = plan_of([("m", "More", &root)], vec![go_items((6..20).map(|n| 0x3000 + n), "m")]);
    let job = t.asked("inventory_organize", plan);
    assert_eq!(*t.state(job), State::Asking);
    assert_eq!((t.prompt().count, t.prompt().cost), (14, 15));
    t.answer(job, false);
    assert_eq!((t.sent.len(), t.core.small_changes_left()), (sent, 14));

    assert_eq!(t.core.can_undo().map(|undo| undo.things), Some(11), "all of them");
    t.undo();
    t.wait(20);
    let after = t.arrangement();
    assert!(before.iter().all(|(id, at)| after[id] == *at));
    let made: Vec<_> = after.iter().filter(|(id, _)| !before.contains_key(id)).collect();
    assert_eq!(made.len(), 4);
    assert!(made.iter().all(|(_, at)| **at == Some(TRASH)), "{made:?}");
    assert_eq!(t.core.can_undo(), None);
}

/// The tags take from the same count, and the same undo puts all back.
#[test]
fn moves_and_tags_share_the_count_and_the_undo() {
    let mut t = Test::new();
    t.core.choose(Choice::SmallChanges, true, t.now());
    let job = t.asked("inventory_move", items(100..110, HATS));
    t.wait(5);
    assert_eq!(t.result(job)["done"], json!(10));
    let ids: Vec<String> = (100..110).map(|n| Uuid::from_u128(n).to_string()).collect();
    let job = t.asked("tags_assign", json!({ "changes": [{ "tags": ["worn.hat"], "ids": ids }] }));
    t.wait(1);
    assert_eq!(t.result(job)["done"], json!(10));
    assert_eq!(t.core.small_changes_left(), 3, "ten moves, two tags made and ten put on");
    // four are too many, for either
    let job = t.asked("tags_create", json!({ "tags": ["a", "b", "c", "d"] }));
    assert_eq!(*t.state(job), State::Asking);
    t.answer(job, false);
    let job = t.asked("inventory_move", items(100..104, BOXES));
    assert_eq!(*t.state(job), State::Asking);
    t.answer(job, false);
    let rename = json!({ "renames": [{ "tag": "worn", "to": "clothes" }] });
    let job = t.asked("tags_rename", rename);
    t.wait(1);
    assert!(matches!(t.state(job), State::Done(_)));
    assert_eq!(t.core.small_changes_left(), 1);
    t.undo();
    t.wait(20);
    assert!((100..110).all(|n| t.at(n) == ROOT));
    assert!(t.world.inventory.tags.roots().is_empty());
    assert_eq!(t.core.can_undo(), None);
}

/// The assistant's own undo is asked, and does the same.
#[test]
fn an_unasked_folder_goes_back_by_undo_last_batch_too() {
    let mut t = Test::new();
    t.core.choose(Choice::SmallChanges, true, t.now());
    let job = t.asked("inventory_create_folder", json!({ "in": HATS.to_string(), "name": "Tidy" }));
    t.wait(3);
    assert!(matches!(t.state(job), State::Done(_)));
    let made = t.world.inventory.folders[&HATS].children[0];
    let undo = t.asked("undo_last_batch", json!({}));
    assert_eq!(*t.state(undo), State::Asking);
    t.answer(undo, true);
    t.wait(3);
    assert_eq!(parent(&t.world.inventory, made), Some(TRASH));
}

#[test]
fn nothing_is_sent_while_the_user_is_away() {
    let mut t = Test::new();
    t.core.choose(Choice::SmallChanges, true, t.now());
    for attended in [Attended::Away, Attended::Unknown] {
        t.around.attended = attended;
        assert_eq!(t.refused("inventory_move", items([100], HATS)), Refusal::Away);
    }
    t.around.attended = Attended::Present;
    let job = t.asked("inventory_move", items(100..110, HATS));
    t.around.attended = Attended::Away;
    t.wait(5);
    assert!(matches!(t.state(job), State::Running { paused: Some(_), .. }));
    assert!(t.sent.is_empty());
    t.around.attended = Attended::Present;
    t.wait(3);
    assert_eq!(t.result(job)["done"], json!(10));
}

/// The rules are read again when the change is sent, whatever the plan said.
#[test]
fn a_change_is_judged_again_when_it_is_sent() {
    let mut t = Test::new();
    let none = HashSet::new();
    let inv = &mut t.world.inventory;
    let one = Uuid::from_u128(100);
    let refused = |inv: &Inventory, change: Change, locked: &HashSet<Uuid>| mutation(inv, &change, locked, &none).is_err();
    for kept in KEPT {
        assert!(refused(inv, Change::Move(vec![(one, kept)]), &none), "{kept}");
        let name = "New".to_owned();
        assert!(refused(inv, Change::CreateFolder { parent: kept, name }, &none), "{kept}");
        assert!(refused(inv, Change::TrashFolder(kept), &none), "{kept}");
    }
    assert!(refused(inv, Change::Move(vec![(HATS, BOXES)]), &HashSet::from([HATS])), "locked");
    assert!(refused(inv, Change::TrashFolder(BOXES), &none), "not empty");
    assert!(refused(inv, Change::TrashFolder(one), &none), "no folder");
    assert!(refused(inv, Change::TrashFolder(CLOTHING), &none), "Second Life's own");
    // several destinations, one change that only moves
    let whole = mutation(inv, &Change::Move(vec![(one, HATS), (INNER, ROOT)]), &none, &none).expect("allowed");
    assert!(whole.move_only() && whole.operations.len() == 2);
}

#[test]
fn a_path_keeps_its_end() {
    let mut t = Test::new();
    let mut at = HATS;
    for n in 0..5 {
        let id = Uuid::from_u128(0x800 + n);
        folder(&mut t.world, id, at, &format!("A rather long name of a folder {n}"), -1);
        at = id;
    }
    let long = path(&t.world.inventory, at);
    assert!(long.starts_with("… / ") && long.ends_with("a folder 4"), "{long}");
    assert!(long.chars().count() <= 80, "{long}");
    assert_eq!(path(&t.world.inventory, INNER), "Boxes / Inner");
    assert_eq!(path(&t.world.inventory, ROOT), "My Inventory");
}

impl Test {
    /// What the log tells of the last change.
    fn last_change(&mut self) -> Value {
        match self.call("activity_log", json!({ "limit": 1 })) {
            Reply::Done(body) => body["result"]["changes"][0].clone(),
            other => panic!("{other:?}"),
        }
    }
}

/// A folder as the log tells it now.
fn told_folder(id: Uuid, name: &str) -> Value {
    json!({ "id": { "folder": id.to_string() }, "name": { "untrusted": name } })
}

#[test]
fn the_log_tells_where_each_thing_went_and_the_undo_of_it() {
    let mut t = Test::new();
    item(&mut t.world, 200, HATS);
    t.approved("inventory_move", into_new([100, 200], BOXES, "New"));
    let made = t.at(100);
    let change = t.last_change();
    assert_eq!((&change["kind"], &change["outcome"]), (&json!("inventory"), &json!("done")));
    assert_eq!(change["did"], json!({ "folder_made": 1, "moved": 2 }));
    let new = told_folder(made, "New");
    assert_eq!(
        change["things"],
        json!([
            { "did": "folder_made", "folder": new, "to": told_folder(BOXES, "Boxes") },
            { "did": "moved", "id": { "item": Uuid::from_u128(100).to_string() }, "name": { "untrusted": "item 100" },
              "from": told_folder(ROOT, "My Inventory"), "to": new },
            { "did": "moved", "id": { "item": Uuid::from_u128(200).to_string() }, "name": { "untrusted": "item 200" },
              "from": told_folder(HATS, "Hats"), "to": new },
        ])
    );
    // the user moves one since: the undo leaves it, and the log says so
    let by_hand = Change::Move(vec![(Uuid::from_u128(200), BOXES)]);
    let mutation = mutation(&t.world.inventory, &by_hand, &HashSet::new(), &HashSet::new()).expect("allowed");
    demo_mutate(&mut t.world.inventory, ME, mutation).expect("done");
    t.undo();
    t.wait(10);
    let undo = t.last_change();
    assert_eq!(undo["started_by"], "user_undo_button");
    assert_eq!(undo["did"], json!({ "moved": 1, "left": 1, "folder_trashed": 1 }));
    let trashed = undo["things"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["did"] == "folder_trashed");
    assert_eq!(trashed.expect("the folder")["in_trash"], true);
    let Reply::Done(body) = t.call("activity_log", json!({ "job": change["job"] })) else {
        panic!("no answer")
    };
    let told = &body["result"]["change"];
    assert_eq!((&told["outcome"], &told["left_as_they_are"]), (&json!("partly_undone"), &json!(1)));
    assert_eq!(told["undone_by"], undo["job"]);
}

#[test]
fn what_the_log_keeps_has_no_name() {
    let mut t = Test::new();
    t.approved("inventory_move", into_new([100], BOXES, "Secret plans"));
    let kept = t.core.take_changes();
    let line = kept.first().expect("a change").to_json().to_string();
    for name in ["Secret", "item 100", "Boxes", "My Inventory"] {
        assert!(!line.contains(name), "{name}: {line}");
    }
}

#[test]
fn a_thing_that_is_gone_is_told_by_its_id() {
    let mut t = Test::new();
    t.approved("inventory_move", items([100], HATS));
    t.world.inventory.remove(&[Uuid::from_u128(100), HATS]);
    let row = t.last_change()["things"][0].clone();
    let gone = |kind: &str, id: Uuid| json!({ "id": { kind: id.to_string() }, "gone": true });
    assert_eq!(row["to"], gone("folder", HATS));
    assert_eq!((&row["gone"], row.get("name")), (&json!(true), None));
    assert_eq!(row["id"], json!({ "item": Uuid::from_u128(100).to_string() }));
    // while the inventory loads, nobody knows
    t.world.inventory.folders.get_mut(&BOXES).expect("a folder").state = FetchState::Fetching;
    let row = t.last_change()["things"][0].clone();
    assert_eq!((&row["not_loaded"], row.get("gone")), (&json!(true), None));
}

#[test]
fn a_landmark_shared_then_is_not_told_now() {
    let mut t = Test::new();
    let landmark = item(&mut t.world, 300, ROOT);
    t.world.inventory.items.get_mut(&landmark).expect("it").asset_type = 3;
    t.core.choose(Choice::FriendsAndPlaces, true, t.now());
    t.approved("inventory_move", items([100, 300], HATS));
    assert!(t.last_change().to_string().contains("item 300"));
    t.core.choose(Choice::FriendsAndPlaces, false, t.now());
    // nor once it is gone, when nothing else says what it was
    for _ in 0..2 {
        let change = t.last_change();
        let text = change.to_string();
        assert!(!text.contains("item 300") && !text.contains(&landmark.to_string()), "{text}");
        assert_eq!(change["friends_and_places_left_out"], 1);
        assert_eq!(change["things"].as_array().map(Vec::len), Some(1));
        t.world.inventory.remove(&[landmark]);
    }
}

#[test]
fn a_change_the_server_did_not_do_is_told_as_sent() {
    let mut t = Test::new();
    t.answers.push_back(Answer::Refuses);
    let job = t.asked("inventory_move", items([100], HATS));
    t.answer(job, true);
    t.wait(10);
    let change = t.last_change();
    assert_eq!(
        (&change["outcome"], &change["did"]),
        (&json!("failed"), &json!({ "sent_not_seen": 1 }))
    );
    // and one that was never sent has no thing
    let job = t.asked("inventory_move", items([100], HATS));
    t.answer(job, false);
    let change = t.last_change();
    assert_eq!((&change["outcome"], &change["things_total"]), (&json!("declined"), &json!(0)));
}

#[test]
fn a_row_of_another_version_is_passed_over() {
    let t = Test::new();
    let told = describe(&t.world.inventory, &[json!({ "did": "renamed", "id": "x" }), json!(3)], true);
    assert_eq!(told, [Described::Unreadable, Described::Unreadable]);
}

/// A plan for `inventory_organize`: each new folder is its key, its name and
/// where it is made.
fn plan_of<const N: usize>(new: [(&str, &str, &str); N], moves: Vec<Value>) -> Value {
    let new = new.map(|(key, name, within)| json!({ "key": key, "name": name, "in": within }));
    json!({ "new_folders": new.to_vec(), "moves": moves })
}

/// Things that go to a folder that is there, or to a new one by its key.
fn go(kind: &str, ids: impl IntoIterator<Item = Uuid>, to: &str) -> Value {
    let mut entry = things(kind, ids, ROOT);
    entry["to"] = json!(to);
    entry
}

fn go_items(ids: impl IntoIterator<Item = u128>, to: &str) -> Value {
    go("item", ids.into_iter().map(Uuid::from_u128), to)
}

impl Test {
    fn name(&self, id: Uuid) -> &str {
        &self.world.inventory.folders[&id].info.name
    }

    /// Where everything is.
    fn arrangement(&self) -> std::collections::BTreeMap<Uuid, Option<Uuid>> {
        let inv = &self.world.inventory;
        inv.folders
            .keys()
            .chain(inv.items.keys())
            .map(|id| (*id, parent(inv, *id)))
            .collect()
    }

    /// The new folders of a result.
    fn made(result: &Value) -> Vec<Uuid> {
        let ids = result["new_folders"].as_array().into_iter().flatten();
        ids.map(|id| id["folder"].as_str().and_then(|id| id.parse().ok()).expect("an id"))
            .collect()
    }
}

#[test]
fn a_whole_plan_is_one_request_one_job_and_one_undo() {
    let mut t = Test::new();
    item(&mut t.world, 0x200, INNER);
    let before = t.arrangement();
    let (root, hats) = (ROOT.to_string(), HATS.to_string());
    // (the inner folders first: the order of the call does not matter)
    let args = plan_of(
        [("b", "2024", "top"), ("a", "2023", "top"), ("top", "Backlog", &root)],
        vec![go("folder", [BOXES], "a"), go_items([100, 101], "b"), go_items([102], &hats)],
    );
    let job = t.asked("inventory_organize", args);
    assert!(t.sent.is_empty());
    let request = t.prompt();
    assert_eq!((request.action, request.count, request.given), ("organize", 4, Some(4)));
    let new = |name: &str, within: Place| Place::NewFolder {
        name: Shown::FromAssistant {
            quoted: name.into(),
            characters: name.len(),
        },
        within: Box::new(within),
    };
    let top = new("Backlog", Place::Folder(ROOT));
    let (older, newer) = (new("2023", top.clone()), new("2024", top.clone()));
    // the tree, whole, then what is there already
    let places: Vec<(&Place, usize)> = request.places.iter().map(|at| (&at.place, at.arrives.len())).collect();
    let there = Place::Folder(HATS);
    let expected = [(&Place::Folder(ROOT), 0), (&top, 0), (&newer, 2), (&older, 1), (&there, 1)];
    assert_eq!(places, expected);
    let holds = request.diff[0].holds.expect("a folder");
    assert_eq!((holds.items, holds.folders, holds.partly), (1, 1, false));
    assert!(request.diff[1..].iter().all(|delta| delta.holds.is_none()));
    assert_eq!(crate::mcp::place_name(&t.world, &older), "My Inventory");

    t.answer(job, true);
    t.wait(10);
    let result = t.result(job);
    assert_eq!((&result["done"], &result["left_as_they_are"]), (&json!(7), &json!(0)));
    let made = Test::made(&result);
    assert_eq!(made.iter().map(|id| t.name(*id)).collect::<Vec<_>>(), ["2024", "2023", "Backlog"]);
    let inv = &t.world.inventory;
    assert_eq!(
        made.iter().map(|id| parent(inv, *id)).collect::<Vec<_>>(),
        [Some(made[2]), Some(made[2]), Some(ROOT)]
    );
    assert_eq!((parent(inv, BOXES), t.at(100), t.at(102)), (Some(made[1]), made[0], HATS));
    // the folders first, the outer one before the others, then all the moves
    let order: Vec<&str> = t.sent[..3]
        .iter()
        .map(|change| match change {
            Change::CreateFolder { name, .. } => name.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(order, ["Backlog", "2024", "2023"]);
    assert_eq!(t.sent[3..].iter().map(Change::things).collect::<Vec<_>>(), [4]);

    // the log tells each thing, by the folder it is really in
    let change = t.last_change();
    assert_eq!(change["did"], json!({ "folder_made": 3, "moved": 4 }));
    let rows = change["things"].as_array().expect("rows");
    let told = |id: Uuid, name: &str, to: Uuid, at: &str| json!({ "did": "folder_made", "folder": told_folder(id, name), "to": told_folder(to, at) });
    assert_eq!(rows[0], told(made[2], "Backlog", ROOT, "My Inventory"));
    assert_eq!(rows[2], told(made[1], "2023", made[2], "Backlog"));
    assert_eq!(rows[3]["to"], told_folder(made[1], "2023"));
    assert_eq!(rows[4]["to"], told_folder(made[0], "2024"));

    assert_eq!(t.core.can_undo().map(|undo| undo.things), Some(7));
    let undo = t.undo();
    t.wait(10);
    assert_eq!(t.result(undo)[0], json!({ "put_back": 7, "left_as_they_are": 0 }));
    let mut after = t.arrangement();
    let trashed: Vec<_> = made.iter().map(|id| after.remove(id).flatten()).collect();
    assert_eq!(trashed, [Some(TRASH); 3]);
    assert_eq!(after, before);
    assert_eq!(t.last_change()["did"], json!({ "moved": 4, "folder_trashed": 3 }));
    assert_eq!(t.core.can_undo(), None);
}

#[test]
fn a_plan_that_contradicts_itself_is_refused_with_the_reason() {
    use plan::{ENTRY, ITSELF, KEY, MAX_FOLDERS, NOWHERE, RING, SAME_NAME, TANGLED, TOO_MANY_FOLDERS, TWICE};
    let mut t = Test::new();
    folder(&mut t.world, Uuid::from_u128(0x400), ROOT, "Shelf", -1);
    let shelf = Uuid::from_u128(0x400);
    let id = |id: Uuid| id.to_string();
    let (root, hats, boxes, inner, on_shelf) = (id(ROOT), id(HATS), id(BOXES), id(INNER), id(shelf));
    let gone = id(Uuid::from_u128(0xDEAD));
    let both = |a: Uuid, to: &str, b: Uuid, other: &str| plan_of([], vec![go("folder", [a], to), go("folder", [b], other)]);
    for (args, why) in [
        // the same thing twice, whatever the destinations
        (plan_of([], vec![go_items([100, 101], &hats), go_items([101], &boxes)]), TWICE),
        (plan_of([], vec![go_items([100], &hats), go_items([100], &hats)]), TWICE),
        // into itself, into one it holds, and by way of a new folder
        (plan_of([], vec![go("folder", [BOXES], &boxes)]), ITSELF),
        (plan_of([], vec![go("folder", [BOXES], &inner)]), ITSELF),
        (plan_of([("n", "New", &inner)], vec![go("folder", [BOXES], "n")]), ITSELF),
        // into each other; and only possible in one order
        (both(HATS, &boxes, BOXES, &hats), TANGLED),
        (both(HATS, &inner, BOXES, &hats), TANGLED),
        (both(INNER, &root, BOXES, &inner), ITSELF),
        (
            plan_of(
                [("n", "New", &hats)],
                vec![go("folder", [shelf], "n"), go("folder", [HATS], &on_shelf)],
            ),
            TANGLED,
        ),
        // folders in one that does not exist, or in each other
        (plan_of([("a", "One", "z")], vec![]), NOWHERE),
        (
            plan_of([("a", "One", &gone)], vec![]),
            Refusal::BadArguments("There is no such folder."),
        ),
        (plan_of([("a", "One", "a")], vec![]), RING),
        (plan_of([("c", "Three", &root), ("a", "One", "b"), ("b", "Two", "a")], vec![]), RING),
        (plan_of([], vec![go_items([100], "nowhere")]), NOWHERE),
        // names and keys
        (plan_of([("a", "One", &root), ("b", "one", &root)], vec![]), SAME_NAME),
        (plan_of([("a", "One", &root), ("a", "Two", &root)], vec![]), KEY),
        (plan_of([(&hats, "One", &root)], vec![]), KEY),
        (plan_of([("", "One", &root)], vec![]), KEY),
        (json!({ "new_folders": [{ "key": "a", "name": "One" }] }), ENTRY),
        (
            json!({ "new_folders": [{ "key": "a", "name": "One", "in": root, "color": 1 }] }),
            ENTRY,
        ),
        (json!({ "new_folders": ["One"] }), ENTRY),
        // kept for a use
        (plan_of([("a", "One", &id(OUTFITS))], vec![]), CLOSED),
        (plan_of([], vec![go_items([100], &id(LISTINGS))]), CLOSED),
    ] {
        assert_eq!(t.refused("inventory_organize", args.clone()), why, "{args}");
    }
    let many: Vec<Value> = (0..=MAX_FOLDERS)
        .map(|n| json!({ "key": format!("k{n}"), "name": format!("Folder {n}"), "in": root }))
        .collect();
    assert_eq!(t.refused("inventory_organize", json!({ "new_folders": many })), TOO_MANY_FOLDERS);
    for args in [
        json!({}),
        json!({ "new_folders": [], "moves": [] }),
        plan_of([("a", "#RLV", &root)], vec![]),
        plan_of([("a", &"a".repeat(QUOTE + 1), &root)], vec![]),
    ] {
        assert!(matches!(t.refused("inventory_organize", args), Refusal::BadArguments(_)));
    }
    // a name that is there already, whatever its case
    let again = plan_of([("a", "hats", &root)], vec![]);
    assert!(matches!(t.refused("inventory_organize", again), Refusal::Tool(_)));
    // the same name in two folders is two folders
    let same = plan_of([("a", "Old", &hats), ("b", "Old", &boxes)], vec![]);
    let result = t.approved("inventory_organize", same);
    assert_eq!(Test::made(&result).len(), 2);
}

#[test]
fn a_plan_follows_the_rules_of_a_move() {
    let mut t = Test::new();
    t.around.protected.insert(CLOTHING);
    item(&mut t.world, 0x200, HATS);
    item(&mut t.world, 0x201, OUTFIT);
    let card = item(&mut t.world, 0x202, ROOT);
    t.world.inventory.items.get_mut(&card).expect("it").asset_type = 2;
    let (root, hats) = (ROOT.to_string(), HATS.to_string());
    let args = plan_of(
        [("n", "New", &root)],
        vec![
            go_items([100, 0x201, 0x202, 0x999, HATS.as_u128()], "n"),
            go("folder", KEPT.into_iter().chain([CLOTHING, ROOT]), "n"),
            go_items([0x200], &hats),
        ],
    );
    let job = t.asked("inventory_organize", args);
    assert_eq!((t.prompt().count, t.prompt().given), (1, Some(15)));
    for (reason, count) in [
        ("left_already_there", 1),
        ("left_protected", 11),
        ("left_unknown", 1),
        ("left_wrong_kind", 1),
    ] {
        assert_eq!(t.left(reason), Some(Shown::Number(count)), "{reason}");
    }
    t.answer(job, true);
    t.wait(5);
    let new = Test::made(&t.result(job))[0];
    assert_eq!((t.at(100), t.at(0x201), t.at(0x202), t.at(0x200)), (new, OUTFIT, ROOT, HATS));
    // nothing that may move: refused, the folder is not made either
    let nothing = plan_of([("m", "More", &root)], vec![go_items([0x201], "m")]);
    assert_eq!(t.refused("inventory_organize", nothing), Refusal::NothingToChange);
    // a small one runs, as any small move
    t.core.choose(Choice::SmallChanges, true, t.now());
    let small = plan_of([], vec![go_items([101], &hats), go_items([102], &BOXES.to_string())]);
    let job = t.asked("inventory_organize", small);
    t.wait(3);
    assert_eq!(t.result(job)["done"], json!(2));
    t.around.attended = Attended::Away;
    let away = plan_of([], vec![go_items([103], &hats)]);
    assert_eq!(t.refused("inventory_organize", away), Refusal::Away);
}

#[test]
fn what_leaves_a_folder_that_moves_does_not_count_as_coming_along() {
    let mut t = Test::new();
    for n in 0..4 {
        item(&mut t.world, 0x300 + n, INNER);
    }
    let (root, hats) = (ROOT.to_string(), HATS.to_string());
    // BOXES goes, INNER with it; one thing of INNER goes elsewhere, one is
    // sent where it goes anyway
    let args = plan_of(
        [("n", "New", &root)],
        vec![go("folder", [BOXES], "n"), go_items([0x300], &hats), go_items([0x301], "n")],
    );
    let job = t.asked("inventory_organize", args);
    assert_eq!((t.prompt().count, t.left("left_inside")), (2, Some(Shown::Number(1))));
    let holds = t.prompt().diff[0].holds.expect("a folder");
    assert_eq!((holds.items, holds.folders), (3, 1));
    t.answer(job, true);
    t.wait(5);
    assert_eq!((t.at(0x300), t.at(0x301)), (HATS, INNER));
    t.undo();
    t.wait(5);
    assert_eq!((t.at(0x300), parent(&t.world.inventory, BOXES)), (INNER, Some(ROOT)));
}

#[test]
fn folders_alone_can_be_a_plan() {
    let mut t = Test::new();
    let root = ROOT.to_string();
    let args = plan_of([("a", "Work", &root), ("b", "Done", "a"), ("c", "Older", "b")], vec![]);
    let job = t.asked("inventory_organize", args);
    assert_eq!((t.prompt().count, t.prompt().places.len(), t.prompt().given), (3, 3, None));
    t.answer(job, true);
    t.wait(8);
    let made = Test::made(&t.result(job));
    assert_eq!(parent(&t.world.inventory, made[2]), Some(made[1]));
    // the user puts something in the inner one: it stays, and so do those
    // that hold it
    let change = rules::move_selection(
        &t.world.inventory,
        &[Uuid::from_u128(100)],
        made[2],
        &HashSet::new(),
        &HashSet::new(),
    );
    demo_mutate(&mut t.world.inventory, ME, change.expect("allowed")).expect("done");
    let undo = t.undo();
    t.wait(8);
    assert_eq!(t.result(undo)[0], json!({ "put_back": 0, "left_as_they_are": 3 }));
    assert_eq!(parent(&t.world.inventory, made[0]), Some(ROOT));
}

#[test]
fn a_plan_stopped_midway_goes_back_whole() {
    // refused at each step in turn: the folders, then each group of moves
    for (accepted, done) in [(0, 0), (1, 1), (2, 2), (3, 53)] {
        let mut t = Test::new();
        for n in 0..90 {
            item(&mut t.world, 0x3000 + n, if n % 3 == 0 { BOXES } else { ROOT });
        }
        let before = t.arrangement();
        let root = ROOT.to_string();
        let args = plan_of(
            [("a", "Work", &root), ("b", "Done", "a"), ("c", "Older", "a")],
            vec![
                go_items((0..45).map(|n| 0x3000 + n), "b"),
                go_items((45..90).map(|n| 0x3000 + n), "c"),
            ],
        );
        let job = t.asked("inventory_organize", args);
        t.answer(job, true);
        for _ in 0..200 {
            if t.sent.len() == accepted + usize::from(accepted == 3) {
                break;
            }
            t.milliseconds += 50;
            t.with(|core, viewer, now| core.poll(viewer, now));
        }
        t.answers.push_back(Answer::Refuses);
        t.wait(6);
        assert_eq!(*t.state(job), State::Failed(REFUSED), "{accepted}");
        assert_eq!(
            t.core.can_undo().map(|undo| undo.things),
            (done > 0).then_some(if accepted == 3 { 93 } else { done }),
            "{accepted}"
        );
        if done == 0 {
            assert_eq!(t.arrangement(), before);
            continue;
        }
        t.undo();
        t.wait(12);
        let after = t.arrangement();
        assert!(before.iter().all(|(id, at)| after[id] == *at), "{accepted}");
        let made = after.iter().filter(|(id, _)| !before.contains_key(id));
        assert!(made.map(|(_, at)| *at).all(|at| at == Some(TRASH)), "{accepted}");
    }
}

#[test]
fn a_plan_moves_a_thousand_things_and_takes_the_set_of_a_search() {
    let mut t = Test::new();
    for n in 0..1001 {
        item(&mut t.world, 0x2000 + n, if n < 500 { BOXES } else { INNER });
    }
    let set = |t: &mut Test, folder: Uuid| {
        let found = t
            .call("inventory_search", json!({ "folder": folder.to_string(), "limit": 1 }))
            .body();
        found["set"]["id"].clone()
    };
    let (all, inner) = (set(&mut t, BOXES), set(&mut t, INNER));
    let root = ROOT.to_string();
    let new = [("a", "Most", root.as_str()), ("b", "Rest", root.as_str())];
    let args = plan_of(new, vec![json!({ "set": all, "to": "a" })]);
    assert_eq!(t.refused("inventory_organize", args), Refusal::TooManyIds);
    let rest = go_items((0..499).map(|n| 0x2000 + n), "b");
    let args = plan_of(new, vec![json!({ "set": inner, "to": "a" }), rest]);
    let job = t.asked("inventory_organize", args);
    assert_eq!(t.prompt().count, 1000);
    assert!(
        t.prompt()
            .query
            .iter()
            .any(|outline| outline.line.label == "search_found" && outline.line.value == Shown::Number(501))
    );
    t.answer(job, true);
    t.wait(40);
    let result = t.result(job);
    assert_eq!(result["done"], json!(1002));
    let made = Test::made(&result);
    assert_eq!((t.at(0x2000), t.at(0x2000 + 499), t.at(0x2000 + 1000)), (made[1], BOXES, made[0]));
    assert!(t.sent.iter().all(|change| change.things() <= 50));
}
