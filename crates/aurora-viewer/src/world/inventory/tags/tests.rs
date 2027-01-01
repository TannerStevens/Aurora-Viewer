use super::store::{Read, Store, Timing, encode, parse};
use super::*;
use crate::atomic_file::Published;
use crate::save_retry::Backoff;
use crate::world::inventory::undo::tests_support::fixture;
use aurora_net::inventory::InvItem;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

const LONG: Duration = Duration::from_secs(20);

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn path(text: &str) -> TagPath {
    TagPath::parse(text).expect("a valid path")
}

fn named(name: &str) -> Snapshot {
    Snapshot {
        name: name.into(),
        creator: id(77),
        kind: 6,
    }
}

fn assign(tags: &mut Tags, items: &[u128], tag: &str) {
    let items = items.iter().map(|n| (id(*n), named(&n.to_string()))).collect();
    tags.apply(Change::Assign { items, tag: path(tag) }).expect("assigned");
}

fn rename(tags: &mut Tags, tag: &str, to: &str) -> Result<(), Refused> {
    tags.apply(Change::Rename {
        tag: path(tag),
        to: path(to),
    })
    .map(|_| ())
}

fn count(tags: &Tags) -> usize {
    tags.index.all().len()
}

fn paths(tags: &Tags, ids: &[TagId]) -> Vec<String> {
    ids.iter().map(|tag| tags.path(*tag).to_string()).collect()
}

/// All that is saved, which is all there is but the ids.
fn text(tags: &Tags) -> String {
    String::from_utf8(encode(&tags.index).unwrap()).unwrap()
}

#[test]
fn typed_paths_are_normalized_or_refused_with_a_reason() {
    for (typed, tag) in [
        ("demo", "demo"),
        ("  Object . Prim ", "object.prim"),
        ("Object.*", "object"),
        ("object.", "object"),
        ("very \t old  thing", "very-old-thing"),
        ("a_b-c.2", "a_b-c.2"),
        ("服.ネックレス", "服.ネックレス"),
        // the dot key of a Japanese keyboard, and its wide space
        ("服。アクセサリー．指輪", "服.アクセサリー.指輪"),
        ("夏\u{3000}の 服｡*", "夏-の-服"),
        ("Vêtements.Été", "vêtements.été"),
        ("ŒUVRE.Ça", "œuvre.ça"),
        // a virama and vowel signs, a tone mark, an accent typed apart
        ("हिन्दी", "हिन्दी"),
        ("ที่", "ที่"),
        ("Cafe\u{301}", "cafe\u{301}"),
    ] {
        assert_eq!(TagPath::parse(typed).map(|p| p.to_string()), Ok(tag.to_owned()), "{typed}");
    }
    let long = "a".repeat(path::MAX_SEGMENT + 1);
    let wide = [&long[1..]; 5].join(".");
    for (typed, error) in [
        ("", PathError::Empty),
        (" .* ", PathError::Empty),
        ("a..b", PathError::EmptySegment),
        (".a", PathError::EmptySegment),
        ("a. .b", PathError::EmptySegment),
        ("a*", PathError::BadChar('*')),
        ("a/b", PathError::BadChar('/')),
        ("l'été", PathError::BadChar('\'')),
        ("服、靴", PathError::BadChar('、')),
        ("\u{301}a", PathError::BadChar('\u{301}')),
        (long.as_str(), PathError::SegmentTooLong),
        ("a.b.c.d.e.f.g.h.i", PathError::TooDeep),
        (wide.as_str(), PathError::TooLong),
    ] {
        assert_eq!(TagPath::parse(typed), Err(error), "{typed}");
    }
    assert!(TagPath::parse(&long[1..]).is_ok());
    assert!(TagPath::parse("a.b.c.d.e.f.g.h").is_ok());
}

#[test]
fn a_path_knows_its_place() {
    let necklace = path("clothing.accessory.necklace");
    assert_eq!(necklace.leaf(), "necklace");
    assert_eq!(necklace.parent(), Some(path("clothing.accessory")));
    assert_eq!(path("demo").parent(), None);
    assert_eq!(necklace.segments().count(), 3);
    assert!(necklace.is_or_under(&path("clothing")));
    assert!(necklace.is_or_under(&necklace));
    assert!(!path("clothing-old").is_or_under(&path("clothing")));
    // a tag, what is under it, then the next one
    let mut sorted = [path("a-c"), path("a.b"), path("a")];
    sorted.sort();
    assert_eq!(sorted.map(|p| p.to_string()), ["a", "a.b", "a-c"]);
}

#[test]
fn a_tag_is_made_with_its_ancestors_and_listed_by_name() {
    let mut tags = Tags::memory();
    assert!(tags.ready() && !tags.read_only() && count(&tags) == 0);
    let before = tags.revision();
    assign(&mut tags, &[1, 2, 2], "object.prim");
    assert!(tags.revision() > before);
    assign(&mut tags, &[1], "demo");
    assign(&mut tags, &[1], "object.mesh");
    assert_eq!(count(&tags), 4);
    assert_eq!(paths(&tags, tags.roots()), ["demo", "object"]);
    let object = tags.find(&path("object")).unwrap();
    let prim = tags.find(&path("object.prim")).unwrap();
    assert_eq!(paths(&tags, tags.children(object)), ["object.mesh", "object.prim"]);
    assert_eq!(paths(&tags, tags.of(id(1))), ["demo", "object.mesh", "object.prim"]);
    assert!(tags.of(id(9)).is_empty());
    assert_eq!(tags.index.items(prim).len(), 2);
    assert!(tags.index.items(object).is_empty(), "an item holds the tag it was given only");
    assert_eq!(paths(&tags, &tags.subtree(object)), ["object", "object.mesh", "object.prim"]);
}

#[test]
fn a_branch_counts_each_item_under_it_once() {
    let mut tags = Tags::memory();
    // 1 has two tags of the branch, 4 the branch's own tag and one far below
    assign(&mut tags, &[1, 2], "object.prim");
    assign(&mut tags, &[1, 3], "object.mesh");
    assign(&mut tags, &[4], "object");
    assign(&mut tags, &[4, 5], "object.mesh.rigged.body");
    assign(&mut tags, &[1], "demo");
    tags.apply(Change::Create { tag: path("empty.tag") }).unwrap();
    let totals = |tags: &Tags| {
        let totals = tags.branch_totals();
        let all = tags.index.all();
        assert_eq!(totals.len(), all.len());
        all.into_iter()
            .map(|tag| {
                let held: HashSet<Uuid> = tags.subtree(tag).into_iter().flat_map(|t| tags.index.items(t).clone()).collect();
                assert_eq!(totals[&tag], held.len());
                (tags.path(tag).to_string(), totals[&tag])
            })
            .collect::<Vec<_>>()
    };
    let expected = [
        ("demo", 1),
        ("empty", 0),
        ("empty.tag", 0),
        ("object", 5),
        ("object.mesh", 4),
        ("object.mesh.rigged", 2),
        ("object.mesh.rigged.body", 2),
        ("object.prim", 2),
    ];
    assert_eq!(totals(&tags), expected.map(|(tag, n)| (tag.to_owned(), n)));
    tags.apply(Change::Delete { tag: path("object.mesh") }).unwrap();
    let left = totals(&tags);
    assert!(left.contains(&("object".into(), 3)), "{left:?}");
}

#[test]
fn what_changes_nothing_is_no_step_and_a_refusal_changes_nothing() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1], "a.b.c.d.e.f.g");
    assign(&mut tags, &[1], "x.y");
    let (before, revision) = (text(&tags), tags.revision());
    assign(&mut tags, &[1], "x.y");
    assign(&mut tags, &[], "never-made");
    tags.apply(Change::Unassign {
        items: vec![id(9)],
        tag: path("x.y"),
    })
    .unwrap();
    assert_eq!(rename(&mut tags, "x", "x"), Ok(()));
    assert_eq!(rename(&mut tags, "nothing", "z"), Err(Refused::UnknownTag));
    assert_eq!(rename(&mut tags, "x", "a.b"), Err(Refused::Exists));
    assert_eq!(rename(&mut tags, "x", "x.y.z"), Err(Refused::IntoItself));
    // refused for what is under it, its missing ancestors not made either
    assert_eq!(rename(&mut tags, "a", "m.n.o"), Err(Refused::TooDeep));
    let wide = [&*"w".repeat(path::MAX_SEGMENT); 4].join(".");
    // (four long segments are a valid path, not with six more under it)
    assert_eq!(rename(&mut tags, "a", &wide), Err(Refused::TooLong));
    assert_eq!(tags.apply(Change::Create { tag: path("a.b") }), Err(Refused::Exists));
    assert_eq!(tags.apply(Change::Delete { tag: path("q") }), Err(Refused::UnknownTag));
    assert_eq!((text(&tags), tags.revision()), (before, revision));
    assert!(tags.take_renames().is_empty());
    assert!(tags.undo() && tags.undo());
    assert!(!tags.can_undo() && !tags.undo());
}

/// `tag` made; the step.
fn made(tags: &mut Tags, tag: &str) -> StepId {
    tags.apply(Change::Create { tag: path(tag) }).expect("accepted").expect("a step")
}

#[test]
fn only_a_step_to_undo_has_an_id() {
    let mut tags = Tags::memory();
    let give = |tag: &str| Change::Assign {
        items: vec![(id(1), named("1"))],
        tag: path(tag),
    };
    let first = tags.apply(give("a")).unwrap().expect("a step");
    let second = tags.step(vec![give("b"), give("c")], true).unwrap().expect("a step");
    assert_ne!(first, second);
    assert_eq!(tags.apply(give("a")), Ok(None), "it has it");
    assert_eq!(tags.step(vec![give("a"), give("b")], true), Ok(None));
    assert_eq!(tags.step(Vec::new(), true), Ok(None));
    assert_eq!(tags.step(vec![give("d")], false), Ok(None), "not journalled");
    assert!(tags.find(&path("d")).is_some());
    let merged = tags.merge(&path("a"), &path("b")).unwrap().expect("a step");
    assert_eq!(tags.merge(&path("b"), &path("b")), Ok(None));
    assert!([first, second, merged].iter().all(|step| tags.has_step(*step)));
    assert_eq!(tags.undo_step(merged), StepUndo::Undone);
    assert!(tags.find(&path("a")).is_some());
    // other tags give other ids
    assert!(!tags.has_step(made(&mut Tags::memory(), "a")));
}

#[test]
fn a_step_is_undone_by_its_id_only_while_it_is_the_newest() {
    let mut tags = Tags::memory();
    let mine = made(&mut tags, "mine");
    let before = text(&tags);
    let other = made(&mut tags, "other");
    let (after, revision) = (text(&tags), tags.revision());
    assert_eq!(tags.undo_step(mine), StepUndo::NotNewest);
    assert_eq!((text(&tags), tags.revision(), tags.undo.len()), (after, revision, 2));
    assert_eq!(tags.undo_step(other), StepUndo::Undone);
    assert_eq!(text(&tags), before);
    assert_eq!(tags.undo_step(other), StepUndo::Gone);
    assert!(tags.has_step(mine) && !tags.has_step(other));
    // the user's undo took it
    assert!(tags.undo());
    assert!(!tags.has_step(mine));
    let again = made(&mut tags, "mine");
    assert!(again != mine && again != other, "never given again");
    assert_eq!(tags.undo_step(mine), StepUndo::Gone);
    assert!(tags.find(&path("mine")).is_some());
}

#[test]
fn a_step_too_old_or_that_cannot_be_edited_is_not_undone() {
    let mut tags = Tags::memory();
    let steps: Vec<StepId> = (0..=UNDO).map(|n| made(&mut tags, &format!("t{n}"))).collect();
    assert_eq!(steps.len(), 33);
    assert_eq!(tags.undo_step(steps[0]), StepUndo::Gone);
    assert!(!tags.has_step(steps[0]) && tags.has_step(steps[1]));
    assert_eq!(tags.undo_step(steps[1]), StepUndo::NotNewest);
    assert!(tags.find(&path("t0")).is_some());
    let last = steps[UNDO];
    for (state, refused) in [(State::ReadOnly, Refused::ReadOnly), (State::Loading, Refused::NotReady)] {
        tags.state = state;
        assert_eq!(tags.undo_step(last), StepUndo::Refused(refused));
        assert!(tags.has_step(last));
    }
    tags.state = State::Ready;
    // (what cannot happen: the tag it made is gone without a step)
    tags.step(vec![Change::Delete { tag: path("t32") }], false).unwrap();
    let before = text(&tags);
    assert_eq!(tags.undo_step(last), StepUndo::Refused(Refused::UnknownTag));
    assert!(tags.has_step(last) && text(&tags) == before);
}

#[test]
fn a_step_whose_items_are_forgotten_stays_and_gives_back_the_others() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1, 2], "a");
    let mut off = |items: &[u128]| {
        let items = items.iter().map(|n| id(*n)).collect();
        tags.apply(Change::Unassign { items, tag: path("a") }).unwrap().expect("a step")
    };
    let (one, two) = (off(&[1]), off(&[2]));
    tags.forget(&[id(2)]);
    // nothing left in it: still a step, whose undo changes nothing
    let revision = tags.revision();
    assert!(tags.has_step(two));
    assert_eq!(tags.undo_step(one), StepUndo::NotNewest);
    assert_eq!(tags.undo_step(two), StepUndo::Undone);
    assert!(!tags.has_step(two) && tags.revision() == revision);
    assert_eq!(tags.undo_step(one), StepUndo::Undone);
    assert_eq!(paths(&tags, tags.of(id(1))), ["a"]);
    assert!(tags.of(id(2)).is_empty());
}

#[test]
fn a_rename_moves_what_is_under_it_and_keeps_the_ids() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1], "zoo.cat");
    assign(&mut tags, &[1], "middle");
    let cat = tags.find(&path("zoo.cat")).unwrap();
    let before = text(&tags);
    rename(&mut tags, "zoo", "animal.pet").unwrap();
    assert_eq!(tags.path(cat).as_str(), "animal.pet.cat");
    assert_eq!(tags.find(&path("animal.pet.cat")), Some(cat));
    assert_eq!(tags.find(&path("zoo")), None);
    assert_eq!(paths(&tags, tags.of(id(1))), ["animal.pet.cat", "middle"], "sorted again");
    assert_eq!(paths(&tags, tags.roots()), ["animal", "middle"]);
    assert_eq!(tags.take_renames(), [(path("zoo"), path("animal.pet"))]);
    assert!(tags.take_renames().is_empty());
    assert!(tags.undo());
    assert_eq!(text(&tags), before, "the ancestor made for it is gone too");
    assert_eq!(tags.path(cat).as_str(), "zoo.cat");
    assert_eq!(tags.take_renames(), [(path("animal.pet"), path("zoo"))]);
}

#[test]
fn an_undo_brings_back_a_deleted_subtree_with_its_items() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1, 2], "a.b");
    assign(&mut tags, &[2, 3], "a.b.c");
    assign(&mut tags, &[1], "other");
    tags.apply(Change::Create { tag: path("a.b.empty") }).unwrap();
    let before = text(&tags);
    let old = tags.find(&path("a.b.c")).unwrap();
    tags.apply(Change::Delete { tag: path("a.b") }).unwrap();
    assert_eq!(paths(&tags, tags.of(id(1))), ["other"]);
    assert!(tags.of(id(3)).is_empty());
    assert!(!text(&tags).contains(&id(3).to_string()), "nothing kept of an item without a tag");
    // the id still held names nothing, and one never given neither
    for gone in [old, TagId(9999)] {
        assert!(tags.index.items(gone).is_empty() && tags.children(gone).is_empty() && tags.subtree(gone).is_empty());
        let _ = tags.path(gone);
    }
    assert!(tags.undo());
    assert_eq!(text(&tags), before);
}

#[test]
fn an_undo_takes_back_only_what_the_change_did() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1], "a");
    // the first snapshot stays
    tags.apply(Change::Assign {
        items: vec![(id(1), named("renamed since"))],
        tag: path("b"),
    })
    .unwrap();
    assert!(text(&tags).contains("\"name\":\"1\""));
    let before = text(&tags);
    assign(&mut tags, &[1, 2], "a");
    assert!(tags.undo());
    assert_eq!(text(&tags), before, "item 1 had it already");
    tags.apply(Change::Unassign {
        items: vec![id(1), id(5)],
        tag: path("a"),
    })
    .unwrap();
    assert!(tags.undo());
    assert_eq!(text(&tags), before);
    for n in 0..UNDO as u128 + 5 {
        assign(&mut tags, &[100 + n], "a");
    }
    assert_eq!(std::iter::from_fn(|| tags.undo().then_some(())).count(), UNDO);
}

#[test]
fn tags_are_found_by_glob_and_by_what_is_typed() {
    let mut tags = Tags::memory();
    for tag in [
        "clothing.accessory.necklace",
        "clothing.shirt",
        "necklace",
        "old-clothing",
        "gold.lace",
    ] {
        tags.apply(Change::Create { tag: path(tag) }).unwrap();
    }
    let glob = |pattern: &str| paths(&tags, &tags.glob(pattern));
    assert_eq!(glob("Clothing"), ["clothing"]);
    assert_eq!(
        glob("clothing.*"),
        ["clothing.accessory", "clothing.accessory.necklace", "clothing.shirt"]
    );
    assert_eq!(glob("*.necklace"), ["clothing.accessory.necklace"]);
    assert_eq!(glob("*necklace"), ["clothing.accessory.necklace", "necklace"]);
    assert_eq!(glob("clothing.shir?"), ["clothing.shirt"]);
    assert!(glob("clothingxshirt").is_empty() && glob("clothing[.]shirt").is_empty() && glob(" ").is_empty());
    assert_eq!(glob("*").len(), count(&tags));

    let complete = |typed: &str| paths(&tags, &tags.complete(typed, 10));
    assert_eq!(
        complete("CLOTH"),
        [
            "clothing",
            "clothing.accessory",
            "clothing.accessory.necklace",
            "clothing.shirt",
            "old-clothing"
        ]
    );
    assert_eq!(complete("lace"), ["gold.lace", "clothing.accessory.necklace", "necklace"]);
    assert_eq!(
        complete("clothing.*"),
        ["clothing.accessory", "clothing.accessory.necklace", "clothing.shirt"]
    );
    assert_eq!(complete("old cl"), ["old-clothing"]);
    assert_eq!(tags.complete("", 2).len(), 2);
}

fn describe(tags: &mut Tags, tag: &str, text: &str) {
    tags.apply(Change::Describe {
        tag: path(tag),
        text: text.into(),
    })
    .expect("described");
}

fn link_to(tags: &mut Tags, tag: &str, notecard: Option<u128>) {
    tags.apply(Change::Link {
        tag: path(tag),
        notecard: notecard.map(id),
    })
    .expect("linked");
}

fn note((tag, text, notecard): (&str, &str, u128)) -> (String, String, u128) {
    (tag.into(), text.into(), notecard)
}

/// The tags that have a description or a notecard (0 for none), with both.
fn notes(tags: &Tags) -> Vec<(String, String, u128)> {
    let all = tags.index.all().into_iter();
    all.map(|tag| {
        let notecard = tags.notecard(tag).map_or(0, |id| id.as_u128());
        (tags.path(tag).to_string(), tags.description(tag).to_owned(), notecard)
    })
    .filter(|(_, text, notecard)| !text.is_empty() || *notecard != 0)
    .collect()
}

#[test]
fn a_tag_is_described_in_one_short_paragraph() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1], "a.b");
    let (before, revision) = (text(&tags), tags.revision());
    let say = |text: &str| Change::Describe {
        tag: path("a"),
        text: text.into(),
    };
    describe(&mut tags, "a", "  Things\r\nI \t made,\u{0} \u{3000}mostly ");
    assert_eq!(notes(&tags), [note(("a", "Things I made, mostly", 0))], "not the tag under it");
    assert!(tags.revision() > revision);
    let step = tags.apply(say("Other things")).unwrap().expect("a step");
    // the same, as it is kept
    assert_eq!(tags.apply(say("Other  things\n")), Ok(None));
    let long = "é".repeat(MAX_DESCRIPTION);
    assert_eq!(tags.apply(say(&format!("{long}é"))), Err(Refused::DescriptionTooLong));
    let gone = Change::Describe {
        tag: path("none"),
        text: "x".into(),
    };
    assert_eq!(tags.apply(gone), Err(Refused::UnknownTag));
    assert_eq!(tags.undo_step(step), StepUndo::Undone);
    assert_eq!(notes(&tags), [note(("a", "Things I made, mostly", 0))]);
    describe(&mut tags, "a", &format!(" {long} "));
    assert_eq!(tags.description(tags.roots()[0]), long, "characters, not bytes");
    describe(&mut tags, "a", " \n");
    assert!(notes(&tags).is_empty());
    assert!(tags.undo() && tags.undo() && tags.undo());
    assert_eq!(text(&tags), before);
}

#[test]
fn a_tag_is_linked_to_one_notecard() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1], "a");
    let to = |tag: &str, notecard| Change::Link { tag: path(tag), notecard };
    assert_eq!(tags.apply(to("a", None)), Ok(None));
    assert_eq!(tags.apply(to("a", Some(Uuid::nil()))), Ok(None), "no notecard");
    assert_eq!(tags.apply(to("none", Some(id(70)))), Err(Refused::UnknownTag));
    link_to(&mut tags, "a", Some(70));
    assert_eq!(tags.apply(to("a", Some(id(70)))), Ok(None));
    link_to(&mut tags, "a", Some(71));
    link_to(&mut tags, "a", None);
    for left in [71, 70, 0] {
        assert!(tags.undo());
        assert_eq!(tags.notecard(tags.roots()[0]).map_or(0, |id| id.as_u128()), left);
    }
    // the item it was is no more: the link stays, to be seen as broken
    link_to(&mut tags, "a", Some(1));
    tags.forget(&[id(1)]);
    assert_eq!(notes(&tags), [note(("a", "", 1))]);
}

#[test]
fn notes_follow_a_rename_and_come_back_with_a_deleted_branch() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1], "a.b.c");
    describe(&mut tags, "a", "top");
    describe(&mut tags, "a.b.c", "leaf");
    link_to(&mut tags, "a.b", Some(70));
    link_to(&mut tags, "a.b.c", Some(71));
    rename(&mut tags, "a", "x.y").unwrap();
    let moved = [("x.y", "top", 0), ("x.y.b", "", 70), ("x.y.b.c", "leaf", 71)].map(note);
    assert_eq!(notes(&tags), moved);
    let (before, leaf) = (text(&tags), tags.find(&path("x.y.b.c")).unwrap());
    tags.apply(Change::Delete { tag: path("x") }).unwrap();
    assert!(tags.description(leaf).is_empty() && tags.notecard(leaf).is_none());
    // (even for a tag whose item is gone since)
    tags.forget(&[id(1)]);
    assert!(tags.undo());
    assert_eq!(notes(&tags), moved);
    assert_ne!(text(&tags), before, "the item is not tagged again");
    // a tag made again under that name starts without
    tags.apply(Change::Delete { tag: path("x") }).unwrap();
    assign(&mut tags, &[1], "x.y.b.c");
    assert!(notes(&tags).is_empty());
}

#[test]
fn a_merge_keeps_the_notes_of_the_tag_that_stays() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1], "old.both");
    assign(&mut tags, &[2], "new.both");
    for tag in ["old.text", "old.card", "old.made", "old.made.empty", "new.text", "new.card"] {
        tags.apply(Change::Create { tag: path(tag) }).unwrap();
    }
    for tag in ["both", "text", "card", "made", "made.empty"] {
        describe(&mut tags, &format!("old.{tag}"), &format!("old {tag}"));
        link_to(&mut tags, &format!("old.{tag}"), Some(70));
    }
    describe(&mut tags, "new.both", "new both");
    link_to(&mut tags, "new.both", Some(71));
    describe(&mut tags, "new.text", "new text");
    link_to(&mut tags, "new.card", Some(71));
    let before = text(&tags);
    tags.merge(&path("old"), &path("new")).unwrap();
    assert_eq!(
        notes(&tags),
        [
            ("new.both", "new both", 71),
            // each of the two on its own
            ("new.card", "old card", 71),
            ("new.made", "old made", 70),
            ("new.made.empty", "old made.empty", 70),
            ("new.text", "new text", 70),
        ]
        .map(note)
    );
    assert!(tags.undo());
    assert_eq!(text(&tags), before);

    // into the tag it is under: the names it leaves are not tags that stay
    let mut tags = Tags::memory();
    assign(&mut tags, &[1], "demo.demo.demo");
    describe(&mut tags, "demo.demo", "first");
    describe(&mut tags, "demo.demo.demo", "second");
    tags.merge(&path("demo.demo"), &path("demo")).unwrap();
    assert_eq!(notes(&tags), [("demo", "first", 0), ("demo.demo", "second", 0)].map(note));
}

/// The writer's copy gets the changes only: whatever is done and undone, it
/// must end as the frame's index.
#[test]
fn the_writers_copy_stays_equal_to_the_frames() {
    let names = ["a", "b", "a.b", "a.b.c", "b.a", "c.d.e", "a-b"];
    let mut seed = 0x2545_F491_u64;
    let mut random = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below as u64) as usize
    };
    let mut tags = Tags::memory();
    let mut copy = index::Index::default();
    let mut history = Vec::new();
    let mut undone = 0;
    for step in 0..3000 {
        let tag = path(names[random(names.len())]);
        let items = [id(random(6) as u128 + 1), id(random(6) as u128 + 1)];
        let before = text(&tags);
        if random(4) == 0 && tags.can_undo() {
            // (as `undo` does it, each change sent on)
            let changes = tags.undo.back().unwrap().inverse.clone();
            assert!(tags.undo());
            for change in &changes {
                assert!(copy.apply(change).is_ok(), "step {step}: {change:?}");
            }
            assert_eq!(Some(text(&tags)), history.pop(), "step {step}: undone exactly");
            undone += 1;
        } else {
            let change = match random(7) {
                0 | 1 => Change::Assign {
                    items: items.map(|item| (item, named(&step.to_string()))).to_vec(),
                    tag,
                },
                2 => Change::Unassign {
                    items: items.to_vec(),
                    tag,
                },
                3 => Change::Rename {
                    tag,
                    to: path(names[random(names.len())]),
                },
                4 => Change::Describe {
                    tag,
                    text: ["", "one", " one\n", "two"][random(4)].into(),
                },
                5 => Change::Link {
                    tag,
                    notecard: [None, Some(id(70)), Some(id(71))][random(3)],
                },
                _ => Change::Delete { tag },
            };
            let steps = tags.revision();
            let done = tags.apply(change.clone());
            assert_eq!(copy.apply(&change).is_ok(), done.is_ok());
            if tags.revision() == steps {
                assert_eq!(text(&tags), before, "step {step}: refused or nothing to do");
            } else {
                history.push(before);
            }
        }
        // (the undo forgets the oldest steps)
        if history.len() > UNDO {
            history.remove(0);
        }
        assert_eq!(encode(&copy).unwrap(), encode(&tags.index).unwrap(), "step {step}");
    }
    assert!(undone > 100, "{undone}");
}

#[test]
fn a_step_is_whole_or_nothing_and_one_undo() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1, 2], "a.b");
    assign(&mut tags, &[1], "c");
    let (before, revision, old) = (text(&tags), tags.revision(), tags.find(&path("a.b")).unwrap());
    let delete = Change::Delete { tag: path("a") };
    let give = Change::Assign {
        items: vec![(id(3), named("3"))],
        tag: path("new.one"),
    };
    let refused = Change::Create { tag: path("c") };
    let rename = Change::Rename {
        tag: path("c"),
        to: path("d"),
    };
    let steps = tags.undo.len();
    assert_eq!(
        tags.step(
            vec![delete.clone(), rename.clone(), give.clone(), Change::Create { tag: path("d") }],
            true
        ),
        Err(Refused::Exists)
    );
    assert_eq!(text(&tags), before);
    assert!(tags.revision() > revision, "the tag brought back has another id");
    assert!(!tags.index.contains(old) && tags.find(&path("a.b")).is_some());
    assert!(tags.take_renames().is_empty() && tags.undo.len() == steps);
    // refused at once: nothing to tell
    let revision = tags.revision();
    assert_eq!(tags.step(vec![refused, delete.clone()], true), Err(Refused::Exists));
    assert_eq!(tags.revision(), revision);

    tags.step(vec![delete, rename, give], true).unwrap();
    assert_eq!(tags.take_renames(), [(path("c"), path("d"))]);
    assert_eq!(tags.undo.len(), steps + 1);
    assert!(tags.undo());
    assert_eq!(text(&tags), before, "one undo for the whole");

    // the viewer's own step is no undo
    tags.step(
        vec![Change::Assign {
            items: vec![(id(9), named("9"))],
            tag: path("c"),
        }],
        false,
    )
    .unwrap();
    assert_eq!(tags.undo.len(), steps);
    assert_eq!(tags.of(id(9)).len(), 1);
}

#[test]
fn a_merge_joins_two_branches_and_is_one_undo() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1, 2], "old.shoes");
    assign(&mut tags, &[3], "old.shoes.red");
    assign(&mut tags, &[4], "old");
    tags.apply(Change::Create { tag: path("old.empty") }).unwrap();
    assign(&mut tags, &[2, 5], "clothing.shoes");
    tags.apply(Change::Create {
        tag: path("clothing.empty"),
    })
    .unwrap();
    let before = text(&tags);
    let steps = tags.undo.len();
    tags.merge(&path("old"), &path("clothing")).unwrap();
    assert_eq!(tags.take_renames(), [(path("old"), path("clothing"))]);
    assert!(tags.find(&path("old")).is_none());
    assert_eq!(count(&tags), 4);
    assert_eq!(paths(&tags, tags.of(id(1))), ["clothing.shoes"]);
    assert_eq!(paths(&tags, tags.of(id(2))), ["clothing.shoes"], "it had both");
    assert_eq!(paths(&tags, tags.of(id(3))), ["clothing.shoes.red"]);
    assert_eq!(paths(&tags, tags.of(id(4))), ["clothing"]);
    assert!(text(&tags).contains("\"name\":\"1\""), "the snapshots stay");
    assert_eq!(tags.undo.len(), steps + 1);
    assert!(tags.undo());
    assert_eq!(text(&tags), before);
    assert!(tags.take_renames().is_empty(), "what followed stays");
}

#[test]
fn a_tag_merges_into_the_one_it_is_under() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1], "demo.demo");
    assign(&mut tags, &[2], "demo.demo.demo");
    assign(&mut tags, &[3], "demo.demo.demo.x");
    let before = text(&tags);
    tags.merge(&path("demo.demo"), &path("demo")).unwrap();
    assert_eq!(paths(&tags, tags.of(id(1))), ["demo"]);
    assert_eq!(paths(&tags, tags.of(id(2))), ["demo.demo"]);
    assert_eq!(paths(&tags, tags.of(id(3))), ["demo.demo.x"]);
    assert!(tags.undo());
    assert_eq!(text(&tags), before);
}

#[test]
fn a_merge_refused_changes_nothing() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1], "a.b.c.d");
    assign(&mut tags, &[1], "k.l.m.n.o.p");
    let (before, revision) = (text(&tags), tags.revision());
    let mut merge = |from: &str, to: &str| tags.merge(&path(from), &path(to));
    assert_eq!(merge("a", "a.b"), Err(Refused::IntoItself));
    assert_eq!(merge("none", "a"), Err(Refused::UnknownTag));
    assert_eq!(merge("a", "k.l.m.n.o.p"), Err(Refused::TooDeep));
    assert_eq!(merge("a", "a"), Ok(None));
    assert_eq!((text(&tags), tags.revision()), (before, revision));
    assert!(tags.take_renames().is_empty());
    let mut closed = Tags::from_store(None);
    assert_eq!(closed.merge(&path("a"), &path("b")), Err(Refused::ReadOnly));
}

/// The search asks from its parallel pass.
#[test]
fn the_tags_are_shared_between_threads() {
    fn shared<T: Sync>() {}
    shared::<Tags>();
}

// --- the file

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        Folder(std::env::temp_dir().join(format!("aurora-inventory-tags-{}", Uuid::new_v4())))
    }

    /// In a folder not made yet, like a new account's.
    fn file(&self) -> PathBuf {
        self.0.join("account").join(FILE)
    }

    fn write(&self, text: &str) {
        std::fs::create_dir_all(self.0.join("account")).unwrap();
        std::fs::write(self.file(), text).unwrap();
    }

    fn names(&self) -> Vec<String> {
        let entries = std::fs::read_dir(self.0.join("account")).unwrap();
        let mut names: Vec<_> = entries.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn wait(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + LONG;
    while !done() {
        assert!(Instant::now() < deadline, "waited too long");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn loaded(mut tags: Tags) -> Tags {
    wait(|| tags.poll());
    assert!(tags.ready() && !tags.poll(), "once");
    tags
}

/// Nothing is written before the end but by the exit's last write.
fn slow() -> Timing {
    Timing {
        debounce: LONG * 10,
        last_write: LONG,
        ..Timing::default()
    }
}

fn soon() -> Timing {
    let again = Backoff::new(Duration::from_millis(5), Duration::from_millis(20));
    Timing {
        debounce: Duration::from_millis(5),
        read_again: again,
        write_again: again,
        last_write: LONG,
    }
}

fn open_with(path: &Path, timing: Timing, read: impl FnMut(&Path) -> Published + Send + 'static) -> Tags {
    Tags::from_store(Store::open_with(path.to_owned(), timing, read))
}

#[test]
fn the_tags_survive_a_relog_and_the_file_of_the_login_is_kept_once() {
    let folder = Folder::new();
    let mut tags = open_with(&folder.file(), slow(), crate::atomic_file::read_published);
    assert!(!tags.ready() && !tags.can_undo());
    let before = tags.revision();
    tags = loaded(tags);
    assert!(tags.revision() > before);
    assign(&mut tags, &[1], "a.b");
    let first = text(&tags);
    drop(tags);
    assert_eq!(std::fs::read_to_string(folder.file()).unwrap(), first, "written when dropped");
    assert_eq!(folder.names(), [FILE], "no file at the login, no copy");

    let mut tags = loaded(open_with(&folder.file(), soon(), crate::atomic_file::read_published));
    assert_eq!(text(&tags), first);
    assert!(!tags.can_undo());
    for n in 2..5 {
        assign(&mut tags, &[n], "c");
        let now = text(&tags);
        wait(|| std::fs::read_to_string(folder.file()).is_ok_and(|text| text == now));
    }
    assert_eq!(folder.names(), ["inventory-tags.bak.json", FILE]);
    let kept = std::fs::read_to_string(folder.file().with_extension("bak.json")).unwrap();
    assert_eq!(kept, first, "as the login found it, not as the last write did");
    drop(tags);
}

#[test]
fn nothing_is_edited_until_a_file_held_by_another_program_opens() {
    let folder = Folder::new();
    folder.write(r#"{"version":1,"tags":{"a":[]}}"#);
    let tries = Arc::new(AtomicUsize::new(0));
    let counted = tries.clone();
    let (free, held) = crossbeam_channel::bounded::<()>(1);
    let mut tags = open_with(&folder.file(), soon(), move |path| {
        counted.fetch_add(1, Ordering::SeqCst);
        match held.try_recv() {
            Ok(()) => crate::atomic_file::read_published(path),
            Err(_) => Published::Refused(std::io::ErrorKind::PermissionDenied.into()),
        }
    });
    wait(|| tries.load(Ordering::SeqCst) > 2);
    assert!(!tags.poll() && !tags.ready());
    assert_eq!(tags.apply(Change::Create { tag: path("b") }), Err(Refused::NotReady));
    assert_eq!(folder.names(), [FILE], "neither moved nor replaced");
    free.send(()).unwrap();
    let tags = loaded(tags);
    assert_eq!(paths(&tags, tags.roots()), ["a"]);
}

#[test]
fn a_file_that_is_no_tags_file_is_set_aside() {
    let folder = Folder::new();
    folder.write("{ damaged");
    let mut tags = loaded(Tags::open(folder.file()));
    assert!(count(&tags) == 0 && !tags.read_only());
    let names = folder.names();
    assert!(names.len() == 1 && names[0].starts_with("inventory-tags.unreadable-"), "{names:?}");
    assert_eq!(
        std::fs::read_to_string(folder.0.join("account").join(&names[0])).unwrap(),
        "{ damaged"
    );
    assign(&mut tags, &[1], "a");
    drop(tags);
    assert_eq!(folder.names().len(), 2);
}

#[test]
fn a_file_that_cannot_be_set_aside_is_never_written_over() {
    let folder = Folder::new();
    // (the file read is not there to be moved: the move fails)
    let mut tags = loaded(open_with(&folder.file(), soon(), |_| Published::Bytes(b"{ damaged".to_vec())));
    assert!(tags.read_only());
    assert_eq!(tags.apply(Change::Create { tag: path("a") }), Err(Refused::ReadOnly));
}

#[test]
fn an_entry_not_understood_costs_itself_and_a_copy_is_kept() {
    let folder = Folder::new();
    let file = format!(
        r#"{{"version":1,"tags":{{"Demo":["{}","no id"],"demo":["{}"],"a//b":[],"x.y":[]}},"items":{{"{}":{{"name":"Ring"}}}}}}"#,
        id(1),
        id(2),
        id(1)
    );
    folder.write(&file);
    let tags = loaded(Tags::open(folder.file()));
    assert!(!tags.read_only());
    assert_eq!(paths(&tags, &tags.glob("*")), ["demo", "x", "x.y"], "one tag of the two spellings");
    assert_eq!(tags.index.items(tags.roots()[0]).len(), 2);
    assert!(text(&tags).contains("Ring"));
    let names = folder.names();
    assert!(names.len() == 2 && names[1].starts_with("inventory-tags.unreadable-"), "{names:?}");
    assert_eq!(std::fs::read_to_string(folder.0.join("account").join(&names[1])).unwrap(), file);
}

#[test]
fn a_file_of_a_newer_build_is_only_read() {
    for (file, expected) in [(r#"{"version":3,"tags":{"a.b":[]}}"#, 2), (r#"{"version":3,"labels":[]}"#, 0)] {
        let folder = Folder::new();
        folder.write(file);
        let mut tags = loaded(Tags::open(folder.file()));
        assert!(tags.ready() && tags.read_only());
        assert_eq!(count(&tags), expected);
        assert_eq!(tags.apply(Change::Create { tag: path("c") }), Err(Refused::ReadOnly));
        drop(tags);
        assert_eq!(folder.names(), [FILE]);
        assert_eq!(std::fs::read_to_string(folder.file()).unwrap(), file);
    }
}

#[test]
fn a_file_has_its_notes_and_is_then_of_version_2() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1], "a.b");
    let plain = text(&tags);
    assert!(plain.starts_with(r#"{"version":1,"#) && !plain.contains("notes"), "{plain}");
    describe(&mut tags, "a", "Mine");
    link_to(&mut tags, "a", Some(70));
    link_to(&mut tags, "a.b", Some(71));
    let noted = text(&tags);
    let expected = format!(
        r#""notes":{{"a":{{"text":"Mine","notecard":"{}"}},"a.b":{{"notecard":"{}"}}}}}}"#,
        id(70),
        id(71)
    );
    assert!(noted.starts_with(r#"{"version":2,"#) && noted.ends_with(&expected), "{noted}");
    for file in [&plain, &noted] {
        let read = parse(file.as_bytes()).unwrap();
        assert!(!read.damaged && !read.newer);
        assert_eq!(encode(&read.index).unwrap(), file.as_bytes());
    }
    // written by the thread, and read again
    let folder = Folder::new();
    folder.write(&plain);
    let mut tags = loaded(Tags::open(folder.file()));
    describe(&mut tags, "a", "Mine");
    drop(tags);
    let mut tags = loaded(Tags::open(folder.file()));
    assert!(!tags.read_only());
    assert_eq!(notes(&tags), [note(("a", "Mine", 0))]);
    describe(&mut tags, "a", "");
    drop(tags);
    assert_eq!(
        std::fs::read_to_string(folder.file()).unwrap(),
        plain,
        "a build without notes edits it again"
    );
}

#[test]
fn a_note_not_understood_costs_itself() {
    let read = |text: &str| {
        let file = format!(r#"{{"version":2,"tags":{{"a":[],"b":[]}},"notes":{text}}}"#);
        let Read { index, damaged, .. } = parse(file.as_bytes()).unwrap();
        let mut tags = Tags::memory();
        tags.index = index;
        (notes(&tags), damaged)
    };
    let b = r#""b":{"text":"B"}"#;
    for bad in [
        r#""c":{"text":"no such tag"}"#,
        r#""a//":{"text":"x"}"#,
        r#""a":"text""#,
        r#""a":{"text":3}"#,
        r#""a":{"notecard":"no id"}"#,
        r#""a":{"notecard":7}"#,
    ] {
        assert_eq!(read(&format!("{{{bad},{b}}}")), (vec![note(("b", "B", 0))], true), "{bad}");
    }
    assert_eq!(read("[]"), (Vec::new(), true));
    let nil = Uuid::nil();
    assert_eq!(read(&format!(r#"{{"a":{{"notecard":"{nil}"}}}}"#)), (Vec::new(), false));
    // two spellings of a tag: the first one; a text too long: cut
    let both = r#"{"A":{"text":"one"},"a":{"text":"two","later":1}}"#;
    assert_eq!(read(both), (vec![note(("a", "one", 0))], false));
    let long = "é".repeat(MAX_DESCRIPTION);
    let cut = read(&format!(r#"{{"a":{{"text":"{long}é"}}}}"#));
    assert_eq!(cut, (vec![note(("a", &long, 0))], false));
}

#[test]
fn a_file_without_a_version_or_tags_is_no_tags_file() {
    for file in ["[]", "{}", r#"{"tags":{}}"#, r#"{"version":1}"#, r#"{"version":1,"tags":[]}"#] {
        assert!(parse(file.as_bytes()).is_err(), "{file}");
    }
    assert!(parse(br#"{"version":1,"tags":{}}"#).is_ok_and(|read| !read.damaged));
}

#[test]
fn a_refused_write_is_tried_again() {
    let folder = Folder::new();
    let mut tags = loaded(open_with(&folder.file(), soon(), crate::atomic_file::read_published));
    // a file stands where the account's folder goes
    std::fs::create_dir_all(&folder.0).unwrap();
    std::fs::write(folder.0.join("account"), b"in the way").unwrap();
    assign(&mut tags, &[1], "a");
    std::thread::sleep(Duration::from_millis(40));
    std::fs::remove_file(folder.0.join("account")).unwrap();
    let now = text(&tags);
    wait(|| std::fs::read_to_string(folder.file()).is_ok_and(|text| text == now));
}

/// With no wait before a write, the file is written after every message: one
/// that held a part of a step would show it.
#[test]
fn the_file_never_holds_a_part_of_a_step() {
    let folder = Folder::new();
    let timing = Timing {
        debounce: Duration::ZERO,
        ..soon()
    };
    let mut tags = loaded(open_with(&folder.file(), timing, crate::atomic_file::read_published));
    assign(&mut tags, &[1], "a");
    let mut last = text(&tags);
    wait(|| std::fs::read_to_string(folder.file()).is_ok_and(|text| text == last));
    let (mut from, mut to) = ("a", "b");
    for _ in 0..20 {
        let step = vec![
            Change::Delete { tag: path(from) },
            Change::Assign {
                items: vec![(id(1), named("1"))],
                tag: path(to),
            },
        ];
        tags.step(step, true).unwrap();
        let now = text(&tags);
        wait(|| {
            let Ok(text) = std::fs::read_to_string(folder.file()) else {
                return false;
            };
            assert!(text == last || text == now, "{text}");
            text == now
        });
        last = now;
        std::mem::swap(&mut from, &mut to);
    }
}

#[test]
fn the_frame_does_not_wait_for_a_stalled_disk_and_the_next_reader_does() {
    let folder = Folder::new();
    folder.write(r#"{"version":1,"tags":{"a":[]}}"#);
    let (free, stalled) = crossbeam_channel::bounded::<()>(0);
    let (reading, read) = crossbeam_channel::bounded::<()>(1);
    let first = open_with(
        &folder.file(),
        Timing {
            last_write: Duration::from_millis(20),
            ..soon()
        },
        move |path| {
            let _ = reading.send(());
            let _ = stalled.recv();
            crate::atomic_file::read_published(path)
        },
    );
    read.recv_timeout(LONG).unwrap();
    let asked = Instant::now();
    drop(first);
    assert!(asked.elapsed() < LONG / 2, "left behind");
    // the same file opened again meanwhile
    let mut second = Tags::open(folder.file());
    std::thread::sleep(Duration::from_millis(50));
    assert!(!second.poll(), "not read while the first still has it");
    drop(free);
    assert_eq!(count(&loaded(second)), 1);
}

#[test]
fn without_a_thread_no_tag_is_made_that_would_be_lost() {
    let mut tags = Tags::from_store(None);
    assert!(tags.ready() && tags.read_only() && !tags.poll());
    assert_eq!(tags.apply(Change::Create { tag: path("a") }), Err(Refused::ReadOnly));
}

// --- the inventory

fn link(inv: &mut Inventory, n: u128, target: Uuid, asset_type: i32) -> Uuid {
    inv.items.insert(
        id(n),
        InvItem {
            id: id(n),
            name: "A link".into(),
            asset_type,
            inv_type: 18,
            asset_id: target,
            creator: id(5),
            ..Default::default()
        },
    );
    id(n)
}

#[test]
fn a_link_shows_the_tags_of_its_target_loaded_or_not() {
    let (mut inv, ids) = fixture();
    assert_eq!(subject(&inv, ids.shirt), Some(ids.shirt));
    let to_shirt = link(&mut inv, 900, ids.shirt, 24);
    let unloaded = link(&mut inv, 901, id(4242), 24);
    let chain = link(&mut inv, 902, unloaded, 24);
    assert_eq!(subject(&inv, to_shirt), Some(ids.shirt));
    assert_eq!(subject(&inv, unloaded), Some(id(4242)));
    assert_eq!(subject(&inv, chain), Some(id(4242)));
    // no item to tag
    let to_folder = link(&mut inv, 903, ids.clothes, 25);
    let to_nothing = link(&mut inv, 904, Uuid::nil(), 24);
    let odd = link(&mut inv, 905, ids.clothes, 24);
    link(&mut inv, 906, id(907), 24);
    let circle = link(&mut inv, 907, id(906), 24);
    for id in [ids.clothes, id(4242), Uuid::nil(), to_folder, to_nothing, odd, circle] {
        assert_eq!(subject(&inv, id), None, "{id}");
        assert_eq!(snapshot(&inv, id), None, "{id}");
    }
    let shirt = &inv.items[&ids.shirt];
    let expected = Snapshot {
        name: shirt.name.clone(),
        creator: shirt.creator,
        kind: shirt.inv_type,
    };
    assert_eq!(snapshot(&inv, to_shirt), Some((ids.shirt, expected)));
    let by_link = Snapshot {
        name: "A link".into(),
        creator: Uuid::nil(),
        kind: 18,
    };
    assert_eq!(snapshot(&inv, unloaded), Some((id(4242), by_link)));
}

#[test]
fn an_item_can_be_tagged_itself_or_by_a_link_but_not_in_the_trash() {
    let (mut inv, ids) = fixture();
    let to_shirt = link(&mut inv, 900, ids.shirt, 24);
    let to_hat = link(&mut inv, 901, ids.hat, 24);
    let unloaded = link(&mut inv, 902, id(4242), 24);
    let to_folder = link(&mut inv, 903, ids.clothes, 25);
    let binned = link(&mut inv, 904, ids.shirt, 24);
    for entry in [to_shirt, to_hat, unloaded, to_folder] {
        inv.items.get_mut(&entry).unwrap().parent = ids.objects;
    }
    inv.items.get_mut(&binned).unwrap().parent = ids.trash;
    assert_eq!(taggable(&inv, ids.shirt), Some(ids.shirt));
    assert_eq!(taggable(&inv, to_shirt), Some(ids.shirt));
    assert_eq!(taggable(&inv, unloaded), Some(id(4242)));
    for none in [ids.clothes, to_folder, id(4242), binned] {
        assert_eq!(taggable(&inv, none), None, "{none}");
    }
    // at any depth
    assert_eq!(taggable(&inv, to_hat), Some(ids.hat));
    inv.items.get_mut(&ids.hat).unwrap().parent = ids.trash_sub;
    assert_eq!(taggable(&inv, ids.hat), None);
    assert_eq!(taggable(&inv, to_hat), None, "its target is in the Trash");
}

/// Tags are local: an item of the Library, which cannot be edited, takes them
/// like another.
#[test]
fn a_library_item_can_be_tagged() {
    use crate::world::inventory::undo::tests_support::folder;
    let (mut inv, ids) = fixture();
    let library = id(50);
    folder(&mut inv, library, Uuid::nil(), "Library", 8);
    inv.folders.get_mut(&library).unwrap().library = true;
    inv.items.get_mut(&ids.shirt).unwrap().parent = library;
    assert!(rules::library(&inv, ids.shirt));
    assert_eq!(taggable(&inv, ids.shirt), Some(ids.shirt));
}

#[test]
fn the_demo_seeds_its_tags() {
    let mut inv = Inventory::default();
    crate::world::inventory::demo::seed(&mut inv, id(2));
    assert_eq!(count(&inv.tags), 0, "the other scenarios show none");
    crate::world::inventory::demo::seed_tags(&mut inv);
    assert!(count(&inv.tags) > 5);
    assert!(inv.tags.of(id(8100)).len() > 1);
    let tagged: HashSet<Uuid> = inv
        .tags
        .glob("*")
        .iter()
        .flat_map(|tag| inv.tags.index.items(*tag))
        .copied()
        .collect();
    assert!(!tagged.is_empty() && tagged.iter().all(|item| inv.items.contains_key(item)));
}

fn paste() -> aurora_net::inventory::operations::Mutation {
    aurora_net::inventory::operations::Mutation {
        copies: vec![aurora_net::inventory::operations::CopyItem {
            item: id(30),
            owner: id(2),
            parent: id(21),
            name: String::new(),
        }],
        ..Default::default()
    }
}

fn copy_of(inv: &Inventory, item: Uuid, n: u128) -> InvItem {
    InvItem {
        id: id(n),
        ..inv.items[&item].clone()
    }
}

#[test]
fn the_copies_of_a_paste_take_the_tags_in_one_step() {
    let (mut inv, ids) = fixture();
    let shirt = ids.shirt.as_u128();
    assign(&mut inv.tags, &[shirt], "clothing.shirt");
    assign(&mut inv.tags, &[shirt], "demo");
    assign(&mut inv.tags, &[ids.hat.as_u128()], "demo");
    let to_shirt = link(&mut inv, 900, ids.shirt, 24);
    follow::submitted(&mut inv, id(1), &paste(), true);
    for n in 500..600 {
        let item = copy_of(&inv, ids.shirt, n);
        follow::copied(&mut inv, id(1), ids.shirt, &item);
    }
    // a link's copy is a link, and shows the tags of its target already
    let item = copy_of(&inv, to_shirt, 901);
    follow::copied(&mut inv, id(1), to_shirt, &item);
    inv.tag_follow.ended(id(1));
    assert!(inv.tags.of(id(500)).is_empty(), "not before the end of the frame");
    let (revision, steps) = (inv.tags.revision(), inv.tags.undo.len());
    follow::apply(&mut inv);
    for n in [500, 599] {
        assert_eq!(paths(&inv.tags, inv.tags.of(id(n))), ["clothing.shirt", "demo"]);
    }
    assert!(inv.tags.of(id(901)).is_empty());
    assert_eq!(inv.tags.undo.len(), steps, "no step of the user's");
    let after = inv.tags.revision();
    assert!(after > revision);
    follow::apply(&mut inv);
    assert_eq!(inv.tags.revision(), after, "nothing left to give");
}

#[test]
fn only_a_paste_of_the_inventory_gives_its_tags_and_only_until_it_ends() {
    let (mut inv, ids) = fixture();
    assign(&mut inv.tags, &[ids.shirt.as_u128()], "demo");
    let item = copy_of(&inv, ids.shirt, 500);
    // turned off, the star of a place, an edit without copies
    follow::submitted(&mut inv, id(1), &paste(), false);
    inv.tag_follow.paused = true;
    follow::submitted(&mut inv, id(2), &paste(), true);
    inv.tag_follow.paused = false;
    follow::submitted(&mut inv, id(3), &Default::default(), true);
    // over, whatever its end
    follow::submitted(&mut inv, id(4), &paste(), true);
    inv.tag_follow.ended(id(4));
    for request in 1..=5 {
        follow::copied(&mut inv, id(request), ids.shirt, &item);
    }
    follow::apply(&mut inv);
    assert!(inv.tags.of(id(500)).is_empty());
    // a tag deleted in the meantime stays deleted
    follow::submitted(&mut inv, id(6), &paste(), true);
    follow::copied(&mut inv, id(6), ids.shirt, &item);
    inv.tags.apply(Change::Delete { tag: path("demo") }).unwrap();
    follow::apply(&mut inv);
    assert_eq!(count(&inv.tags), 0);
    // tags that cannot be edited: the paste goes on without them
    assign(&mut inv.tags, &[ids.shirt.as_u128()], "demo");
    follow::copied(&mut inv, id(6), ids.shirt, &item);
    inv.tags.state = State::ReadOnly;
    follow::apply(&mut inv);
    assert!(inv.tags.of(id(500)).is_empty());
}

#[test]
fn an_item_the_server_replaces_keeps_its_tags() {
    let (mut inv, ids) = fixture();
    assign(&mut inv.tags, &[ids.shirt.as_u128()], "a.b");
    assign(&mut inv.tags, &[ids.shirt.as_u128()], "c");
    // (a saved notecard is, and tags are linked to it)
    for (tag, notecard) in [("a", ids.shirt), ("c", ids.shirt), ("a.b", ids.hat)] {
        link_to(&mut inv.tags, tag, Some(notecard.as_u128()));
    }
    let steps = inv.tags.undo.len();
    let item = copy_of(&inv, ids.shirt, 500);
    follow::replaced(&mut inv, ids.shirt, &item);
    assert_eq!(
        notes(&inv.tags),
        [("a", "", 500), ("a.b", "", ids.hat.as_u128()), ("c", "", 500)].map(note)
    );
    assert!(inv.tags.of(ids.shirt).is_empty());
    assert_eq!(paths(&inv.tags, inv.tags.of(id(500))), ["a.b", "c"]);
    assert_eq!(inv.tags.undo.len(), steps);
}

#[test]
fn what_is_deleted_for_good_loses_its_tags_and_no_undo_gives_them_back() {
    use aurora_net::inventory::operations::{Mutation, Operation};
    let (mut inv, ids) = fixture();
    let (shirt, hat) = (ids.shirt.as_u128(), ids.hat.as_u128());
    assign(&mut inv.tags, &[shirt, hat], "demo");
    assign(&mut inv.tags, &[shirt], "only.shirt");
    // a step that took a tag off both, and one that deleted a tag
    inv.tags
        .apply(Change::Unassign {
            items: vec![ids.shirt, ids.hat],
            tag: path("demo"),
        })
        .unwrap();
    inv.tags.apply(Change::Delete { tag: path("only") }).unwrap();
    assign(&mut inv.tags, &[shirt, hat], "kept");
    let steps = inv.tags.undo.len();
    let to_hat = link(&mut inv, 900, ids.hat, 24);

    // the folder of the shirt, and a link to the hat
    let parent = inv.items[&ids.shirt].parent;
    inv.items.get_mut(&ids.hat).unwrap().parent = Uuid::nil();
    let folder = inv.folders.get_mut(&parent).unwrap();
    folder.items = vec![ids.shirt];
    let change = Mutation {
        operations: vec![
            Operation::Delete { id: parent, folder: true },
            Operation::Delete { id: to_hat, folder: false },
        ],
        ..Default::default()
    };
    // refused: nothing is forgotten
    follow::submitted(&mut inv, id(1), &change, true);
    assert!(inv.tag_follow.ended(id(1)).contains(&ids.shirt));
    assert_eq!(paths(&inv.tags, inv.tags.of(ids.shirt)), ["kept"]);
    // done, but still there
    follow::submitted(&mut inv, id(2), &change, true);
    let items = inv.tag_follow.ended(id(2));
    follow::purged(&mut inv, items);
    assert_eq!(paths(&inv.tags, inv.tags.of(ids.shirt)), ["kept"]);
    // done
    follow::submitted(&mut inv, id(3), &change, true);
    inv.remove(&[parent, to_hat]);
    let items = inv.tag_follow.ended(id(3));
    follow::purged(&mut inv, items);
    assert!(inv.tags.of(ids.shirt).is_empty());
    assert_eq!(paths(&inv.tags, inv.tags.of(ids.hat)), ["kept"], "only its link is deleted");
    assert_eq!(inv.tags.undo.len(), steps);

    // the undos bring back the hat's tags and the empty tags, not the shirt's
    while inv.tags.undo() {}
    assert!(inv.tags.of(ids.shirt).is_empty());
    assign(&mut inv.tags, &[shirt], "x");
    inv.tags.apply(Change::Delete { tag: path("x") }).unwrap();
    inv.tags.forget(&[ids.shirt]);
    assert!(inv.tags.undo());
    assert!(inv.tags.find(&path("x")).is_some_and(|tag| inv.tags.index.items(tag).is_empty()));
}

fn lost_ids(inv: &Inventory) -> Option<Vec<Uuid>> {
    match lost::lost(inv) {
        lost::Found::Unknown => None,
        lost::Found::Items(lost) => Some(lost.into_iter().map(|lost| lost.id).collect()),
    }
}

#[test]
fn an_item_is_lost_only_when_the_whole_inventory_was_read() {
    use crate::world::inventory::FetchState;
    let (mut inv, ids) = fixture();
    for folder in inv.folders.values_mut() {
        folder.state = FetchState::Fetched;
    }
    assign(&mut inv.tags, &[ids.shirt.as_u128()], "demo");
    assert_eq!(lost_ids(&inv), Some(vec![]), "none is missing: nothing to wait for");
    inv.tags
        .apply(Change::Assign {
            items: vec![(id(700), named("b")), (id(701), named("A")), (id(702), named("linked"))],
            tag: path("gone.tag"),
        })
        .unwrap();
    assert_eq!(lost_ids(&inv), None, "still loading");
    inv.set_background_idle(true);
    link(&mut inv, 900, id(702), 24);
    assert_eq!(
        lost_ids(&inv),
        Some(vec![id(701), id(700)]),
        "by name, without the one a link names"
    );

    // what may still hold them
    for state in [FetchState::Unknown, FetchState::Fetching, FetchState::Failed] {
        inv.folders.get_mut(&ids.objects).unwrap().state = state;
        assert_eq!(lost_ids(&inv), None);
        // the listings are never read by themselves
        let kind = std::mem::replace(
            &mut inv.folders.get_mut(&ids.objects).unwrap().info.type_default,
            crate::world::inventory::background::MARKETPLACE_LISTINGS,
        );
        assert!(lost_ids(&inv).is_some());
        inv.folders.get_mut(&ids.objects).unwrap().info.type_default = kind;
    }
    inv.folders.get_mut(&ids.objects).unwrap().state = FetchState::Fetched;
    inv.too_big.insert(id(1000));
    assert_eq!(lost_ids(&inv), None);
    inv.too_big.clear();
    inv.retrying_folders.insert(id(1000));
    assert_eq!(lost_ids(&inv), None);
}

#[test]
fn the_steps_made_since_one_are_known_while_it_can_be_undone() {
    let mut tags = Tags::memory();
    let mut create = |tag: &str| {
        let change = Change::Create { tag: path(tag) };
        tags.step(vec![change], true).expect("made").expect("a step")
    };
    let (first, second, third) = (create("a"), create("b"), create("c"));
    let since = |tags: &Tags, id| tags.steps_since(id).map(Iterator::collect::<Vec<_>>);
    assert_eq!(since(&tags, first), Some(vec![second, third]));
    assert_eq!(since(&tags, third), Some(vec![]));
    assert_eq!(tags.undo_step(third), StepUndo::Undone);
    assert_eq!((since(&tags, first), since(&tags, third)), (Some(vec![second]), None));
}

#[test]
fn a_tag_lists_the_items_it_is_on_itself() {
    let mut tags = Tags::memory();
    assign(&mut tags, &[1, 2], "object");
    assign(&mut tags, &[2, 3], "object.prim");
    let on = |tags: &Tags, tag: &str| tags.items(tags.find(&path(tag)).expect("a tag")).clone();
    assert_eq!(on(&tags, "object"), HashSet::from([id(1), id(2)]));
    assert_eq!(on(&tags, "object.prim"), HashSet::from([id(2), id(3)]));
    // no inventory was asked for those; only a forgotten item leaves
    tags.forget(&[id(2)]);
    assert_eq!(on(&tags, "object"), HashSet::from([id(1)]));
}
