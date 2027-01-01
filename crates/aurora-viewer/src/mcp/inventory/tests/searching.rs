//! The query language: how it is read, what each rule and each relation
//! finds, and how it is told back.

use super::*;
use aurora_mcp::result_set::ResultSets;

const DEMOS: Uuid = Uuid::from_u128(5);
const OLD: Uuid = Uuid::from_u128(6);

type Sets = Vec<(String, ResultSet)>;

/// Clothes / Demos / Old, one in the other.
fn nested() -> Inventory {
    let mut inv = inventory();
    folder(&mut inv, DEMOS, CLOTHES, "Demos", -1);
    folder(&mut inv, OLD, DEMOS, "Old", -1);
    inv
}

/// A set as the core keeps it and hands it on.
fn set(kind: EntityKind, ids: &[u128]) -> ResultSet {
    let mut sets = ResultSets::default();
    let found = Found {
        kind,
        ids: ids.iter().copied().map(Uuid::from_u128).collect(),
        query: Vec::new(),
    };
    let (handle, ..) = sets.keep(found, std::time::Instant::now()).expect("kept");
    sets.get(&handle).expect("the set")
}

fn run(inv: &Inventory, args: Value, sets: &Sets, shared: bool) -> Answered {
    let worn = HashSet::from([Uuid::from_u128(10)]);
    let search = Search::read(&args, 2_000_000, sets, Ok(&inv.tags)).unwrap_or_else(|why| panic!("{args}: {why:?}"));
    look(inv, &worn, shared).search(&search, 2_000_000).expect("search")
}

/// What `where` finds, by name.
fn found(inv: &Inventory, tree: Value) -> Vec<u128> {
    ids(&run(inv, json!({ "where": tree }), &Sets::new(), false))
}

fn folders(inv: &Inventory, tree: Value) -> Vec<u128> {
    ids(&run(inv, json!({ "where": tree, "folders": true }), &Sets::new(), false))
}

/// The node refused, and why.
fn refused(args: Value, sets: &Sets) -> (u16, &'static str) {
    match Search::read(&args, 2_000_000, sets, NO_TAGS) {
        Err(Refusal::BadNode(node, why)) => (node, why),
        other => panic!("{args}: {other:?}"),
    }
}

const NONE: [u128; 0] = [];

#[test]
fn a_text_is_taken_as_given() {
    let mut inv = inventory();
    item(&mut inv, 10, ROOT, "demo hat", |_| {});
    item(&mut inv, 11, ROOT, "demolition", |_| {});
    let flat = |text: &str| ids(&search(&inv, json!({ "text": text })));
    assert_eq!(flat("demo"), [10, 11]);
    assert_eq!(flat("demo "), [10]);
    assert_eq!(found(&inv, json!({ "name": { "contains": "demo " } })), [10]);
}

#[test]
fn every_operator_matches_as_it_is_named() {
    let mut inv = inventory();
    item(&mut inv, 10, ROOT, "[DEMO] Red Hat v1.2", |it| it.desc = "Silk".into());
    item(&mut inv, 11, CLOTHES, "demolition 4", |_| {});
    for (rule, expected) in [
        (json!({ "name": { "contains": "DEMO" } }), vec![10, 11]),
        (json!({ "name": { "word": "demo" } }), vec![10]),
        (json!({ "name": { "starts_with": "demo" } }), vec![11]),
        (json!({ "name": { "ends_with": "1.2" } }), vec![10]),
        (json!({ "name": { "pattern": "*red ?at*" } }), vec![10]),
        (json!({ "name": { "pattern": "red hat" } }), vec![]),
        (json!({ "name": { "ends_in_number": true } }), vec![10, 11]),
        (json!({ "name": { "ends_in_number": "demolition" } }), vec![11]),
        (json!({ "name": { "has_version": true } }), vec![10]),
        (json!({ "name": { "has_version": "blue" } }), vec![]),
        (json!({ "description": { "word": "silk" } }), vec![10]),
        (json!({ "folder_name": { "word": "clothes" } }), vec![11]),
        (json!({ "id": Uuid::from_u128(11).to_string() }), vec![11]),
    ] {
        assert_eq!(found(&inv, rule.clone()), expected, "{rule}");
    }
}

#[test]
fn facts_are_rules_too() {
    let mut inv = inventory();
    let original = item(&mut inv, 10, ROOT, "a", |it| it.owner_mask = COPY);
    item(&mut inv, 11, ROOT, "b", |it| {
        it.inv_type = 0;
        it.created_at = 1_990_000;
    });
    item(&mut inv, 12, ROOT, "c", |it| (it.asset_type, it.asset_id) = (24, original));
    item(&mut inv, 13, ROOT, "d", |it| {
        it.flags = crate::ui::inventory::OBJECT_HAS_MULTIPLE_ITEMS
    });
    for (rule, expected) in [
        (json!({ "type": ["texture", "sound"] }), vec![11]),
        (json!({ "rights": ["copy", "modify"] }), vec![11, 13]),
        (json!({ "worn": true }), vec![10]),
        (json!({ "worn": false }), vec![11, 13]),
        (json!({ "coalesced": true }), vec![13]),
        (json!({ "newer_than_days": 2 }), vec![11]),
        (json!({ "older_than_days": 2 }), vec![10, 13]),
        // a rule on links lets them in
        (json!({ "link": true }), vec![12]),
        (json!({ "link": false }), vec![10, 11, 13]),
    ] {
        assert_eq!(found(&inv, rule.clone()), expected, "{rule}");
    }
}

/// Items 10 to 13 tagged `object`, `object.prim`, `fit.maitreya.petite` and
/// not at all; 14, a landmark, tagged `places` beside 13.
fn tagged() -> Inventory {
    use crate::world::inventory::tags::{Change, TagPath, snapshot};
    let mut inv = nested();
    for (n, parent, tag) in [
        (10, ROOT, "object"),
        (11, CLOTHES, "object.prim"),
        (12, CLOTHES, "fit.maitreya.petite"),
        (13, DEMOS, ""),
        (14, DEMOS, "places"),
    ] {
        let id = item(&mut inv, n, parent, &format!("item {n}"), |it| {
            if n == 14 {
                (it.asset_type, it.inv_type) = (3, 3);
            }
        });
        if let Ok(tag) = TagPath::parse(tag) {
            let items = vec![snapshot(&inv, id).expect("can be tagged")];
            inv.tags.apply(Change::Assign { items, tag }).expect("tagged");
        }
    }
    inv
}

#[test]
fn a_tag_is_a_rule() {
    let inv = tagged();
    for (rule, expected) in [
        (json!({ "tag": "object" }), vec![10, 11]),
        (json!({ "tag": "Object.Prim" }), vec![11]),
        (json!({ "tag": { "own": "object" } }), vec![10]),
        (json!({ "tag": { "pattern": "fit.*.petite" } }), vec![12]),
        (json!({ "tag": "object.p?im" }), vec![11]),
        (json!({ "tagged": true }), vec![10, 11, 12]),
        (json!({ "tagged": false }), vec![13]),
        (json!({ "not": { "tag": "object" } }), vec![12, 13]),
        (
            json!({ "any": [{ "tag": { "own": "object" } }, { "tagged": false }] }),
            vec![10, 13],
        ),
        // around the item
        (json!({ "beside": { "tag": "fit" } }), vec![11]),
        (
            json!({ "all": [{ "tag": "object" }, { "not": { "beside": { "tagged": true } } }] }),
            vec![10],
        ),
        // and never of what is not shared
        (json!({ "beside": { "tag": "places" } }), vec![]),
    ] {
        assert_eq!(found(&inv, rule.clone()), expected, "{rule}");
    }
    // the flat arguments are the same rules
    let flat = |args: Value| ids(&run(&inv, args, &Sets::new(), false));
    assert_eq!(flat(json!({ "tag": "object", "text": "11" })), [11]);
    assert_eq!(flat(json!({ "tag": "*.petite" })), [12]);
    assert_eq!(flat(json!({ "tagged": false })), [13]);
    assert_eq!(flat(json!({ "tag": "object", "where": { "tag": { "own": "object" } } })), [10]);
}

/// Left out, it would find nothing, and everything under a `not`.
#[test]
fn a_tag_that_does_not_exist_is_refused() {
    let inv = tagged();
    let read = |args: &Value, tags| Search::read(args, 2_000_000, &[], tags).map(|_| ());
    for (tree, node, says) in [
        (json!({ "not": { "tag": "hats" } }), 2, "no such tag"),
        (
            json!({ "all": [{ "tag": "object" }, { "tag": { "own": "obj" } }] }),
            3,
            "no such tag",
        ),
        (json!({ "beside": { "tag": { "pattern": "*.ring" } } }), 2, "matches this pattern"),
        (json!({ "tag": { "pattern": " " } }), 1, "nothing but spaces"),
        (json!({ "tag": "" }), 1, "not the path of a tag"),
        (json!({ "tag": { "own": "object*" } }), 1, "not the path of a tag"),
        (json!({ "tag": { "contains": "obj" } }), 1, "`tag` takes"),
        (json!({ "tag": ["object"] }), 1, "`tag` takes"),
        (json!({ "tagged": "yes" }), 1, "true or false"),
    ] {
        match read(&json!({ "where": tree }), Ok(&inv.tags)) {
            Err(Refusal::BadNode(at, why)) => assert!(at == node && why.contains(says), "{tree}: {at} {why}"),
            other => panic!("{tree}: {other:?}"),
        }
    }
    for args in [json!({ "tag": "hats" }), json!({ "tag": "*.ring" }), json!({ "tag": 3 })] {
        assert!(matches!(read(&args, Ok(&inv.tags)), Err(Refusal::BadArguments(_))), "{args}");
    }
    // folders have none
    for args in [
        json!({ "folders": true, "where": { "tagged": false } }),
        json!({ "folders": true, "where": { "inside": { "tag": "object" } } }),
    ] {
        assert!(matches!(read(&args, Ok(&inv.tags)), Err(Refusal::BadNode(..))), "{args}");
    }
    assert!(matches!(
        read(&json!({ "folders": true, "tag": "object" }), Ok(&inv.tags)),
        Err(Refusal::BadArguments(_))
    ));
    // turned off, or not loaded: the reason is that one, wherever the rule is
    let off = Refusal::Tool("off");
    for args in [
        json!({ "tag": "object" }),
        json!({ "tagged": false }),
        json!({ "where": { "not": { "tag": "object" } } }),
        json!({ "where": { "beside": { "tagged": true } } }),
    ] {
        assert_eq!(read(&args, Err(off)), Err(off), "{args}");
    }
    assert_eq!(read(&json!({ "text": "hat" }), Err(off)), Ok(()));
}

#[test]
fn a_tag_rule_is_told_back() {
    let inv = tagged();
    let tree = json!({ "all": [
        { "tag": "Object" },
        { "not": { "tag": { "own": "object.prim" } } },
        { "tag": { "pattern": "obj*" } },
        { "tagged": true },
    ] });
    let search = Search::read(&json!({ "where": tree }), 2_000_000, &[], Ok(&inv.tags)).expect("arguments");
    let said = |line: &Condition| (line.field, line.how, line.depth, line.value.clone());
    let words = |text: &str| ConditionValue::Words(text.into());
    assert_eq!(
        search.conditions.iter().map(said).collect::<Vec<_>>(),
        [
            ("tag", "branch", 0, words("object")),
            ("not", "", 0, ConditionValue::Bare),
            ("tag", "own", 1, words("object.prim")),
            ("tag", "pattern", 0, words("obj*")),
            ("tagged", "", 0, ConditionValue::Label("yes")),
        ]
    );
    let ran = Output::Map(vec![(
        "all",
        Output::List(vec![
            Output::Map(vec![("tag", Output::Asked("object".into()))]),
            Output::Map(vec![(
                "not",
                Output::Map(vec![("tag", Output::Map(vec![("own", Output::Asked("object.prim".into()))]))]),
            )]),
            Output::Map(vec![("tag", Output::Map(vec![("pattern", Output::Asked("obj*".into()))]))]),
            Output::Map(vec![("tagged", Output::Bool(true))]),
        ]),
    )]);
    assert_eq!(search.tree.expect("a tree").ran(), ran);
}

#[test]
fn groups_join_and_the_flat_arguments_join_them() {
    let mut inv = inventory();
    item(&mut inv, 10, ROOT, "red hat", |_| {});
    item(&mut inv, 11, ROOT, "red shoe", |_| {});
    item(&mut inv, 12, ROOT, "blue hat", |it| it.inv_type = 0);
    let has = |text: &str| json!({ "name": { "contains": text } });
    assert_eq!(found(&inv, json!({ "all": [has("red"), has("hat")] })), [10]);
    assert_eq!(found(&inv, json!({ "any": [has("shoe"), has("blue")] })), [12, 11]);
    assert_eq!(found(&inv, json!({ "not": { "any": [has("shoe"), has("blue")] } })), [10]);
    let both = json!({ "text": "hat", "where": { "any": [has("red"), has("blue")] }, "types": ["texture"] });
    assert_eq!(ids(&run(&inv, both, &Sets::new(), false)), [12]);
}

#[test]
fn what_is_not_understood_is_refused_by_its_node() {
    let rule = || json!({ "name": { "contains": "a" } });
    let none = Sets::new();
    for (node, tree) in [
        (1, json!("demo")),
        (1, json!([])),
        (1, json!({})),
        (1, json!({ "name": { "contains": "a" }, "worn": true })),
        (1, json!({ "name": { "contains": "a" }, "depth": "any" })),
        (1, json!({ "depth": "any" })),
        (1, json!({ "creator": { "contains": "a" } })),
        (1, json!({ "creator": "a" })),
        (1, json!({ "name": "a" })),
        (1, json!({ "name": {} })),
        (1, json!({ "name": { "contains": "a", "word": "b" } })),
        (1, json!({ "name": { "regex": "a" } })),
        (1, json!({ "name": { "contains": true } })),
        (1, json!({ "name": { "has_version": false } })),
        (1, json!({ "name": { "contains": "x".repeat(MAX_TEXT + 1) } })),
        (1, json!({ "all": [] })),
        (1, json!({ "any": {} })),
        (1, json!({ "type": [] })),
        (1, json!({ "type": ["spaceship"] })),
        (1, json!({ "rights": "copy" })),
        (1, json!({ "worn": "yes" })),
        (1, json!({ "link": null })),
        (1, json!({ "newer_than_days": 0 })),
        (1, json!({ "older_than_days": null })),
        (1, json!({ "id": "hat" })),
        (1, json!({ "id": null })),
        (1, json!({ "named_as_folder": true })),
        (1, json!({ "inside": rule(), "depth": "deep" })),
        (1, json!({ "in_set": 1 })),
        (1, json!({ "in_set": "s1" })),
        // counted in the order they are written
        (3, json!({ "all": [rule(), { "name": { "word": " " } }] })),
        (
            5,
            json!({ "all": [{ "not": rule() }, { "any": [{ "name": { "contains": "" } }] }] }),
        ),
        // a relation holds no other, in a group either
        (2, json!({ "beside": { "beside": rule() } })),
        (3, json!({ "beside": { "not": { "in_set": "s1" } } })),
        (2, json!({ "inside": { "named_as_folder": "either" } })),
        // and the folders around are not items
        (2, json!({ "inside": { "worn": true } })),
        (3, json!({ "inside": { "not": { "description": { "contains": "a" } } } })),
    ] {
        assert_eq!(refused(json!({ "where": tree }), &none).0, node, "{tree}");
    }
}

#[test]
fn a_tree_has_room_but_not_without_end() {
    let rule = || json!({ "worn": true });
    let wide = |count: usize| json!({ "where": { "any": vec![rule(); count] } });
    assert!(Search::read(&wide(63), 0, &[], NO_TAGS).is_ok());
    assert_eq!(refused(wide(64), &Sets::new()).0, 65);
    let deep = |levels: usize| json!({ "where": (1..levels).fold(rule(), |node, _| json!({ "not": node })) });
    assert!(Search::read(&deep(8), 0, &[], NO_TAGS).is_ok());
    assert_eq!(refused(deep(9), &Sets::new()).0, 9);
}

#[test]
fn beside_looks_at_the_others_in_the_folder() {
    let mut inv = nested();
    item(&mut inv, 10, CLOTHES, "Hat for Jake", |_| {});
    item(&mut inv, 11, CLOTHES, "Shoes", |_| {});
    item(&mut inv, 12, ROOT, "Jake alone", |_| {});
    item(&mut inv, 13, DEMOS, "jake one", |_| {});
    item(&mut inv, 14, DEMOS, "jake two", |_| {});
    let jake = || json!({ "name": { "word": "jake" } });
    let beside = json!({ "beside": jake() });
    assert_eq!(found(&inv, beside.clone()), [13, 14, 11], "never itself, and not the folders under");
    assert_eq!(found(&inv, json!({ "all": [beside.clone(), { "not": jake() }] })), [11]);
    assert_eq!(found(&inv, json!({ "not": beside.clone() })), [10, 12]);
    // folders next to such an item
    assert_eq!(folders(&inv, beside), [2, 5, 6]);
}

#[test]
fn inside_looks_at_the_folders_around() {
    let mut inv = nested();
    item(&mut inv, 10, ROOT, "a", |_| {});
    item(&mut inv, 11, DEMOS, "b", |_| {});
    item(&mut inv, 12, OLD, "c", |_| {});
    let demos = || json!({ "name": { "word": "demos" } });
    assert_eq!(found(&inv, json!({ "inside": demos() })), [11, 12], "at any depth unless said");
    assert_eq!(found(&inv, json!({ "inside": demos(), "depth": "any" })), [11, 12]);
    assert_eq!(found(&inv, json!({ "inside": demos(), "depth": "direct" })), [11]);
    assert_eq!(found(&inv, json!({ "not": { "inside": demos() } })), [10]);
    assert_eq!(found(&inv, json!({ "inside": { "id": OLD.to_string() } })), [12]);
    assert_eq!(found(&inv, json!({ "inside": { "folder_name": { "word": "demos" } } })), [12]);
    // a folder is not inside itself
    assert_eq!(folders(&inv, json!({ "inside": demos() })), [6]);
    // the folder the search starts from counts, those above it do not
    let from = |folder: Uuid| json!({ "folder": folder.to_string(), "where": { "inside": demos() } });
    let none = Sets::new();
    assert_eq!(ids(&run(&inv, from(DEMOS), &none, false)), [11, 12]);
    assert_eq!(ids(&run(&inv, from(OLD), &none, false)), NONE);
}

#[test]
fn a_name_is_looked_for_among_the_folders() {
    let mut inv = nested();
    item(&mut inv, 10, DEMOS, " DEMOS ", |_| {});
    item(&mut inv, 11, OLD, "Demos", |_| {});
    item(&mut inv, 12, ROOT, "demos", |_| {});
    item(&mut inv, 13, ROOT, "demo", |_| {});
    let named = |place: &str| json!({ "named_as_folder": place });
    assert_eq!(found(&inv, named("inside")), [10, 11]);
    assert_eq!(found(&inv, named("outside")), [12]);
    assert_eq!(found(&inv, named("either")), [10, 11, 12]);
    // a folder has its own name, which is not another's
    assert_eq!(folders(&inv, named("either")), NONE);
    folder(&mut inv, Uuid::from_u128(7), DEMOS, "demos", -1);
    assert_eq!(folders(&inv, named("inside")), [7]);
    assert_eq!(folders(&inv, named("outside")), [5]);
    assert_eq!(folders(&inv, named("either")), [5, 7]);
    // in a folder that has no name there is none to share
    folder(&mut inv, Uuid::from_u128(8), ROOT, "", -1);
    item(&mut inv, 14, ROOT, " ", |_| {});
    assert_eq!(found(&inv, named("either")), [10, 11, 12]);
}

#[test]
fn sets_join_cross_and_subtract() {
    let mut inv = inventory();
    for n in 10..15 {
        item(&mut inv, n, ROOT, &format!("item {n}"), |_| {});
    }
    let sets = vec![
        ("s1".to_owned(), set(EntityKind::Item, &[10, 11, 12, 99])),
        ("s2".to_owned(), set(EntityKind::Item, &[12, 13])),
        ("s3".to_owned(), set(EntityKind::Folder, &[2])),
    ];
    let of = |tree| ids(&run(&inv, json!({ "where": tree }), &sets, false));
    let (one, two) = (|| json!({ "in_set": "s1" }), || json!({ "in_set": "s2" }));
    assert_eq!(of(json!({ "any": [one(), two()] })), [10, 11, 12, 13], "99 is gone");
    assert_eq!(of(json!({ "all": [one(), two()] })), [12]);
    assert_eq!(of(json!({ "all": [one(), { "not": two() }] })), [10, 11]);
    // a set of folders narrows a search of folders, and nothing else
    let folders = |set: &str| json!({ "folders": true, "where": { "in_set": set } });
    assert_eq!(ids(&run(&inv, folders("s3"), &sets, false)), [2]);
    assert_eq!(refused(folders("s1"), &sets).0, 1);
    assert_eq!(refused(json!({ "where": { "all": [one(), { "in_set": "s3" }] } }), &sets).0, 3);
}

#[test]
fn relations_look_where_the_search_looks() {
    let mut inv = nested();
    let original = item(&mut inv, 10, ROOT, "hat", |_| {});
    item(&mut inv, 11, ROOT, "jake link", |it| (it.asset_type, it.asset_id) = (24, original));
    item(&mut inv, 12, BIN, "jake", |_| {});
    item(&mut inv, 13, BIN, "shoe", |_| {});
    folder(&mut inv, Uuid::from_u128(7), BIN, "Hat", -1);
    folder(&mut inv, Uuid::from_u128(8), LIBRARY, "shoe", -1);
    item(&mut inv, 14, LIBRARY, "jake", |_| {});
    item(&mut inv, 15, LIBRARY, "coat", |_| {});
    let with = |tree: Value, more: Value| {
        let mut args = json!({ "where": tree });
        for (key, value) in more.as_object().into_iter().flatten() {
            args[key] = value.clone();
        }
        ids(&run(&inv, args, &Sets::new(), false))
    };
    let beside = || json!({ "beside": { "name": { "contains": "jake" } } });
    assert_eq!(with(beside(), json!({})), NONE, "a link, the Trash, the Library");
    assert_eq!(with(beside(), json!({ "links": "include" })), [10]);
    assert_eq!(with(beside(), json!({ "trash": true })), [13]);
    assert_eq!(with(beside(), json!({ "library": true })), [15]);
    let named = || json!({ "named_as_folder": "outside" });
    assert_eq!(with(named(), json!({})), NONE);
    assert_eq!(with(named(), json!({ "trash": true })), [10]);
    assert_eq!(with(named(), json!({ "trash": true, "library": true })), [10, 13]);
    let inside = || json!({ "inside": { "name": { "contains": "library" } } });
    assert_eq!(with(inside(), json!({})), NONE);
    assert_eq!(with(inside(), json!({ "library": true })), [15, 14]);
}

#[test]
fn a_relation_tells_nothing_of_what_is_withheld() {
    let mut inv = nested();
    item(&mut inv, 10, CLOTHES, "Jake", |it| (it.asset_type, it.inv_type) = (2, 2));
    item(&mut inv, 11, CLOTHES, "hat", |_| {});
    item(&mut inv, 12, CLOTHES, "Demos", |it| (it.asset_type, it.inv_type) = (3, 3));
    let sets = vec![("s1".to_owned(), set(EntityKind::Item, &[10, 11]))];
    let beside = || json!({ "where": { "beside": { "name": { "contains": "jake" } } } });
    let answer = run(&inv, beside(), &sets, false);
    assert_eq!(ids(&answer), NONE);
    assert_eq!(get(&answer.output, "friends_and_places_left_out"), &Output::None);
    assert_eq!(ids(&run(&inv, beside(), &sets, true)), [12, 11], "shared, it counts");
    for tree in [json!({ "in_set": "s1" }), json!({ "named_as_folder": "outside" })] {
        let answer = run(&inv, json!({ "where": tree }), &sets, false);
        assert!(!ids(&answer).contains(&10) && !ids(&answer).contains(&12));
        assert_eq!(get(&answer.output, "friends_and_places_left_out"), &Output::None, "{tree}");
    }
    // the rules on the entries themselves count as before
    let plain = run(&inv, json!({ "text": "jake" }), &sets, false);
    assert_eq!(get(&plain.output, "friends_and_places_left_out"), &Output::Int(1));
}

#[test]
fn folders_alone_are_found_by_name_and_place() {
    let inv = nested();
    let by = |text: &str| json!({ "name": { "contains": text } });
    assert_eq!(folders(&inv, by("e")), [2, 5], "not the Trash, nor the top");
    assert_eq!(folders(&inv, json!({ "folder_name": { "word": "demos" } })), [6]);
    let none = Sets::new();
    let all = run(&inv, json!({ "folders": true, "text": "old" }), &none, false);
    assert_eq!(all.found.as_ref().map(|found| found.kind), Some(EntityKind::Folder));
    let Output::List(rows) = get(&all.output, "rows") else {
        panic!("rows")
    };
    assert_eq!(get(&rows[0], "id"), &Output::Folder(OLD));
    assert_eq!(get(&rows[0], "folder"), &Output::Folder(DEMOS));
    assert_eq!(get(&rows[0], "folder_name"), &Output::yours("Demos"));
    assert_eq!(get(&rows[0], "matched"), &Output::List(vec![Output::Label("name")]));
    for rule in [
        json!({ "type": ["object"] }),
        json!({ "rights": ["copy"] }),
        json!({ "worn": true }),
        json!({ "link": false }),
        json!({ "coalesced": true }),
        json!({ "newer_than_days": 1 }),
        json!({ "older_than_days": 1 }),
        json!({ "description": { "contains": "a" } }),
    ] {
        let (node, why) = refused(json!({ "folders": true, "where": { "not": rule.clone() } }), &none);
        assert!(node == 2 && why.contains("folder"), "{rule}: {why}");
        // the neighbours are items all the same
        let beside = json!({ "folders": true, "where": { "beside": rule } });
        assert!(Search::read(&beside, 0, &[], NO_TAGS).is_ok(), "{beside}");
    }
}

#[test]
fn rows_say_where_they_stand_and_what_matched() {
    let mut inv = nested();
    item(&mut inv, 10, DEMOS, "Red hat", |it| it.desc = "demo".into());
    let args = json!({ "text": "demo", "in": ["name", "description", "folder"], "where": { "all": [
        { "name": { "word": "hat" } },
        { "not": { "description": { "contains": "blue" } } },
    ] } });
    let none = Sets::new();
    let row = |args: Value| match get(&run(&inv, args, &none, false).output, "rows") {
        Output::List(rows) => rows[0].clone(),
        other => panic!("{other:?}"),
    };
    let found = row(args);
    assert_eq!(get(&found, "folder_name"), &Output::yours("Demos"));
    let fields = ["name", "description", "folder_name"].map(Output::Label);
    assert_eq!(get(&found, "matched"), &Output::List(fields.to_vec()));
    // nothing to say without a rule on a text
    assert_eq!(get(&row(json!({ "types": ["object"] })), "matched"), &Output::None);
}

#[test]
fn rows_are_read_page_by_page() {
    let mut inv = inventory();
    (10..15).for_each(|n| {
        item(&mut inv, n, ROOT, &format!("item {n}"), |_| {});
    });
    let page = |offset: u32| {
        let answer = search(&inv, json!({ "limit": 2, "offset": offset }));
        assert_eq!(ids(&answer).len(), 5, "the set is the same");
        let Output::List(rows) = get(&answer.output, "rows") else {
            panic!("rows")
        };
        let names: Vec<_> = rows.iter().map(|row| get(row, "name").clone()).collect();
        (names, get(&answer.output, "next_offset").clone())
    };
    let name = |n: u32| Output::yours(format!("item {n}"));
    assert_eq!(page(0), (vec![name(10), name(11)], Output::Int(2)));
    assert_eq!(page(4), (vec![name(14)], Output::None));
    assert_eq!(page(9), (vec![], Output::None));
}

#[test]
fn an_answer_says_what_ran() {
    let inv = nested();
    let sets = vec![("s1".to_owned(), set(EntityKind::Item, &[10]))];
    let tree = json!({ "any": [
        { "not": { "name": { "has_version": true } } },
        { "inside": { "name": { "word": "demo " } }, "depth": "direct" },
        { "all": [{ "in_set": "s1" }, { "named_as_folder": "outside" }] },
        { "type": ["sound", "texture"] },
        { "newer_than_days": 3 },
    ] });
    let told = |args: Value| {
        let answer = run(&inv, args, &sets, false);
        get(&answer.output, "ran").clone()
    };
    let text = |field, op, text: &str| Output::Map(vec![(field, Output::Map(vec![(op, Output::Asked(text.into()))]))]);
    let one = |key, value| Output::Map(vec![(key, value)]);
    let ran = told(json!({ "text": "a ", "in": ["name", "description"], "folder": CLOTHES.to_string(), "where": tree }));
    let Output::List(all) = get(get(&ran, "where"), "all") else {
        panic!("{ran:?}")
    };
    assert_eq!(
        get(&all[0], "any"),
        &Output::List(vec![text("name", "contains", "a "), text("description", "contains", "a ")])
    );
    assert_eq!(
        get(&all[1], "any"),
        &Output::List(vec![
            one("not", one("name", one("has_version", Output::Bool(true)))),
            Output::Map(vec![("inside", text("name", "word", "demo ")), ("depth", Output::Label("direct"))]),
            one(
                "all",
                Output::List(vec![
                    one("in_set", Output::Asked("s1".into())),
                    one("named_as_folder", Output::Label("outside"))
                ])
            ),
            one("type", Output::List(vec![Output::Label("texture"), Output::Label("sound")])),
            one("newer_than_days", Output::Int(3)),
        ])
    );
    assert_eq!(get(&ran, "folder"), &Output::Folder(CLOTHES));
    assert_eq!(get(&ran, "links"), &Output::Label("exclude"));
    // one condition needs no group, and a rule on links lets them in
    let ran = told(json!({ "where": { "link": true } }));
    assert_eq!(get(&ran, "where"), &one("link", Output::Bool(true)));
    assert_eq!(get(&ran, "links"), &Output::Label("include"));
    assert_eq!(get(&told(json!({})), "where"), &Output::None);
}

#[test]
fn a_set_remembers_its_query_as_an_outline() {
    let sets = vec![("s1".to_owned(), set(EntityKind::Item, &[10, 11, 12, 13]))];
    let args = json!({ "types": ["object", "texture"], "trash": true, "where": { "all": [
        { "name": { "word": "demo" } },
        { "not": { "beside": { "name": { "contains": "Jake" } } } },
        { "in_set": "s1" },
        { "name": { "ends_in_number": true } },
    ] } });
    let lines = Search::read(&args, 2_000_000, &sets, NO_TAGS).expect("arguments").conditions;
    let words = |text: &str| ConditionValue::Words(text.into());
    let line = |depth, field, how, value| Condition { depth, field, how, value };
    let some = (10..13).map(Uuid::from_u128).collect();
    assert_eq!(
        lines,
        [
            line(0, "any_of", "", ConditionValue::Bare),
            line(1, "type", "", ConditionValue::Label("texture")),
            line(1, "type", "", ConditionValue::Label("object")),
            line(0, "name", "word", words("demo")),
            line(0, "not", "", ConditionValue::Bare),
            line(1, "beside", "", ConditionValue::Bare),
            line(2, "name", "contains", words("Jake")),
            line(0, "in_set", "", ConditionValue::Things { count: 4, some }),
            line(0, "name", "ends_in_number", ConditionValue::Bare),
            line(0, "trash", "", ConditionValue::Label("included")),
        ]
    );
}

#[test]
fn the_items_inside_folders_are_all_of_them() {
    let mut inv = nested();
    item(&mut inv, 10, DEMOS, "a", |_| {});
    let original = item(&mut inv, 11, OLD, "b", |_| {});
    item(&mut inv, 12, OLD, "link", |it| (it.asset_type, it.asset_id) = (24, original));
    item(&mut inv, 13, ROOT, "outside", |_| {});
    let inside = |folders: &[Uuid]| {
        let mut ids: Vec<_> = items_inside(&inv, folders).expect("loaded").iter().map(Uuid::as_u128).collect();
        ids.sort_unstable();
        ids
    };
    assert_eq!(inside(&[CLOTHES]), [10, 11, 12]);
    assert_eq!(inside(&[OLD, DEMOS, OLD]), [10, 11, 12], "each once");
    assert!(matches!(items_inside(&inv, &[Uuid::from_u128(99)]), Err(Refusal::BadArguments(_))));
    inv.folders.get_mut(&OLD).expect("the folder").state = FetchState::Unknown;
    assert!(
        matches!(items_inside(&inv, &[CLOTHES]), Err(Refusal::Tool(_))),
        "one under it is not loaded"
    );
    assert!(items_inside(&inv, &[ROOT, BIN]).is_err() && items_inside(&inv, &[BIN]).is_ok());
}
