//! Through the core and the real tools, against an inventory that applies
//! each change at once, as the demo's does.

use super::*;
use crate::mcp::{Around, Providers, Viewer, all_providers};
use crate::world::World;
use crate::world::inventory::Folder;
use crate::world::inventory::actions::{FULL, demo_mutate, parent};
use aurora_mcp::approval::Prompt;
use aurora_mcp::budget::Limits;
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
        assert!(core.connect("Test", now).is_ok());
        core.accept(now);
        Test {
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
        }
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
        self.with(|core, viewer, now| core.call(viewer, 1, tool, args, now))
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
        within: HATS,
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
    // one folder, yet no small change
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
    t.core.choose(Choice::SmallChanges, true, t.now());
    let name = "b".repeat(QUOTE);
    let job = t.asked("inventory_create_folder", json!({ "in": HATS.to_string(), "name": name }));
    assert_eq!(*t.state(job), State::Asking, "a new folder always asks");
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

    assert_eq!(t.core.can_undo(), Some(121));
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
    assert_eq!(t.core.can_undo(), Some(25));
    t.undo();
    t.wait(20);
    assert!((0..40).all(|n| t.at(0x3000 + n) == ROOT));
    assert_eq!(t.core.can_undo(), None);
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
