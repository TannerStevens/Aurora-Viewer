//! Through the core and the real tools.

use super::*;
use crate::mcp::{Around, Providers, Viewer, all_providers};
use crate::world::World;
use crate::world::inventory::{FetchState, Folder};
use aurora_mcp::approval::{Prompt, Shown};
use aurora_mcp::budget::Limits;
use aurora_mcp::diff::Place;
use aurora_mcp::policy::Attended;
use aurora_mcp::session::Choice;
use aurora_mcp::{Core, Now, Reply};
use aurora_net::inventory::{InvFolder, InvItem};
use std::time::{Duration, Instant};

const ME: Uuid = Uuid::from_u128(0xA);
const ROOT: Uuid = Uuid::from_u128(1);
const LIBRARY: Uuid = Uuid::from_u128(2);
const BIN: Uuid = Uuid::from_u128(3);
const BOXES: Uuid = Uuid::from_u128(4);

struct Test {
    core: Core,
    providers: Providers,
    world: World,
    around: Around,
    start: Instant,
    seconds: u64,
}

impl Test {
    /// Items 100 to 109 at the top, a session accepted, the user present.
    fn new() -> Test {
        let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        world.agent_id = ME;
        let inv = &mut world.inventory;
        (inv.owner, inv.root, inv.lib_root) = (ME, ROOT, LIBRARY);
        for (id, parent, name, kind) in [
            (ROOT, Uuid::nil(), "My Inventory", 8),
            (LIBRARY, Uuid::nil(), "Library", 8),
            (BIN, ROOT, "Trash", TRASH),
            (BOXES, ROOT, "Boxes", -1),
        ] {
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
                library: id == LIBRARY,
            };
            inv.folders.insert(id, folder);
            if let Some(parent) = inv.folders.get_mut(&parent) {
                parent.children.push(id);
            }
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
            seconds: 0,
        };
        test.with(crate::mcp::tests::connect);
        for n in 100..110 {
            test.add(n, ROOT, |_| {});
        }
        test
    }

    fn add(&mut self, n: u128, parent: Uuid, change: impl FnOnce(&mut InvItem)) -> Uuid {
        let mut item = InvItem {
            id: Uuid::from_u128(n),
            parent,
            name: format!("item {n}"),
            asset_type: 6,
            inv_type: 6,
            asset_id: Uuid::from_u128(n + 0x10_0000),
            owner: ME,
            ..InvItem::default()
        };
        change(&mut item);
        let id = item.id;
        self.world.inventory.items.insert(id, item);
        if let Some(parent) = self.world.inventory.folders.get_mut(&parent) {
            parent.items.push(id);
        }
        self.world.inventory.generation += 1;
        id
    }

    fn with<R>(&mut self, act: impl FnOnce(&mut Core, &mut Viewer<'_>, Now) -> R) -> R {
        let now = Now {
            instant: self.start + Duration::from_secs(self.seconds),
            unix: self.seconds,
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
        assert!(sends.is_empty(), "a tag never goes to the grid: {sends:?}");
        result
    }

    fn call(&mut self, tool: &str, args: Value) -> Reply {
        self.seconds += 1;
        self.with(|core, viewer, now| core.call(viewer, 1, 1, tool, args, now))
            .expect("no land needed")
    }

    fn refused(&mut self, tool: &str, args: Value) -> Refusal {
        match self.call(tool, args) {
            Reply::Refused(why) => why,
            other => panic!("{other:?}"),
        }
    }

    fn done(&mut self, tool: &str, args: Value) -> Value {
        match self.call(tool, args) {
            Reply::Done(body) => body,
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

    fn answer(&mut self, job: JobId) -> Result<Value, Refusal> {
        self.with(|core, viewer, now| core.answer(viewer, job, true, now));
        self.outcome(job)
    }

    fn outcome(&mut self, job: JobId) -> Result<Value, Refusal> {
        for _ in 0..3 {
            self.seconds += 1;
            self.with(|core, viewer, now| core.poll(viewer, now));
        }
        match self.core.jobs().find(|(id, ..)| *id == job).expect("the job").2 {
            aurora_mcp::job::State::Done(body) => Ok(body["result"].clone()),
            aurora_mcp::job::State::Failed(why) => Err(*why),
            other => panic!("{other:?}"),
        }
    }

    /// Without a request.
    fn unasked(&mut self, tool: &str, args: Value) -> Value {
        let job = self.asked(tool, args);
        assert!(self.core.prompts().next().is_none(), "it asks");
        self.outcome(job).expect("done")
    }

    fn approved(&mut self, tool: &str, args: Value) -> Value {
        let job = self.asked(tool, args);
        self.answer(job).expect("done")
    }

    /// The user says no; what is asked next is listened to.
    fn declined(&mut self, job: JobId) {
        self.with(|core, viewer, now| core.answer(viewer, job, false, now));
        self.seconds += 60;
        self.with(|core, viewer, now| core.poll(viewer, now));
    }

    fn small_changes(&mut self) {
        let now = Now {
            instant: self.start + Duration::from_secs(self.seconds),
            unix: self.seconds,
        };
        self.core.choose(Choice::SmallChanges, true, now);
    }

    fn undo(&mut self) -> Result<Value, Refusal> {
        let job = self.with(|core, viewer, now| core.undo_last(viewer, now))?;
        // (the last of the group)
        self.outcome(job).map(|undone| undone[0].clone())
    }

    /// The user's own change of the tags.
    fn user(&mut self, items: &[u128], tag: &str) {
        let inv = &mut self.world.inventory;
        let items = items.iter().filter_map(|n| tags::snapshot(inv, Uuid::from_u128(*n))).collect();
        let tag = TagPath::parse(tag).expect("a path");
        inv.tags.step(vec![Change::Assign { items, tag }], true).expect("tagged");
    }

    fn tags_of(&self, n: u128) -> Vec<String> {
        let tags = &self.world.inventory.tags;
        tags.of(Uuid::from_u128(n)).iter().map(|tag| tags.path(*tag).to_string()).collect()
    }

    fn last_change(&mut self) -> Value {
        self.done("activity_log", json!({ "limit": 1 }))["result"]["changes"][0].clone()
    }
}

fn ids(items: impl IntoIterator<Item = u128>) -> Vec<String> {
    items.into_iter().map(|n| Uuid::from_u128(n).to_string()).collect()
}

fn on(tags: &[&str], items: impl IntoIterator<Item = u128>) -> Value {
    json!({ "changes": [{ "tags": tags, "ids": ids(items) }] })
}

/// Entries of `tags_change`: what to add, to remove, and the items.
fn both(changes: &[(&[&str], &[&str], &[u128])]) -> Value {
    let one =
        |(add, remove, items): &(&[&str], &[&str], &[u128])| json!({ "add": add, "remove": remove, "ids": ids(items.iter().copied()) });
    json!({ "changes": changes.iter().map(one).collect::<Vec<_>>() })
}

fn line(prompt: &Prompt, label: &str) -> i64 {
    let find = |line: &&aurora_mcp::approval::Line| line.label == label;
    match prompt.lines.iter().find(find).map(|line| &line.value) {
        Some(Shown::Number(n)) => *n,
        None => 0,
        other => panic!("{other:?}"),
    }
}

fn makes(prompt: &Prompt) -> Vec<(String, String)> {
    let tag = |at: &aurora_mcp::diff::At| match &at.place {
        Place::Tag(tag) if tag.is_new() => Some((tag.parts().0.to_owned(), tag.parts().1.to_owned())),
        _ => None,
    };
    prompt.places.iter().filter_map(tag).collect()
}

#[test]
fn what_can_have_a_tag_gets_it_and_the_rest_is_counted() {
    let mut t = Test::new();
    t.user(&[100], "object.prim");
    t.add(200, BIN, |_| {});
    t.add(201, LIBRARY, |_| {});
    // a link stands for what it points at
    t.add(202, ROOT, |it| {
        it.asset_type = 24;
        it.asset_id = Uuid::from_u128(101);
    });
    t.add(203, ROOT, |it| (it.asset_type, it.inv_type) = (3, 3));
    let job = t.asked("tags_assign", on(&["object.prim"], [100, 101, 200, 201, 202, 203, 4, 999]));
    let prompt = t.prompt();
    assert_eq!((prompt.action, prompt.count), ("tags_assign", 2), "101 and the Library's");
    assert!(prompt.words.is_empty(), "the tag is the user's own");
    assert_eq!(line(prompt, "left_tagged"), 1);
    assert_eq!(line(prompt, "left_not_taggable"), 2, "in the Trash, and a folder");
    assert_eq!(line(prompt, "left_protected"), 1, "a landmark, not shared");
    assert_eq!(line(prompt, "left_unknown"), 1);
    assert_eq!(prompt.sources.len(), 2, "each folder once");
    let result = t.answer(job).expect("done");
    assert_eq!(result["done"], 2);
    for n in [101, 201] {
        assert_eq!(t.tags_of(n), ["object.prim"]);
    }
    assert!(t.tags_of(200).is_empty() && t.tags_of(203).is_empty());
    assert_eq!(t.refused("tags_assign", on(&["object.prim"], [100, 101])), Refusal::NothingToChange);
}

#[test]
fn a_search_is_tagged_whole_in_one_request_and_one_undo() {
    let mut t = Test::new();
    for n in 0..5000 {
        t.add(10_000 + n, if n % 2 == 0 { ROOT } else { BOXES }, |it| {
            it.name = format!("chair {n}")
        });
    }
    let found = t.done("inventory_search", json!({ "text": "chair", "limit": 1 }));
    let args = json!({ "changes": [{ "tags": ["object.old", "style.wood"], "set": found["set"]["id"] }] });
    let job = t.asked("tags_assign", args);
    let prompt = t.prompt();
    assert_eq!((prompt.count, prompt.diff.len()), (5000, 10_000), "things are counted, not tags");
    assert_eq!(
        prompt.sources.iter().map(|from| from.things.len()).collect::<Vec<_>>(),
        [2500, 2500]
    );
    let new = [("", "object"), ("", "object.old"), ("", "style"), ("", "style.wood")];
    assert_eq!(makes(prompt), new.map(|(known, new)| (known.to_owned(), new.to_owned())));
    assert!(!prompt.words.is_empty());
    let result = t.answer(job).expect("done");
    assert_eq!((&result["done"], &result["left_as_they_are"]), (&json!(5000), &json!(0)));
    assert_eq!(result["new_tags"].as_array().map(Vec::len), Some(4));
    assert_eq!(t.tags_of(12_345), ["object.old", "style.wood"]);
    assert_eq!(t.core.can_undo().map(|undo| undo.things), Some(5000));
    // the log goes through them, a page at a time
    let change = t.last_change();
    assert_eq!((&change["kind"], &change["outcome"]), (&json!("tags"), &json!("done")));
    assert_eq!(change["did"]["tagged"], 10_000);
    let page = t.done("activity_log", json!({ "job": change["job"], "offset": 9000, "limit": 200 }));
    let things = page["result"]["change"]["things"].as_array().expect("rows");
    assert_eq!(things.len(), 200);
    assert_eq!(
        (&things[0]["did"], &things[0]["tag"]["untrusted"]),
        (&json!("tagged"), &json!("style.wood"))
    );
    let back = t.undo().expect("undone");
    assert_eq!((&back["put_back"], &back["left_as_they_are"]), (&json!(5000), &json!(0)));
    assert!(t.tags_of(12_345).is_empty());
    assert!(t.world.inventory.tags.roots().is_empty(), "the tags it made go too");
}

#[test]
fn a_new_tag_shows_what_of_it_is_new() {
    let mut t = Test::new();
    t.user(&[100], "object.prim");
    t.asked("tags_assign", on(&["object.old.wood"], [101]));
    let new = [("object", "old"), ("object", "old.wood")];
    assert_eq!(makes(t.prompt()), new.map(|(known, new)| (known.to_owned(), new.to_owned())));
}

#[test]
fn tags_are_made_alone_with_those_above_them() {
    let mut t = Test::new();
    let job = t.asked("tags_create", json!({ "tags": ["style.modern", "style.old", "Style.Modern"] }));
    let prompt = t.prompt();
    assert_eq!((prompt.action, prompt.count), ("tags_create", 3), "style itself is made too");
    let result = t.answer(job).expect("done");
    assert_eq!(result["new_tags"].as_array().map(Vec::len), Some(3));
    assert_eq!(t.refused("tags_create", json!({ "tags": ["style.old"] })), Refusal::NothingToChange);
    let back = t.undo().expect("undone");
    assert_eq!(back["put_back"], 3);
    assert!(t.world.inventory.tags.roots().is_empty());
    let many: Vec<String> = (0..100).map(|n| format!("a.b{n}")).collect();
    assert_eq!(t.refused("tags_create", json!({ "tags": many })), plan_too_many());
}

fn plan_too_many() -> Refusal {
    Refusal::BadArguments("One call names, or makes with those above them, 100 tags at most.")
}

#[test]
fn a_new_name_hides_nothing() {
    let mut t = Test::new();
    for name in ["a\u{3164}b", "a\u{115f}", "z\u{301}\u{302}\u{303}\u{304}"] {
        assert!(
            matches!(t.refused("tags_create", json!({ "tags": [name] })), Refusal::BadArguments(_)),
            "{name:?}"
        );
    }
    // words of languages with marks, and of any script
    for name in ["vêtements.été", "หมวก.ใหญ่", "कपड़े", "服.帽子"] {
        let job = t.asked("tags_create", json!({ "tags": [name] }));
        t.declined(job);
    }
}

#[test]
fn small_changes_run_unasked_and_count_each_tag_on_each_thing() {
    let mut t = Test::new();
    t.user(&[109], "one");
    t.user(&[109], "two");
    t.small_changes();
    // 9 things with 2 tags: 18 of the 25
    let result = t.unasked("tags_assign", on(&["one", "two"], 100..109));
    assert_eq!(result["done"], 9);
    // a new tag is one more: 20
    let result = t.unasked("tags_assign", on(&["three"], [100]));
    assert_eq!(result["new_tags"][0]["untrusted"], "three");
    // 6 more would be 26
    let job = t.asked("tags_unassign", on(&["one"], 100..106));
    assert_eq!((t.prompt().count, t.prompt().cost), (6, 6));
    t.declined(job);
    t.unasked("tags_unassign", on(&["one"], 100..105));
    assert_eq!(t.core.small_changes_left(), 0);
    let job = t.asked("tags_create", json!({ "tags": ["four"] }));
    t.answer(job).expect("done");
    assert_eq!(t.core.small_changes_left(), 25, "approved: the count starts again");
}

/// Each thing changed costs one: a tag on an item, a tag made, renamed or
/// moved along, a tag that goes and each item that loses it.
#[test]
fn each_change_of_the_tags_has_its_cost() {
    let mut t = Test::new();
    t.user(&[100, 101], "object");
    t.user(&[101, 102], "object.prim");
    t.user(&[103], "object.prim.old");
    t.user(&[104], "style");
    let calls = [
        // (style is there)
        ("tags_create", json!({ "tags": ["style.old.wood", "style.new"] }), 3),
        ("tags_assign", on(&["object", "style"], [100, 105, 106]), 5),
        ("tags_assign", on(&["object", "new.one"], [105, 106]), 6),
        ("tags_unassign", on(&["object", "object.prim"], [100, 101]), 3),
        // two come off, two go on and one is made
        ("tags_change", both(&[(&["object.mesh"], &["object"], &[100, 101])]), 5),
        ("tags_rename", rename(&[("style", "look")]), 1),
        // two under it, and two made above it
        ("tags_rename", rename(&[("object", "a.b.thing")]), 5),
        // the second one takes the first along
        ("tags_rename", rename(&[("object.prim", "style.prim"), ("style", "look")]), 5),
        ("tags_delete", delete(&["style"]), 2),
        // three tags, and five of them on items: 101 loses two
        ("tags_delete", delete(&["object"]), 8),
        ("tags_delete", delete(&["object", "object.prim", "style"]), 10),
    ];
    for (tool, args, cost) in calls {
        let job = t.asked(tool, args.clone());
        assert_eq!(t.prompt().cost, cost, "{tool} {args}");
        t.declined(job);
    }
    // items that are not loaded lose the tags they have, and no more: 103 has
    // one with two above it that go too, 101 has two of them
    for n in [101, 103] {
        t.world.inventory.items.remove(&Uuid::from_u128(n));
        for (tag, items, cost) in [("object.prim.old", 1, 2), ("object.prim", 3, 5), ("object", 4, 8)] {
            let job = t.asked("tags_delete", delete(&[tag]));
            assert_eq!((whole(t.prompt())[0].3, t.prompt().cost), (items, cost), "{tag}");
            t.declined(job);
        }
    }
}

#[test]
fn a_delete_asks_when_the_items_that_lose_the_tag_are_too_many() {
    let mut t = Test::new();
    for n in 200..225 {
        t.add(n, ROOT, |_| {});
    }
    t.user(&(200..225).collect::<Vec<_>>(), "many");
    t.user(&(200..224).collect::<Vec<_>>(), "fewer");
    t.small_changes();
    // one tag and 25 items
    let job = t.asked("tags_delete", delete(&["many"]));
    assert_eq!((t.prompt().count, t.prompt().cost), (1, 26));
    t.declined(job);
    assert_eq!(t.names(), ["fewer", "many"]);
    t.unasked("tags_delete", delete(&["fewer"]));
    assert_eq!((t.names(), t.core.small_changes_left()), (vec!["many".to_owned()], 0));
}

#[test]
fn a_merge_asks_whatever_the_user_lets_run() {
    let mut t = Test::new();
    t.user(&[100], "a");
    t.user(&[101], "b");
    t.small_changes();
    let job = t.asked("tags_merge", merge("a", "b"));
    assert_eq!(t.prompt().action, "tags_merge");
    t.declined(job);
    assert_eq!((t.names().len(), t.core.small_changes_left()), (2, 25));
}

/// Tags made, renamed and deleted without a request: the activity quotes the
/// names nobody was shown, the log says all, and either undo takes it back.
#[test]
fn unasked_changes_of_the_tags_are_told_and_go_back_as_approved_ones_do() {
    use aurora_mcp::audit::Event;
    for by_the_user in [true, false] {
        let mut t = Test::new();
        t.user(&[100, 101], "object.prim");
        t.user(&[102], "style");
        let before = t.all();
        let _ = t.world.inventory.tags.take_renames();
        t.small_changes();
        t.core.take_records();
        let calls = [
            ("tags_create", json!({ "tags": ["look.modern"] }), 2, &["look", "look.modern"][..]),
            ("tags_rename", rename(&[("object.prim", "object.mesh")]), 1, &[".mesh"][..]),
            ("tags_delete", delete(&["style"]), 2, &[][..]),
        ];
        for (tool, args, cost, words) in calls {
            t.unasked(tool, args);
            let event = t.core.take_records().into_iter().find_map(|record| match record.event {
                Event::Unasked { tool, cost, names, .. } => Some((tool, cost, names)),
                _ => None,
            });
            let (told, took, names) = event.expect("in the activity");
            assert_eq!((told, took), (tool, cost));
            let plain = |name: &str| name.trim_start_matches('.').to_owned();
            assert_eq!(
                names.iter().map(|name| plain(name)).collect::<Vec<_>>(),
                words.iter().map(|name| plain(name)).collect::<Vec<_>>()
            );
            assert_eq!(t.last_change()["started_by"], "unasked", "{tool}");
        }
        assert_eq!(t.core.small_changes_left(), 20);
        assert_eq!(t.names(), ["look", "look.modern", "object", "object.mesh"]);
        assert_eq!(t.rows(), [row("tag_removed", "style", ""), row("untagged", "style", "item 102")]);
        assert_eq!(t.world.inventory.tags.take_renames().len(), 1);
        if by_the_user {
            t.undo().expect("undone");
        } else {
            let job = t.asked("undo_last_batch", json!({}));
            assert!(t.core.prompts().next().is_some(), "an undo is asked");
            t.answer(job).expect("undone");
        }
        assert_eq!(t.all(), before);
        assert_eq!(t.world.inventory.tags.take_renames().len(), 1, "the searches come back");
        assert_eq!(t.core.can_undo(), None);
    }
}

#[test]
fn tags_change_unasked_only_with_the_user_there() {
    let mut t = Test::new();
    t.small_changes();
    for attended in [Attended::Away, Attended::Unknown] {
        t.around.attended = attended;
        assert!(matches!(t.call("tags_create", json!({ "tags": ["a"] })), Reply::Refused(_)));
    }
    assert!(t.names().is_empty());
}

#[test]
fn only_the_very_tag_is_taken_off() {
    let mut t = Test::new();
    t.user(&[100, 101], "object.prim");
    t.user(&[100], "object");
    assert!(matches!(
        t.refused("tags_unassign", on(&["objects"], [100])),
        Refusal::BadArguments(_)
    ));
    let job = t.asked("tags_unassign", on(&["object"], [100, 101]));
    assert_eq!((t.prompt().count, line(t.prompt(), "left_not_tagged")), (1, 1));
    t.answer(job).expect("done");
    assert_eq!(t.tags_of(100), ["object.prim"]);
    t.undo().expect("undone");
    assert_eq!(t.tags_of(100).len(), 2);
}

#[test]
fn tags_go_on_and_come_off_in_one_request_and_one_undo() {
    let mut t = Test::new();
    t.user(&[100, 101], "clothing");
    t.user(&[100, 102], "style.modren");
    t.user(&[103], "style.old");
    let before = t.all();
    // one tag comes off some items and goes on another: both sides of it
    let args = both(&[
        (&["clothing.shirt"], &["clothing"], &[100, 101, 104]),
        (&["style.modern"], &["style.modren"], &[100, 102]),
        (&["clothing"], &[], &[103]),
        (&[], &["style.old"], &[103, 105]),
    ]);
    let job = t.asked("tags_change", args);
    let prompt = t.prompt();
    assert_eq!((prompt.action, prompt.count, prompt.given), ("tags_change", 5, Some(6)));
    assert_eq!(
        makes(prompt),
        [("clothing", "shirt"), ("style", "modern")].map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
    assert_eq!(
        (prompt.cost, prompt.diff.len()),
        (13, 11),
        "each tag on or off each item, and the two made"
    );
    let sides = |path: &str| {
        let at = prompt
            .places
            .iter()
            .find(|at| matches!(&at.place, Place::Tag(tag) if tag.path() == path));
        at.map(|at| (at.leaves.len(), at.arrives.len()))
    };
    assert_eq!(sides("clothing"), Some((2, 1)));
    assert_eq!((sides("clothing.shirt"), sides("style.modren")), (Some((0, 3)), Some((2, 0))));
    assert_eq!((line(prompt, "left_as_asked"), line(prompt, "tag_and_under")), (1, 0));
    let result = t.answer(job).expect("done");
    assert_eq!((&result["done"], &result["left_as_they_are"]), (&json!(5), &json!(1)));
    assert_eq!(t.tags_of(100), ["clothing.shirt", "style.modern"]);
    assert_eq!((t.tags_of(103), t.tags_of(105).len()), (vec!["clothing".to_owned()], 0));
    let change = t.last_change();
    assert_eq!(
        (
            &change["did"]["tagged"],
            &change["did"]["untagged"],
            &change["did"]["left_as_it_was"]
        ),
        (&json!(6), &json!(5), &json!(2))
    );
    let back = t.undo().expect("undone");
    assert_eq!((&back["put_back"], &back["left_as_they_are"]), (&json!(5), &json!(0)));
    assert_eq!(t.all(), before);
    let change = t.last_change();
    assert_eq!((&change["did"]["tagged"], &change["did"]["untagged"]), (&json!(5), &json!(6)));
}

/// What the log says of a change, given to `tags_change` the other way round.
#[test]
fn the_log_of_a_mixed_change_is_enough_to_put_it_back() {
    let mut t = Test::new();
    t.user(&[100, 101], "a");
    t.user(&[102], "b");
    let before = t.all();
    t.approved("tags_change", both(&[(&["b"], &["a"], &[100, 101, 102])]));
    let rows = t.last_change()["things"].as_array().expect("rows").clone();
    let back = |word: &str, side: &str| -> Vec<Value> {
        let did = rows.iter().filter(|row| row["did"] == word);
        did.map(|row| json!({ side: [row["tag"]["untrusted"]], "ids": [row["id"]["item"]] }))
            .collect()
    };
    let changes = [back("tagged", "remove"), back("untagged", "add")].concat();
    assert_eq!(changes.len(), 4);
    t.approved("tags_change", json!({ "changes": changes }));
    assert_eq!(t.all(), before);
}

#[test]
fn a_mixed_change_that_contradicts_itself_or_says_nothing_is_refused() {
    let mut t = Test::new();
    t.user(&[100], "a");
    // a link is what it points at
    t.add(202, ROOT, |it| (it.asset_type, it.asset_id) = (24, Uuid::from_u128(100)));
    let before = t.all();
    let mut why = |args: Value| match t.refused("tags_change", args) {
        Refusal::BadArguments(why) => why,
        other => panic!("{other:?}"),
    };
    for (args, says) in [
        (both(&[(&["a"], &["A"], &[100])]), "same tag"),
        (both(&[(&["new"], &["new"], &[100])]), "same tag"),
        (both(&[(&["a"], &[], &[100]), (&[], &["a"], &[101, 202])]), "same tag"),
        (both(&[(&[], &[], &[100])]), "`add`"),
        (json!({ "changes": [{ "ids": ids([100]) }] }), "`add`"),
        (json!({ "changes": [] }), "changes"),
        (both(&[(&["b"], &["nothing"], &[100])]), "`remove`"),
        (both(&[(&["not/one"], &[], &[100])]), "not a tag"),
        (both(&[(&["a\u{3164}b"], &[], &[100])]), "shows nothing"),
    ] {
        let why = why(args.clone());
        assert!(why.contains(says), "{args}: {why}");
    }
    let many = |range: std::ops::Range<u32>| -> Vec<String> { range.map(|n| format!("n{n}")).collect() };
    let args = json!({ "changes": [
        { "add": many(0..60), "ids": ids([100]) },
        { "add": many(60..120), "ids": ids([100]) },
    ] });
    assert_eq!(t.refused("tags_change", args), plan_too_many());
    assert_eq!(t.refused("tags_change", both(&[(&["a"], &[], &[100])])), Refusal::NothingToChange);
    assert_eq!(t.all(), before);
}

/// A link in one entry and what it points at in another are one item.
#[test]
fn a_link_and_its_item_in_two_entries_are_one_thing() {
    let mut t = Test::new();
    t.user(&[100, 109], "a");
    t.user(&[109], "b");
    t.add(202, ROOT, |it| (it.asset_type, it.asset_id) = (24, Uuid::from_u128(100)));
    let job = t.asked("tags_change", both(&[(&["b"], &[], &[202]), (&[], &["a"], &[100])]));
    assert_eq!((t.prompt().count, t.prompt().cost), (1, 2));
    assert_eq!(t.answer(job).expect("done")["done"], 1);
    assert_eq!(t.tags_of(100), ["b"]);
}

#[test]
fn a_small_mixed_change_runs_unasked_and_counts_both_sides() {
    let mut t = Test::new();
    t.user(&(100..110).collect::<Vec<_>>(), "old");
    let before = t.all();
    t.small_changes();
    // 8 off, 8 on and a tag made
    let all: Vec<u128> = (100..108).collect();
    t.unasked("tags_change", both(&[(&["new"], &["old"], &all)]));
    assert_eq!(t.core.small_changes_left(), 8);
    t.undo().expect("undone");
    assert_eq!(t.all(), before);
    // 10 and 10, and the tag, do not fit
    let all: Vec<u128> = (100..110).collect();
    let job = t.asked("tags_change", both(&[(&["new"], &["old"], &all)]));
    assert_eq!(t.prompt().cost, 21);
    t.declined(job);
}

#[test]
fn a_mixed_change_is_judged_again_when_approved() {
    let mut t = Test::new();
    t.user(&[100, 101, 102], "a");
    t.user(&[109], "b");
    let job = t.asked("tags_change", both(&[(&["b"], &["a"], &[100, 101, 102])]));
    t.user(&[100], "b");
    t.world.inventory.items.get_mut(&Uuid::from_u128(101)).expect("there").parent = BIN;
    let result = t.answer(job).expect("done");
    assert_eq!((&result["done"], &result["left_as_they_are"]), (&json!(2), &json!(1)));
    assert_eq!((t.tags_of(100), t.tags_of(101)), (vec!["b".to_owned()], vec!["a".to_owned()]));
    // a tag to take off that is gone since
    let job = t.asked("tags_change", both(&[(&["b"], &["a"], &[101, 103])]));
    assert_eq!(t.prompt().count, 1);
    t.declined(job);
    let job = t.asked("tags_change", both(&[(&["a"], &["b"], &[102])]));
    let inv = &mut t.world.inventory;
    let b = TagPath::parse("b").expect("a path");
    inv.tags.step(vec![Change::Delete { tag: b }], true).expect("deleted");
    assert_eq!(t.answer(job), Err(CHANGED));
}

/// A tag says nothing more on an item that has one under it: the request
/// counts those items, once each, and refuses nothing.
#[test]
fn items_that_end_up_with_a_tag_and_one_under_it_are_counted() {
    let mut t = Test::new();
    t.user(&[100, 101], "clothing.shirt");
    t.user(&[101], "clothing.hat.red");
    t.user(&[102], "clothing");
    t.user(&[103], "clothing");
    t.user(&[103], "clothing.shirt");
    t.user(&[104], "clothing-old");
    for (tool, args, count) in [
        // the one above goes on: 103 has it, and gains nothing new
        ("tags_assign", on(&["clothing"], [100, 101, 103, 104, 105]), 2),
        // the one under goes on
        ("tags_assign", on(&["clothing.hat"], [102, 105]), 1),
        ("tags_assign", on(&["clothing.hat.blue.pale"], [101, 102, 103]), 2),
        // both at once
        ("tags_assign", on(&["style", "style.old"], [105, 106]), 2),
        // beside it, not under it
        ("tags_assign", on(&["clothing.hat"], [100]), 0),
        // what takes the other one off leaves one
        ("tags_change", both(&[(&["clothing.hat"], &["clothing"], &[102])]), 0),
        ("tags_change", both(&[(&["clothing"], &["clothing.shirt"], &[100, 101])]), 1),
        // nothing goes on
        ("tags_unassign", on(&["clothing.shirt"], [100, 103]), 0),
    ] {
        let job = t.asked(tool, args.clone());
        assert_eq!(line(t.prompt(), "tag_and_under"), count, "{tool} {args}");
        t.declined(job);
    }
}

#[test]
fn what_changed_while_the_user_read_is_judged_again() {
    let mut t = Test::new();
    t.user(&[100], "object");
    let job = t.asked("tags_assign", on(&["object"], [101, 102, 103]));
    t.user(&[101], "object");
    t.world.inventory.items.get_mut(&Uuid::from_u128(102)).expect("there").parent = BIN;
    let result = t.answer(job).expect("done");
    assert_eq!((&result["done"], &result["left_as_they_are"]), (&json!(1), &json!(2)));
    // the tag read as new is there now: another request says so
    let job = t.asked("tags_assign", on(&["later"], [104]));
    t.user(&[105], "later");
    assert_eq!(t.answer(job), Err(CHANGED));
    assert!(t.tags_of(104).is_empty());
}

#[test]
fn a_change_of_the_users_since_is_never_taken_back() {
    let mut t = Test::new();
    t.user(&[104], "mine");
    t.core.choose(Choice::SmallChanges, true, Now { instant: t.start, unix: 0 });
    for (args, things) in [(on(&["mine"], [100, 101]), 2), (on(&["mine"], [102]), 3)] {
        t.unasked("tags_assign", args);
        assert_eq!(
            t.core.can_undo().map(|undo| undo.things),
            Some(things),
            "its own later change is no obstacle"
        );
    }
    t.user(&[103], "mine");
    t.with(|core, viewer, now| core.poll(viewer, now));
    assert!(t.core.can_undo().is_none() && t.core.undo_superseded());
    assert_eq!(t.undo(), Err(Refusal::ChangedSince));
    assert_eq!(t.tags_of(102), ["mine"]);
    // the user goes back to it: they can be undone again
    assert!(t.world.inventory.tags.undo());
    t.with(|core, viewer, now| core.poll(viewer, now));
    assert!(!t.core.undo_superseded());
    t.undo().expect("undone");
    assert!(t.tags_of(100).is_empty() && t.tags_of(102).is_empty());
}

/// The user's change stands between two of the assistant's: the newer one goes
/// back, the older one waits for the user to take back their own.
#[test]
fn undo_passes_over_a_tag_change_the_user_came_over() {
    let mut t = Test::new();
    t.approved("tags_assign", on(&["old"], [100]));
    t.approved("tags_create", json!({ "tags": ["empty"] }));
    t.user(&[101], "mine");
    t.approved("tags_assign", on(&["new"], [102]));
    let next = t.core.can_undo().expect("the last one");
    assert_eq!((next.tool, next.more), (Some("tags_assign"), 0));
    assert!(!t.core.undo_superseded(), "it is not its turn yet");
    t.undo().expect("undone");
    assert!(t.tags_of(102).is_empty());
    assert!(t.core.can_undo().is_none() && t.core.undo_superseded());
    assert_eq!(t.undo(), Err(Refusal::ChangedSince));
    assert!(t.world.inventory.tags.undo(), "the user's own");
    t.undo().expect("undone");
    t.undo().expect("undone");
    assert!(t.names().is_empty());
}

#[test]
fn the_items_inside_folders_are_tagged_and_untagged() {
    const DEEP: Uuid = Uuid::from_u128(5);
    let mut t = Test::new();
    let info = InvFolder {
        id: DEEP,
        parent: BOXES,
        name: "Deep".into(),
        type_default: -1,
        ..InvFolder::default()
    };
    let deep = Folder {
        info,
        children: Vec::new(),
        items: Vec::new(),
        state: FetchState::Fetched,
        library: false,
    };
    let inv = &mut t.world.inventory;
    inv.folders.insert(DEEP, deep);
    inv.folders.get_mut(&BOXES).expect("there").children.push(DEEP);
    t.add(300, BOXES, |_| {});
    t.add(301, DEEP, |_| {});
    // one that is not shared
    t.add(302, DEEP, |it| (it.asset_type, it.inv_type) = (3, 3));
    let boxes = json!([BOXES]);
    let job = t.asked("tags_assign", json!({ "changes": [{ "tags": ["box"], "folders": boxes }] }));
    let prompt = t.prompt();
    assert_eq!((prompt.count, line(prompt, "left_protected")), (2, 1));
    let from = &prompt.query[0].line;
    assert_eq!(
        (from.label, &from.value),
        (
            "in_folders",
            &Shown::Things {
                count: 1,
                some: vec![BOXES]
            }
        )
    );
    t.answer(job).expect("done");
    assert_eq!((t.tags_of(300), t.tags_of(301)), (vec!["box".to_owned()], vec!["box".to_owned()]));
    assert!(t.tags_of(302).is_empty());

    // each entry its own folders, or its own ids
    let changes = json!({ "changes": [
        { "add": ["box.deep"], "remove": ["box"], "folders": [DEEP] },
        { "add": ["top"], "ids": ids([100]) },
    ] });
    t.approved("tags_change", changes);
    assert_eq!(
        (t.tags_of(300), t.tags_of(301)),
        (vec!["box".to_owned()], vec!["box.deep".to_owned()])
    );
    assert_eq!(t.tags_of(100), ["top"]);
    t.undo().expect("undone");
    assert!(t.tags_of(100).is_empty());
    t.approved("tags_unassign", json!({ "changes": [{ "tags": ["box"], "folders": boxes }] }));
    assert!(t.tags_of(300).is_empty() && t.tags_of(301).is_empty());

    // one way to say the items, and a folder that is known whole
    let two = json!({ "changes": [{ "tags": ["box"], "folders": boxes, "ids": ids([100]) }] });
    assert!(matches!(t.refused("tags_assign", two), Refusal::BadArguments(_)));
    t.world.inventory.folders.get_mut(&DEEP).expect("there").state = FetchState::Unknown;
    let args = json!({ "changes": [{ "tags": ["box"], "folders": boxes }] });
    assert!(matches!(t.refused("tags_assign", args), Refusal::Tool(_)));
}

#[test]
fn a_step_that_is_gone_leaves_nothing_to_undo() {
    let mut t = Test::new();
    t.approved("tags_assign", on(&["mine"], [100]));
    for n in 0..40 {
        t.user(&[101], &format!("user{n}"));
    }
    t.with(|core, viewer, now| core.poll(viewer, now));
    assert!(t.core.can_undo().is_none() && !t.core.undo_superseded());
    assert_eq!(t.undo(), Err(Refusal::NothingToUndo));
    assert_eq!(t.tags_of(100), ["mine"]);
}

#[test]
fn the_log_is_enough_to_put_tags_back() {
    let mut t = Test::new();
    t.user(&[100, 101, 102], "object.prim");
    t.approved("tags_unassign", on(&["object.prim"], [100, 101, 103]));
    let change = t.last_change();
    let rows = change["things"].as_array().expect("rows").clone();
    let did = |word: &str| rows.iter().filter(|row| row["did"] == word).cloned().collect::<Vec<_>>();
    assert_eq!((did("untagged").len(), did("left_as_it_was").len()), (2, 1));
    assert_eq!(rows[0]["name"]["untrusted"], "item 100");
    let back: Vec<Value> = did("untagged").iter().map(|row| row["id"]["item"].clone()).collect();
    let tag = rows[0]["tag"]["untrusted"].clone();
    t.approved("tags_assign", json!({ "changes": [{ "tags": [tag], "ids": back }] }));
    assert_eq!((t.tags_of(100), t.tags_of(103).len()), (vec!["object.prim".to_owned()], 0));
}

#[test]
fn a_search_finds_by_tag_and_tells_the_tags() {
    let mut t = Test::new();
    t.user(&[100, 101], "object.prim");
    t.user(&[102], "object");
    let total = |t: &mut Test, args| t.done("inventory_search", args)["result"]["total"].clone();
    assert_eq!(total(&mut t, json!({ "tag": "object" })), 3, "and what is under it");
    assert_eq!(total(&mut t, json!({ "tag": "Object.Prim" })), 2);
    assert_eq!(total(&mut t, json!({ "tag": "*.prim" })), 2);
    assert_eq!(total(&mut t, json!({ "tagged": false })), 7);
    assert_eq!(total(&mut t, json!({ "tagged": true })), 3);
    for tag in ["objects", "*.ring", ""] {
        let why = t.refused("inventory_search", json!({ "tag": tag }));
        assert!(matches!(why, Refusal::BadArguments(_)), "{tag}: {why:?}");
    }
    let tree = json!({ "all": [{ "tagged": true }, { "not": { "tag": "objects" } }] });
    let why = t.refused("inventory_search", json!({ "where": tree }));
    assert!(matches!(why, Refusal::BadNode(4, _)), "{why:?}");
    // what is beside an item goes by the same tags
    t.add(300, BOXES, |_| {});
    t.add(301, BOXES, |_| {});
    t.user(&[300], "object.box");
    assert_eq!(
        total(&mut t, json!({ "where": { "beside": { "tag": { "own": "object.box" } } } })),
        1
    );
    let found = t.done("inventory_search", json!({ "tag": "object.prim", "limit": 1 }));
    assert_eq!(found["result"]["rows"][0]["tags"][0]["untrusted"], "object.prim");
}

#[test]
fn the_list_counts_what_a_search_finds() {
    let mut t = Test::new();
    t.add(300, ROOT, |it| (it.asset_type, it.inv_type) = (3, 3));
    t.add(301, BIN, |_| {});
    t.user(&[100, 101], "object.prim");
    t.user(&[102], "object");
    t.user(&[300], "places.home");
    let body = t.done("tags_list", json!({}));
    let list = &body["result"];
    let row = |n: usize| {
        let row = &list["tags"][n];
        (row["tag"]["untrusted"].clone(), row["items"].clone(), row["directly"].clone())
    };
    assert_eq!(row(0), (json!("object"), json!(3), json!(1)));
    assert_eq!(row(1), (json!("object.prim"), json!(2), json!(2)));
    assert_eq!((&list["total"], &list["friends_and_places_left_out"]), (&json!(2), &json!(2)));
    assert!(!body.to_string().contains("places.home"), "what is not shared is not named");
    t.core.choose(Choice::FriendsAndPlaces, true, Now { instant: t.start, unix: 0 });
    assert_eq!(t.done("tags_list", json!({}))["result"]["total"], 4);
    let page = t.done("tags_list", json!({ "under": "object", "limit": 1 }));
    assert_eq!((&page["result"]["total"], &page["result"]["next_offset"]), (&json!(2), &json!(1)));
}

#[test]
fn turned_off_or_not_loaded_the_tools_say_so() {
    let mut t = Test::new();
    t.user(&[100], "object");
    let calls = [
        ("tags_list", json!({})),
        ("tags_create", json!({ "tags": ["a"] })),
        ("tags_change", both(&[(&["a"], &["object"], &[100])])),
        ("tags_assign", on(&["a"], [100])),
        ("tags_unassign", on(&["object"], [100])),
        ("tags_rename", rename(&[("object", "a")])),
        ("tags_merge", json!({ "from": "object", "into": "a" })),
        ("tags_delete", json!({ "tags": ["object"] })),
    ];
    t.around.tags_on = false;
    for (tool, args) in calls.clone() {
        assert_eq!(t.refused(tool, args), OFF, "{tool}");
    }
    let searches = [json!({ "tag": "object" }), json!({ "where": { "not": { "tagged": true } } })];
    for args in searches.clone() {
        assert_eq!(t.refused("inventory_search", args), OFF);
    }
    let found = t.done("inventory_search", json!({ "text": "item 100" }));
    assert!(found["result"]["rows"][0].get("tags").is_none());
    t.around.tags_on = true;
    t.world.inventory.tags = Tags::open(std::env::temp_dir().join(format!("aurora-tags-{}", Uuid::new_v4())));
    for (tool, args) in calls {
        assert_eq!(t.refused(tool, args), LOADING, "{tool}");
    }
    for args in searches {
        assert_eq!(t.refused("inventory_search", args), LOADING);
    }
    let found = t.done("inventory_search", json!({ "text": "item 100" }));
    assert_eq!(found["result"]["tags_not_loaded"], true);
}

#[test]
fn a_row_of_the_log_keeps_to_what_is_shared() {
    let mut t = Test::new();
    t.add(300, ROOT, |it| (it.asset_type, it.inv_type) = (3, 3));
    let row = json!({ "did": "tagged", "tag": "a", "id": Uuid::from_u128(300) });
    let gone = json!({ "did": "tagged", "tag": "a", "id": Uuid::from_u128(999), "personal": true });
    let told = describe(&t.world.inventory, &[row, gone, json!({ "did": "tagged" }), json!(3)], false);
    assert!(matches!(
        told[..],
        [
            Described::FriendOrPlace,
            Described::FriendOrPlace,
            Described::Unreadable,
            Described::Unreadable
        ]
    ));
}

fn rename(renames: &[(&str, &str)]) -> Value {
    let one = |(tag, to): &(&str, &str)| json!({ "tag": tag, "to": to });
    json!({ "renames": renames.iter().map(one).collect::<Vec<_>>() })
}

fn merge(from: &str, into: &str) -> Value {
    json!({ "from": from, "into": into })
}

fn delete(tags: &[&str]) -> Value {
    json!({ "tags": tags })
}

/// The tag, what becomes of it, the tags under it and its items.
fn whole(prompt: &Prompt) -> Vec<(String, String, usize, usize)> {
    use aurora_mcp::diff::Becomes;
    let becomes = |becomes: &Becomes| match becomes {
        Becomes::Gone => "gone".to_owned(),
        Becomes::Renamed(to) => format!("{}|{}", to.parts().0, to.parts().1),
        Becomes::Merged(into) => format!("into {}", into.path()),
    };
    let told = |change: &aurora_mcp::diff::TagChange| (change.tag.to_string(), becomes(&change.becomes), change.under, change.items);
    prompt.tags.iter().map(told).collect()
}

impl Test {
    /// Every tag, and the items that have it.
    fn all(&self) -> Vec<(String, Vec<u128>)> {
        let tags = &self.world.inventory.tags;
        let all = tags.roots().iter().flat_map(|root| tags.subtree(*root));
        let items = |tag: TagId| {
            let has = |n: &u128| tags.of(Uuid::from_u128(*n)).contains(&tag);
            (100..400).filter(has).collect()
        };
        all.map(|tag| (tags.path(tag).to_string(), items(tag))).collect()
    }

    fn names(&self) -> Vec<String> {
        self.all().into_iter().map(|(tag, _)| tag).collect()
    }

    /// The rows of the last change, as (word, tag, `to` or the item's name).
    fn rows(&mut self) -> Vec<(String, String, String)> {
        let change = self.last_change();
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let row = |row: &Value| {
            let to = [&row["to"]["untrusted"], &row["name"]["untrusted"]];
            (text(&row["did"]), text(&row["tag"]["untrusted"]), to.map(text).concat())
        };
        change["things"].as_array().expect("rows").iter().map(row).collect()
    }
}

fn row(did: &str, tag: &str, more: &str) -> (String, String, String) {
    (did.to_owned(), tag.to_owned(), more.to_owned())
}

#[test]
fn a_deleted_tag_goes_with_what_is_under_it_and_comes_back() {
    let mut t = Test::new();
    t.user(&[100, 101], "object");
    t.user(&[101, 102], "object.prim");
    t.user(&[103], "object.prim.old");
    t.user(&[104], "style");
    let before = t.all();
    // named with the one above it: that one says it all
    let job = t.asked("tags_delete", delete(&["style", "object.prim", "Object", "object"]));
    let prompt = t.prompt();
    assert_eq!((prompt.action, prompt.count, prompt.words.is_empty()), ("tags_delete", 2, true));
    let told = [("object", 2, 4), ("style", 0, 1)];
    assert_eq!(
        whole(prompt),
        told.map(|(tag, under, items)| (tag.to_owned(), "gone".to_owned(), under, items))
    );
    assert_eq!(t.answer(job).expect("done")["tags_changed"], 4);
    assert!(t.names().is_empty());
    assert_eq!(
        t.rows(),
        [
            row("tag_removed", "object", ""),
            row("untagged", "object", "item 100"),
            row("untagged", "object", "item 101"),
            row("tag_removed", "object.prim", ""),
            row("untagged", "object.prim", "item 101"),
            row("untagged", "object.prim", "item 102"),
            row("tag_removed", "object.prim.old", ""),
            row("untagged", "object.prim.old", "item 103"),
            row("tag_removed", "style", ""),
            row("untagged", "style", "item 104"),
        ]
    );
    let back = t.undo().expect("undone");
    assert_eq!((&back["put_back"], &back["left_as_they_are"]), (&json!(4), &json!(0)));
    assert_eq!(t.all(), before);
    let rows = t.rows();
    assert_eq!(
        (&rows[0], &rows[1]),
        (&row("tag_made", "object", ""), &row("tagged", "object", "item 100"))
    );
}

#[test]
fn renamed_tags_keep_their_items_and_go_back() {
    let mut t = Test::new();
    t.user(&[100], "object.prim");
    t.user(&[101], "object.prim.old");
    let before = t.all();
    let _ = t.world.inventory.tags.take_renames();
    let renames = rename(&[("object.prim", "object.made.mesh"), ("object", "Thing")]);
    let job = t.asked("tags_rename", renames);
    let prompt = t.prompt();
    assert_eq!((prompt.action, prompt.count, prompt.words.is_empty()), ("tags_rename", 2, false));
    let told = [("object.prim", "object|made.mesh", 1, 0), ("object", "|thing", 3, 0)];
    assert_eq!(
        whole(prompt),
        told.map(|(tag, to, under, items)| (tag.to_owned(), to.to_owned(), under, items))
    );
    t.answer(job).expect("done");
    assert_eq!(t.names(), ["thing", "thing.made", "thing.made.mesh", "thing.made.mesh.old"]);
    assert_eq!((t.tags_of(100), t.tags_of(101).len()), (vec!["thing.made.mesh".to_owned()], 1));
    assert_eq!(t.world.inventory.tags.take_renames().len(), 2, "the saved searches follow");
    assert_eq!(
        t.rows(),
        [
            row("tag_made", "object.made", ""),
            row("tag_renamed", "object.prim", "object.made.mesh"),
            row("tag_renamed", "object", "thing"),
        ]
    );
    t.undo().expect("undone");
    assert_eq!(t.all(), before);
    let names = |list: Vec<(TagPath, TagPath)>| list.iter().map(|(from, to)| format!("{from}>{to}")).collect::<Vec<_>>();
    assert_eq!(
        names(t.world.inventory.tags.take_renames()),
        ["thing>object", "object.made.mesh>object.prim"],
        "and come back"
    );
    assert_eq!(
        t.rows(),
        [
            row("tag_renamed", "thing", "object"),
            row("tag_renamed", "object.made.mesh", "object.prim"),
            row("tag_removed", "object.made", ""),
        ]
    );
}

#[test]
fn renames_are_done_in_order_so_two_tags_can_swap() {
    let mut t = Test::new();
    t.user(&[100], "a");
    t.user(&[101], "b");
    let job = t.asked("tags_rename", rename(&[("a", "c"), ("b", "a"), ("c", "b")]));
    // a name of the user's own is not the assistant's word
    let to: Vec<String> = whole(t.prompt()).into_iter().map(|(_, to, ..)| to).collect();
    assert_eq!(to, ["|c", "a|", "b|"]);
    t.answer(job).expect("done");
    assert_eq!((t.tags_of(100), t.tags_of(101)), (vec!["b".to_owned()], vec!["a".to_owned()]));
}

#[test]
fn a_merge_joins_the_items_and_an_undo_parts_them() {
    let mut t = Test::new();
    t.user(&[100, 101], "rustic");
    t.user(&[102], "rustic.garden");
    t.user(&[103], "rustic.barn");
    t.user(&[101, 104], "style.rustic");
    t.user(&[105], "style.rustic.garden");
    let before = t.all();
    let _ = t.world.inventory.tags.take_renames();
    t.core.choose(Choice::SmallChanges, true, Now { instant: t.start, unix: 0 });
    let job = t.asked("tags_merge", merge("rustic", "style.rustic"));
    let prompt = t.prompt();
    assert_eq!((prompt.action, prompt.count, prompt.words.is_empty()), ("tags_merge", 1, true));
    assert_eq!(whole(prompt), [("rustic".to_owned(), "into style.rustic".to_owned(), 2, 4)]);
    t.answer(job).expect("done");
    let expected: [(&str, &[u128]); 4] = [
        ("style", &[]),
        ("style.rustic", &[100, 101, 104]),
        ("style.rustic.barn", &[103]),
        ("style.rustic.garden", &[102, 105]),
    ];
    assert_eq!(t.all(), expected.map(|(tag, items)| (tag.to_owned(), items.to_vec())));
    assert_eq!(t.world.inventory.tags.take_renames().len(), 1);
    assert_eq!(
        t.rows(),
        [
            row("tag_merged", "rustic", "style.rustic"),
            row("tag_removed", "rustic", ""),
            row("untagged", "rustic", "item 100"),
            row("untagged", "rustic", "item 101"),
            row("tag_removed", "rustic.barn", ""),
            row("untagged", "rustic.barn", "item 103"),
            row("tag_removed", "rustic.garden", ""),
            row("untagged", "rustic.garden", "item 102"),
            // (101 had it already)
            row("tagged", "style.rustic", "item 100"),
            row("tag_made", "style.rustic.barn", ""),
        ],
        "the first ten"
    );
    t.undo().expect("undone");
    assert_eq!(t.all(), before);
    assert!(t.world.inventory.tags.take_renames().is_empty(), "the searches are not turned back");
}

#[test]
fn a_tag_can_join_the_one_above_it() {
    let mut t = Test::new();
    t.user(&[100], "a.b");
    t.user(&[101], "a.b.b");
    let before = t.all();
    t.approved("tags_merge", merge("a.b", "a"));
    let expected: [(&str, &[u128]); 2] = [("a", &[100]), ("a.b", &[101])];
    assert_eq!(t.all(), expected.map(|(tag, items)| (tag.to_owned(), items.to_vec())));
    t.undo().expect("undone");
    assert_eq!(t.all(), before);
}

#[test]
fn a_change_of_whole_tags_that_cannot_be_says_why() {
    let mut t = Test::new();
    t.user(&[100], "object.prim.old");
    t.user(&[101], "style.a.b.c.d.e.f");
    let long = ["x".repeat(48), "x".repeat(48), "x".repeat(48), "x".repeat(48)].join(".");
    let mut why = |tool: &str, args: Value| match t.refused(tool, args) {
        Refusal::BadArguments(why) => why,
        other => panic!("{other:?}"),
    };
    assert!(why("tags_rename", rename(&[("object.prim", "style.a")])).contains("tags_merge"));
    for (tool, args, says) in [
        ("tags_delete", delete(&["object", "nothing"]), "tags_list"),
        ("tags_delete", delete(&[""]), "not a tag"),
        ("tags_rename", rename(&[("nothing", "a")]), "tags_list"),
        ("tags_rename", rename(&[("object", "a"), ("object", "b")]), "tags_list"),
        ("tags_rename", rename(&[("object", "not/one")]), "`to`"),
        ("tags_rename", rename(&[("object", "a\u{3164}b")]), "shows nothing"),
        ("tags_rename", rename(&[("object", "object.prim.more")]), "under itself"),
        ("tags_rename", rename(&[("style", "one.two.three")]), "8 levels"),
        ("tags_rename", rename(&[("style", &long)]), "200 characters"),
        ("tags_rename", json!({ "renames": [] }), "renames"),
        ("tags_merge", merge("nothing", "object"), "tags_list"),
        ("tags_merge", merge("object", "nothing"), "tags_rename"),
        ("tags_merge", merge("object", "object.prim"), "under itself"),
        ("tags_merge", merge("style", "object.prim.old"), "8 levels"),
    ] {
        let why = why(tool, args.clone());
        assert!(why.contains(says), "{tool} {args}: {why}");
    }
    let many: Vec<String> = (0..101).map(|n| format!("a{n}")).collect();
    let many: Vec<(&str, &str)> = many.iter().map(|to| ("object", to.as_str())).collect();
    assert!(why("tags_rename", rename(&many)).contains("100"));
    for (tool, args) in [
        ("tags_rename", rename(&[("object", "Object")])),
        ("tags_merge", merge("object", "object")),
    ] {
        assert_eq!(t.refused(tool, args), Refusal::NothingToChange, "{tool}");
    }
    assert_eq!(t.world.inventory.tags.roots().len(), 2, "nothing was changed");
}

#[test]
fn one_rename_that_cannot_be_keeps_all_from_being_made() {
    let mut t = Test::new();
    t.user(&[100], "a");
    t.user(&[101], "b");
    let _ = t.refused("tags_rename", rename(&[("a", "c"), ("b", "c")]));
    assert_eq!(t.names(), ["a", "b"]);
}

#[test]
fn whole_tags_changed_while_the_user_read_are_left() {
    let mut t = Test::new();
    t.user(&[100], "object.prim");
    t.user(&[101], "style");
    let calls = [
        ("tags_delete", delete(&["object"])),
        ("tags_rename", rename(&[("object", "thing")])),
        ("tags_merge", merge("object", "style")),
    ];
    for (n, (tool, args)) in calls.into_iter().enumerate() {
        let job = t.asked(tool, args.clone());
        // a tag under it that the request did not count
        t.user(&[102], &format!("object.new{n}"));
        let before = t.all();
        assert_eq!(t.answer(job), Err(CHANGED), "{tool}");
        assert_eq!(t.all(), before);
        // a change of other tags is no obstacle
        let job = t.asked(tool, args);
        t.user(&[103], &format!("other{n}"));
        t.answer(job).expect("done");
        t.undo().expect("undone");
        let mut after = t.all();
        after.retain(|(tag, _)| *tag != format!("other{n}"));
        assert_eq!(after, before);
    }
}

#[test]
fn a_change_of_whole_tags_is_not_undone_over_the_users() {
    let mut t = Test::new();
    t.user(&[100], "object");
    t.user(&[101], "style");
    t.approved("tags_merge", merge("object", "style"));
    t.user(&[102], "style");
    t.with(|core, viewer, now| core.poll(viewer, now));
    assert!(t.core.can_undo().is_none() && t.core.undo_superseded());
    assert_eq!(t.undo(), Err(Refusal::ChangedSince));
    assert_eq!(t.names(), ["style"]);
    assert!(t.world.inventory.tags.undo());
    t.undo().expect("undone");
    assert_eq!(t.names(), ["object", "style"]);
}

#[test]
fn the_log_does_not_name_a_tag_that_is_on_what_is_not_shared() {
    let mut t = Test::new();
    t.add(300, ROOT, |it| (it.asset_type, it.inv_type) = (3, 3));
    t.user(&[100], "object");
    t.user(&[300], "object.home");
    t.approved("tags_delete", delete(&["object"]));
    let change = t.last_change();
    assert!(!change.to_string().contains("home"), "{change}");
    assert_eq!(
        (&change["things_total"], &change["friends_and_places_left_out"]),
        (&json!(4), &json!(2))
    );
    t.core.choose(Choice::FriendsAndPlaces, true, Now { instant: t.start, unix: 0 });
    assert!(t.last_change().to_string().contains("object.home"));
}

/// Two of the items are in the inventory, one is not and has two of the tags.
#[test]
fn the_log_lists_the_items_that_are_not_in_the_inventory() {
    let missing = Uuid::from_u128(101);
    let calls = [
        ("tags_delete", delete(&["object"]), None),
        ("tags_merge", merge("object", "style"), Some(["style", "style.prim"])),
    ];
    for (tool, args, into) in calls {
        let mut t = Test::new();
        t.user(&[100, 101], "object");
        t.user(&[101], "object.prim");
        t.user(&[102], "style");
        t.world.inventory.items.remove(&missing);
        t.world.inventory.background_idle = true;
        let before = t.all();
        t.approved(tool, args);
        let told = |t: &mut Test, word: &str| -> Vec<String> {
            let change = t.last_change();
            let rows = change["things"].as_array().expect("rows").iter();
            let ours = rows.filter(|row| row["did"] == word && row["id"]["item"] == missing.to_string());
            ours.map(|row| {
                assert!(row["gone"] == true && row.get("name").is_none(), "{row}");
                row["tag"]["untrusted"].as_str().expect("a tag").to_owned()
            })
            .collect()
        };
        assert_eq!(told(&mut t, "untagged"), ["object", "object.prim"], "{tool}");
        assert_eq!(told(&mut t, "tagged"), into.map_or(vec![], |into| into.to_vec()), "{tool}");
        // tags_assign does not know the item: only the undo puts it back
        let (tags, known) = (t.all(), t.world.inventory.items.len());
        assert!(matches!(t.call("tags_assign", on(&["style"], [101])), Reply::Refused(_)));
        assert_eq!((t.all(), t.world.inventory.items.len()), (tags, known));
        t.undo().expect("undone");
        assert_eq!(t.all(), before, "{tool}");
        assert_eq!(told(&mut t, "tagged"), ["object", "object.prim"], "{tool}");
        // once it is loaded, the log is enough
        t.approved("tags_delete", delete(&["object"]));
        t.add(101, ROOT, |_| {});
        t.approved("tags_assign", on(&["object", "object.prim"], [101]));
        assert_eq!(t.tags_of(101), ["object", "object.prim"]);
    }
}

/// What was a landmark is still one once it is gone; while the inventory is
/// not all there, it is only counted. The tag that only landmarks have is not
/// named either.
#[test]
fn the_log_keeps_a_landmark_that_is_not_in_the_inventory_to_itself() {
    for whole in [true, false] {
        let mut t = Test::new();
        for n in [300, 301] {
            t.add(n, ROOT, |it| (it.asset_type, it.inv_type) = (3, 3));
        }
        t.user(&[100], "object");
        t.user(&[300, 301], "object.home");
        t.world.inventory.items.remove(&Uuid::from_u128(300));
        t.world.inventory.background_idle = whole;
        t.approved("tags_delete", delete(&["object"]));
        let change = t.last_change();
        assert!(!change.to_string().contains("home"), "{change}");
        // the tag, and the two that had it
        let left = if whole { (json!(3), json!(null)) } else { (json!(2), json!(1)) };
        assert_eq!(
            (&change["friends_and_places_left_out"], &change["kind_unknown_left_out"]),
            (&left.0, &left.1)
        );
    }
}

/// 300 was a landmark and 101 an object: while the inventory is not all there,
/// nothing tells them apart.
#[test]
fn items_of_an_unknown_kind_are_counted_until_landmarks_are_shared() {
    for (tool, args) in [("tags_delete", delete(&["object"])), ("tags_merge", merge("object", "style"))] {
        for whole in [false, true] {
            let mut t = Test::new();
            t.add(300, ROOT, |it| (it.asset_type, it.inv_type) = (3, 3));
            t.user(&[100, 101, 300], "object");
            t.user(&[102], "style");
            for n in [101, 300] {
                t.world.inventory.items.remove(&Uuid::from_u128(n));
            }
            t.world.inventory.background_idle = whole;
            let job = t.asked(tool, args.clone());
            assert_eq!(t.prompt().tags[0].items, 3, "the request counts them all");
            t.answer(job).expect("done");
            let told = |t: &mut Test| {
                let change = t.last_change();
                let has = |n: u128| change.to_string().contains(&Uuid::from_u128(n).to_string());
                ([100, 101, 300].map(has), change["kind_unknown_left_out"].as_u64().unwrap_or(0))
            };
            // (a merge took each off one tag and put it on another)
            let rows = if tool == "tags_merge" { 2 } else { 1 };
            let expected = if whole {
                ([true, true, false], 0)
            } else {
                ([true, false, false], 2 * rows)
            };
            assert_eq!(told(&mut t), expected, "{tool}");
            t.core.choose(Choice::FriendsAndPlaces, true, Now { instant: t.start, unix: 0 });
            assert_eq!(told(&mut t), ([true; 3], 0), "{tool}");
            t.core.choose(Choice::FriendsAndPlaces, false, Now { instant: t.start, unix: 0 });
            // loaded, the object is told and the landmark is known for one
            t.add(101, ROOT, |_| {});
            t.add(300, ROOT, |it| (it.asset_type, it.inv_type) = (3, 3));
            assert_eq!(told(&mut t), ([true, true, false], 0), "{tool}");
        }
    }
}

/// The same number of items, but one loses another tag too.
#[test]
fn a_delete_that_would_take_more_off_asks_again() {
    let mut t = Test::new();
    t.user(&[100], "object");
    t.user(&[101], "object.prim");
    let job = t.asked("tags_delete", delete(&["object"]));
    t.user(&[100], "object.prim");
    assert_eq!(t.answer(job), Err(CHANGED));
    assert_eq!(t.names(), ["object", "object.prim"]);
}
