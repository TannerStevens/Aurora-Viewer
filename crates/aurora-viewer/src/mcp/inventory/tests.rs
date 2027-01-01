mod searching;

use super::*;
use crate::world::inventory::Folder;
use crate::world::inventory::actions::FULL;
use aurora_net::inventory::InvFolder;

const ME: Uuid = Uuid::from_u128(0xA);
const ROOT: Uuid = Uuid::from_u128(1);
const CLOTHES: Uuid = Uuid::from_u128(2);
const BIN: Uuid = Uuid::from_u128(3);
const LIBRARY: Uuid = Uuid::from_u128(4);

/// For a search that says nothing of the tags.
const NO_TAGS: TagsNow<'static> = Err(Refusal::UnknownTool);

fn folder(inv: &mut Inventory, id: Uuid, parent: Uuid, name: &str, kind: i32) {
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

fn item(inv: &mut Inventory, n: u128, parent: Uuid, name: &str, change: impl FnOnce(&mut InvItem)) -> Uuid {
    let mut it = InvItem {
        id: Uuid::from_u128(n),
        parent,
        name: name.into(),
        asset_type: 6,
        inv_type: 6,
        asset_id: Uuid::from_u128(n + 0x1000),
        owner: ME,
        owner_mask: FULL,
        created_at: 1_000_000 + n as i64,
        ..InvItem::default()
    };
    change(&mut it);
    let id = it.id;
    inv.items.insert(id, it);
    if let Some(parent) = inv.folders.get_mut(&parent) {
        parent.items.push(id);
    }
    inv.generation += 1;
    id
}

fn inventory() -> Inventory {
    let mut inv = Inventory {
        owner: ME,
        root: ROOT,
        lib_root: LIBRARY,
        ..Inventory::default()
    };
    folder(&mut inv, ROOT, Uuid::nil(), "My Inventory", 8);
    folder(&mut inv, CLOTHES, ROOT, "Clothes", 5);
    folder(&mut inv, BIN, ROOT, "Trash", TRASH);
    folder(&mut inv, LIBRARY, Uuid::nil(), "Library", 8);
    inv
}

fn search(inv: &Inventory, args: Value) -> Answered {
    let worn = HashSet::new();
    look(inv, &worn, false)
        .search(&Search::read(&args, 2_000_000, &[], Ok(&inv.tags)).expect("arguments"), 2_000_000)
        .expect("search")
}

fn look<'a>(inv: &'a Inventory, worn: &'a HashSet<Uuid>, friends_and_places: bool) -> Look<'a> {
    Look {
        inv,
        worn,
        friends_and_places,
        tags_on: true,
    }
}

fn ids(answer: &Answered) -> Vec<u128> {
    answer
        .found
        .as_ref()
        .map(|f| f.ids.iter().map(|id| id.as_u128()).collect())
        .unwrap_or_default()
}

fn get<'a>(output: &'a Output, name: &str) -> &'a Output {
    let Output::Map(entries) = output else { return &Output::None };
    entries
        .iter()
        .find(|(key, _)| *key == name)
        .map_or(&Output::None, |(_, value)| value)
}

#[test]
fn every_tool_is_a_question_and_holds_together() {
    for tool in TOOLS {
        assert_eq!(tool.check(), Ok(()), "{}", tool.name);
        assert_eq!(tool.flags, Flags::NONE, "{}: it reads, and only the user's own", tool.name);
        assert_eq!(tool.scope, Scope::INVENTORY);
    }
}

#[test]
fn a_search_takes_all_its_conditions() {
    let mut inv = inventory();
    item(&mut inv, 10, CLOTHES, "Red Dress", |it| it.desc = "Silk".into());
    item(&mut inv, 11, CLOTHES, "red shoes", |it| it.owner_mask = COPY);
    item(&mut inv, 12, ROOT, "Blue dress", |it| it.inv_type = 0);
    let found = |args| ids(&search(&inv, args));
    assert_eq!(found(json!({})), [12, 10, 11], "everything, by name");
    assert_eq!(found(json!({ "text": "RED" })), [10, 11]);
    assert_eq!(found(json!({ "text": "red", "rights": ["transfer"] })), [10]);
    assert_eq!(found(json!({ "text": "dress", "match": "ends_with", "types": ["texture"] })), [12]);
    assert_eq!(found(json!({ "text": "silk" })), [] as [u128; 0], "the name alone unless said");
    assert_eq!(found(json!({ "text": "silk", "in": ["name", "description"] })), [10]);
    assert_eq!(found(json!({ "text": "clothes", "in": ["folder"] })), [10, 11]);
    assert_eq!(found(json!({ "folder": ROOT.to_string(), "sort": "newest" })), [12, 11, 10]);
    assert_eq!(found(json!({ "older_than_days": 11 })), [12, 10, 11]);
    assert_eq!(found(json!({ "newer_than_days": 11 })), [] as [u128; 0]);
    let answer = search(&inv, json!({ "limit": 1 }));
    assert_eq!(get(&answer.output, "total"), &Output::Int(3));
    assert!(matches!(get(&answer.output, "rows"), Output::List(rows) if rows.len() == 1));
    assert_eq!(ids(&answer).len(), 3, "the set has them all");
}

#[test]
fn an_age_is_told_as_the_day_it_goes_back_to() {
    // (to the hour, as it is searched)
    let told = |args: Value| Search::read(&args, 2_000_000, &[], NO_TAGS).expect("arguments").conditions;
    let day = |field, time| vec![Condition::new(field, ConditionValue::Day(time))];
    let hour = 2_000_000 / 3600 * 3600;
    assert_eq!(told(json!({ "older_than_days": 11 })), day("acquired_before", hour - 11 * 86_400));
    assert_eq!(told(json!({ "newer_than_days": 1 })), day("acquired_after", hour - 86_400));
}

#[test]
fn text_is_never_a_pattern_of_its_own() {
    let mut inv = inventory();
    item(&mut inv, 10, ROOT, "a.b", |_| {});
    item(&mut inv, 11, ROOT, "axb", |_| {});
    assert_eq!(ids(&search(&inv, json!({ "text": "a.b" }))), [10]);
    assert_eq!(ids(&search(&inv, json!({ "text": "a?b", "match": "pattern" }))), [10, 11]);
}

#[test]
fn wrong_arguments_are_refused_not_dropped() {
    // a condition left out would find more than what was asked
    for args in [
        json!({ "text": 3 }),
        json!({ "text": "x".repeat(MAX_TEXT + 1) }),
        json!({ "text": "   " }),
        json!({ "offset": -1 }),
        json!({ "folders": true, "types": ["object"] }),
        json!({ "folders": true, "worn": false }),
        json!({ "folders": true, "text": "a", "in": ["name", "description"] }),
        json!({ "folders": true, "sort": "newest" }),
        json!({ "types": ["object", "spaceship"] }),
        json!({ "types": "object" }),
        json!({ "rights": ["export"] }),
        json!({ "match": "regex" }),
        json!({ "worn": "yes" }),
        json!({ "limit": 0 }),
        json!({ "limit": 201 }),
        json!({ "newer_than_days": 1.5 }),
        json!({ "folder": "not an id" }),
    ] {
        assert!(
            matches!(Search::read(&args, 2_000_000, &[], NO_TAGS), Err(Refusal::BadArguments(_))),
            "{args}"
        );
    }
    let inv = inventory();
    let unknown = Search::read(&json!({ "folder": Uuid::from_u128(99).to_string() }), 2_000_000, &[], NO_TAGS).expect("an id");
    let worn = HashSet::new();
    assert!(matches!(
        look(&inv, &worn, false).search(&unknown, 0),
        Err(Refusal::BadArguments(_))
    ));
}

#[test]
fn the_trash_and_the_library_are_asked_for() {
    let mut inv = inventory();
    item(&mut inv, 10, ROOT, "kept", |_| {});
    item(&mut inv, 11, BIN, "thrown", |_| {});
    item(&mut inv, 12, LIBRARY, "shared", |_| {});
    let found = |args| ids(&search(&inv, args));
    assert_eq!(found(json!({})), [10]);
    assert_eq!(found(json!({ "trash": true })), [10, 11]);
    assert_eq!(found(json!({ "library": true })), [10, 12]);
    assert_eq!(found(json!({ "folder": BIN.to_string() })), [11], "named, it is looked in");
}

#[test]
fn links_are_apart() {
    let mut inv = inventory();
    let original = item(&mut inv, 10, ROOT, "dress", |it| it.owner_mask = COPY);
    item(&mut inv, 11, CLOTHES, "dress", |it| {
        it.asset_type = 24;
        it.asset_id = original;
    });
    assert_eq!(ids(&search(&inv, json!({}))), [10]);
    assert_eq!(ids(&search(&inv, json!({ "links": "only", "rights": ["copy"] }))), [11]);
    assert_eq!(
        ids(&search(&inv, json!({ "links": "only", "rights": ["modify"] }))),
        [] as [u128; 0]
    );
    assert_eq!(ids(&search(&inv, json!({ "links": "include" }))), [10, 11]);
}

#[test]
fn a_folder_not_loaded_makes_the_answer_incomplete() {
    let mut inv = inventory();
    item(&mut inv, 10, ROOT, "a", |_| {});
    assert!(!search(&inv, json!({})).incomplete);
    if let Some(folder) = inv.folders.get_mut(&CLOTHES) {
        folder.state = FetchState::Unknown;
    }
    assert!(search(&inv, json!({})).incomplete);
    if let Some(folder) = inv.folders.get_mut(&CLOTHES) {
        folder.state = FetchState::Fetched;
    }
    if let Some(folder) = inv.folders.get_mut(&BIN) {
        folder.state = FetchState::Failed;
    }
    assert!(!search(&inv, json!({})).incomplete, "the Trash was not asked for");
}

#[test]
fn friends_and_places_are_left_out_and_said_so() {
    let mut inv = inventory();
    item(&mut inv, 10, ROOT, "A Friend", |it| (it.asset_type, it.inv_type) = (2, 2));
    let place = item(&mut inv, 11, ROOT, "A Place", |it| (it.asset_type, it.inv_type) = (3, 3));
    item(&mut inv, 12, ROOT, "Link to a place", |it| {
        it.asset_type = 24;
        it.asset_id = place;
    });
    // a broken link keeps its type: still a place
    item(&mut inv, 13, ROOT, "Lost place", |it| (it.asset_type, it.inv_type) = (24, 3));
    item(&mut inv, 14, ROOT, "Hat", |_| {});
    let answer = search(&inv, json!({ "links": "include" }));
    assert_eq!(ids(&answer), [14]);
    assert_eq!(get(&answer.output, "friends_and_places_left_out"), &Output::Int(4));
    let worn = HashSet::new();
    let everything: Vec<Uuid> = (10..15).map(Uuid::from_u128).collect();
    for (allowed, count) in [(false, 1), (true, 5)] {
        let look = look(&inv, &worn, allowed);
        let details = look.items(&everything, &json!({})).expect("details");
        assert!(matches!(get(&details.output, "items"), Output::List(list) if list.len() == count));
        let listing = look.folder(&json!({})).expect("listing");
        assert!(matches!(get(&listing.output, "items"), Output::List(list) if list.len() == count));
    }
}

#[test]
fn a_folder_is_read_page_by_page() {
    let mut inv = inventory();
    for n in 10..15 {
        item(&mut inv, n, ROOT, &format!("item {n}"), |_| {});
    }
    let worn = HashSet::new();
    let look = look(&inv, &worn, false);
    // two folders, then five items
    let (mut offset, mut folders, mut items) = (0, 0, 0);
    loop {
        let page = look.folder(&json!({ "offset": offset, "limit": 3 })).expect("page").output;
        assert_eq!(get(&page, "total"), &Output::Int(7));
        for (name, seen) in [("folders", &mut folders), ("items", &mut items)] {
            if let Output::List(list) = get(&page, name) {
                *seen += list.len();
            }
        }
        match get(&page, "next_offset") {
            Output::Int(next) => offset = *next,
            _ => break,
        }
    }
    assert_eq!((folders, items), (2, 5));
    assert!(look.folder(&json!({ "offset": 100 })).is_ok(), "past the end: nothing");
}

#[test]
fn a_link_says_where_it_leads() {
    let mut inv = inventory();
    let link = |kind, to| move |it: &mut InvItem| (it.asset_type, it.asset_id) = (kind, to);
    let original = item(&mut inv, 10, ROOT, "Dress", |_| {});
    let ids = [
        item(&mut inv, 11, ROOT, "to an item", link(24, original)),
        item(&mut inv, 12, ROOT, "to a folder", link(25, CLOTHES)),
        item(&mut inv, 13, ROOT, "to nothing", link(24, Uuid::from_u128(99))),
    ];
    let worn = HashSet::new();
    let details = look(&inv, &worn, false).items(&ids, &json!({})).expect("details").output;
    let Output::List(items) = get(&details, "items") else {
        panic!("a list")
    };
    assert_eq!(get(&items[0], "original"), &Output::Item(original));
    assert_eq!(get(&items[1], "original_folder"), &Output::Folder(CLOTHES));
    assert_eq!(get(&items[2], "broken_link"), &Output::Bool(true));
    assert!(items[1..].iter().all(|item| get(item, "asset") == &Output::None));
}

#[test]
fn details_say_what_is_gone() {
    let mut inv = inventory();
    let id = item(&mut inv, 10, CLOTHES, "Dress", |it| it.desc = "Silk".into());
    let worn = HashSet::from([id]);
    let details = look(&inv, &worn, false)
        .items(&[id, Uuid::from_u128(99)], &json!({}))
        .expect("details");
    assert_eq!(get(&details.output, "not_found"), &Output::Int(1));
    let Output::List(items) = get(&details.output, "items") else {
        panic!("a list")
    };
    assert_eq!(get(&items[0], "description"), &Output::yours("Silk"));
    assert_eq!(get(&items[0], "worn"), &Output::Bool(true));
    assert_eq!(
        get(&items[0], "path"),
        &Output::List(vec![Output::yours("My Inventory"), Output::yours("Clothes")])
    );
}
