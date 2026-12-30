//! Agent Link's inventory tools: search, list and describe the user's own
//! inventory, and move things in it (`edit`). What is here only reads what
//! the viewer already has: nothing is asked of the grid and nothing changes.
//!
//! The search is the inventory window's own (`ui::inventory::smart`), so an
//! assistant finds what the user would find. Rights come from
//! `actions::held`, asset ids from `asset_ids` through the core's
//! `Output::Asset`: no mask is read here (AGENTS.md, "Creators'
//! permissions"). There is no search by creator: it would tell who made a
//! thing, which an answer never does.

pub(super) mod edit;

use super::{Context, Provider};
use crate::ui::inventory::smart::{self, Field, Group, Matcher, Node, Op, Rule, SmartQuery, Subject, Texts};
use crate::ui::inventory::view::Age;
use crate::world::inventory::actions::{self, COPY, MODIFY, TRANSFER};
use crate::world::inventory::tags::{self, TagPath};
use crate::world::inventory::{FetchState, Inventory};
use aurora_mcp::approval::Proposal;
use aurora_mcp::core::Answered;
use aurora_mcp::history::Described;
use aurora_mcp::job::{JobId, Step, Tick, Undoable};
use aurora_mcp::output::Output;
use aurora_mcp::result_set::{Condition, ConditionValue, Found, MAX_IDS};
use aurora_mcp::spec::{EntityKind, Flags, Scope};
use aurora_mcp::{Applied, ApprovedCall, CallResult, Refusal, ToolSpec};
use aurora_net::inventory::InvItem;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// The longest text searched for, in characters.
const MAX_TEXT: usize = 200;
const MAX_ROWS: i64 = 200;
const MAX_DETAILS: i64 = 50;
/// The folders of a path, for a hierarchy that never ends.
const MAX_DEPTH: usize = 32;
const TRASH: i32 = 14;

/// The inventory types, by the name an assistant uses.
const TYPES: [(&str, i32); 14] = [
    ("texture", 0),
    ("sound", 1),
    ("calling_card", 2),
    ("landmark", 3),
    ("object", 6),
    ("notecard", 7),
    ("script", 10),
    ("snapshot", 15),
    ("wearable", 18),
    ("animation", 19),
    ("gesture", 20),
    ("mesh", 22),
    ("settings", 25),
    ("material", 26),
];
const RIGHTS: [(&str, u32); 3] = [("copy", COPY), ("modify", MODIFY), ("transfer", TRANSFER)];
const FIELDS: [(&str, Field); 3] = [
    ("name", Field::Name),
    ("description", Field::Description),
    ("folder", Field::Folder),
];
const MATCHES: [(&str, Op); 5] = [
    ("contains", Op::Contains),
    ("word", Op::Is),
    ("starts_with", Op::StartsWith),
    ("ends_with", Op::EndsWith),
    ("pattern", Op::Pattern),
];
const LINKS: [(&str, Links); 3] = [("exclude", Links::Exclude), ("only", Links::Only), ("include", Links::Include)];
const SORTS: [(&str, Sort); 2] = [("name", Sort::Name), ("newest", Sort::Newest)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Links {
    Exclude,
    Only,
    Include,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Name,
    Newest,
}

fn names<T>(table: &[(&'static str, T)]) -> Vec<&'static str> {
    table.iter().map(|(name, _)| *name).collect()
}

const TOOLS: &[ToolSpec] = &[
    ToolSpec {
        name: "inventory_search",
        description: "Search the user's own inventory. Gives the first rows, the total, and `set`: a handle to \
everything found, to give to another tool. Every condition given must hold. Items in the Trash and the Library are \
left out unless asked for. A row has the item's `tags`, the user's own, when it has some. `incomplete` means some folders \
are not loaded yet.",
        schema: search_schema,
        scope: Scope::INVENTORY,
        flags: Flags::NONE,
        requires: &[],
        accepts: &[],
        each: None,
        small_changes: false,
    },
    ToolSpec {
        name: "inventory_items",
        description: "Details of inventory items, by `ids` or by the `set` of a search: description, folders, date, \
rights of the user, owner, asset, tags. Use `offset` to read further.",
        schema: items_schema,
        scope: Scope::INVENTORY,
        flags: Flags::NONE,
        requires: &[],
        accepts: &[EntityKind::Item],
        each: None,
        small_changes: false,
    },
    ToolSpec {
        name: "inventory_folder",
        description: "What an inventory folder holds: its folders, then its items. Without `folder`: the top of the \
user's inventory.",
        schema: folder_schema,
        scope: Scope::INVENTORY,
        flags: Flags::NONE,
        requires: &[],
        accepts: &[],
        each: None,
        small_changes: false,
    },
];

fn search_schema() -> Value {
    let one_of =
        |names: Vec<&str>, what: &str| json!({ "type": "array", "items": { "type": "string", "enum": names }, "description": what });
    json!({ "type": "object", "properties": {
        "text": { "type": "string", "maxLength": MAX_TEXT, "description": "Text to find; upper and lower case are the same." },
        "match": { "type": "string", "enum": names(&MATCHES), "description": "How `text` matches; `pattern` takes * and ? and the whole value. Default: contains." },
        "in": one_of(names(&FIELDS), "Where to look for `text`: any of these. Default: name."),
        "types": one_of(names(&TYPES), "Any of these types."),
        "rights": one_of(names(&RIGHTS), "The user holds all of these rights."),
        "worn": { "type": "boolean", "description": "Worn now, or not worn." },
        "links": { "type": "string", "enum": names(&LINKS), "description": "Inventory links. Default: exclude." },
        "newer_than_days": { "type": "integer", "minimum": 1, "maximum": 36500 },
        "older_than_days": { "type": "integer", "minimum": 1, "maximum": 36500 },
        "tag": { "type": "string", "maxLength": MAX_TEXT, "description": "With this tag of the user's, or one under it: object.prim. With * or ?, a pattern the whole path must match." },
        "tagged": { "type": "boolean", "description": "With any tag, or without one." },
        "folder": { "type": "string", "format": "uuid", "description": "Only in this folder and those it holds." },
        "trash": { "type": "boolean", "description": "Look in the Trash too. Default: false." },
        "library": { "type": "boolean", "description": "Look in the Library too. Default: false." },
        "sort": { "type": "string", "enum": names(&SORTS), "description": "Default: name." },
        "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ROWS, "description": "Rows in the answer. Default: 50." },
    } })
}

fn items_schema() -> Value {
    json!({ "type": "object", "properties": {
        "offset": { "type": "integer", "minimum": 0 },
        "limit": { "type": "integer", "minimum": 1, "maximum": MAX_DETAILS, "description": "Default: 25." },
    } })
}

fn folder_schema() -> Value {
    json!({ "type": "object", "properties": {
        "folder": { "type": "string", "format": "uuid" },
        "offset": { "type": "integer", "minimum": 0 },
        "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ROWS, "description": "Default: 100." },
    } })
}

#[derive(Default)]
pub struct InventoryProvider {
    edits: edit::Edits,
}

impl Provider for InventoryProvider {
    fn tools(&self) -> Vec<ToolSpec> {
        [TOOLS, edit::TOOLS].concat()
    }

    fn prepare(&mut self, cx: &mut Context<'_>, job: JobId, call: &ApprovedCall) -> Result<Proposal, Refusal> {
        self.edits.prepare(cx, job, call)
    }
    fn discard(&mut self, _cx: &mut Context<'_>, job: JobId) {
        self.edits.discard(job);
    }
    fn apply(&mut self, _cx: &mut Context<'_>, job: JobId, call: &ApprovedCall) -> Applied {
        self.edits.apply(job, call)
    }
    fn step(&mut self, cx: &mut Context<'_>, job: JobId, _call: &ApprovedCall, tick: &mut Tick<'_>) -> Step {
        self.edits.step(cx, job, tick)
    }
    fn cancel(&mut self, _cx: &mut Context<'_>, job: JobId) {
        self.edits.cancel(job);
    }
    fn undoable(&mut self, _cx: &Context<'_>, job: JobId) -> Option<Undoable> {
        self.edits.undoable(job)
    }
    fn undo(&mut self, _cx: &mut Context<'_>, job: JobId, target: JobId) -> Applied {
        self.edits.undo(job, target)
    }
    fn undone(&mut self, target: JobId) -> u32 {
        self.edits.undone(target)
    }
    fn forget(&mut self, job: JobId) {
        self.edits.forget(job);
    }
    fn changes(&mut self, job: JobId) -> Vec<Value> {
        self.edits.changes(job)
    }
    fn describe(&self, cx: &Context<'_>, things: &[Value], friends_and_places: bool) -> Vec<Described> {
        edit::describe(&cx.world.inventory, things, friends_and_places)
    }
    fn edited(&mut self, request: Uuid, accepted: bool, made: Option<Uuid>) {
        self.edits.edited(request, accepted, made);
    }

    fn call(&mut self, cx: &mut Context<'_>, _job: JobId, call: &ApprovedCall) -> CallResult {
        let world = &*cx.world;
        let worn = crate::ui::appearance::items::worn_items(world);
        let look = Look {
            inv: &world.inventory,
            worn: &worn,
            friends_and_places: call.friends_and_places(),
            tags_on: cx.tags_on,
        };
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let answer = match call.tool() {
            "inventory_search" => Search::read(call.arguments(), time).and_then(|search| look.search(&search, time)),
            "inventory_items" => {
                let ids = call.selection().map(|s| &s.ids[..]).unwrap_or_default();
                look.items(ids, call.arguments())
            }
            "inventory_folder" => look.folder(call.arguments()),
            _ => Err(Refusal::UnknownTool),
        };
        answer.map_or_else(CallResult::Refused, CallResult::Done)
    }
}

type Read<T> = Result<T, Refusal>;

fn bad<T>(why: &'static str) -> Read<T> {
    Err(Refusal::BadArguments(why))
}

/// A boolean argument that may be left out.
pub(super) fn flag(args: &Value, name: &str) -> Read<Option<bool>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => bad("A value that must be true or false is not."),
    }
}

pub(super) fn number(args: &Value, name: &str, range: std::ops::RangeInclusive<i64>) -> Read<Option<i64>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_i64() {
            Some(n) if range.contains(&n) => Ok(Some(n)),
            _ => bad("A number is not a whole number in the range of the schema."),
        },
    }
}

fn word<T: Copy>(args: &Value, name: &str, table: &[(&'static str, T)]) -> Read<Option<(&'static str, T)>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match table.iter().find(|(known, _)| value.as_str() == Some(known)) {
            Some(entry) => Ok(Some(*entry)),
            None => bad("A word is not one of those of the schema."),
        },
    }
}

/// A list of words of `table`, each once, in its order.
fn words<T: Copy>(args: &Value, name: &str, table: &[(&'static str, T)]) -> Read<Vec<(&'static str, T)>> {
    let Some(value) = args.get(name).filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let Some(list) = value.as_array() else {
        return bad("A list of words is not a list.");
    };
    if !list.iter().all(|v| table.iter().any(|(known, _)| v.as_str() == Some(known))) {
        return bad("A word is not one of those of the schema.");
    }
    Ok(table
        .iter()
        .filter(|(known, _)| list.iter().any(|v| v.as_str() == Some(known)))
        .copied()
        .collect())
}

fn id(args: &Value, name: &str) -> Read<Option<Uuid>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_str().and_then(|s| Uuid::parse_str(s).ok()) {
            Some(id) => Ok(Some(id)),
            None => bad("An id is not a UUID."),
        },
    }
}

/// A search as it was understood.
#[derive(Debug)]
struct Search {
    query: SmartQuery,
    links: Links,
    folder: Option<Uuid>,
    trash: bool,
    library: bool,
    sort: Sort,
    limit: usize,
    /// The same, for the request an action on the result would show.
    conditions: Vec<Condition>,
}

impl Search {
    /// `time`: now, in seconds since 1970.
    fn read(args: &Value, time: i64) -> Read<Search> {
        let mut nodes = Vec::new();
        let mut conditions = Vec::new();
        let mut note = |field, value| conditions.push(Condition { field, value });
        let text = match args.get("text") {
            None | Some(Value::Null) => "",
            Some(value) => match value.as_str() {
                Some(text) if text.chars().count() <= MAX_TEXT => text.trim(),
                _ => return bad("`text` is not a text, or is too long."),
            },
        };
        let (_, op) = word(args, "match", &MATCHES)?.unwrap_or(MATCHES[0]);
        let mut fields = words(args, "in", &FIELDS)?;
        if fields.is_empty() {
            fields.push(FIELDS[0]);
        }
        if !text.is_empty() {
            // a rule that does not compile is skipped by the matcher, which
            // would find more than what was asked
            if smart::pattern(op, &text.to_lowercase()).is_err() {
                return bad("`text` is too complex a pattern.");
            }
            nodes.push(Node::Group(Group {
                any: true,
                not: false,
                nodes: fields.iter().map(|(_, field)| Node::Rule(Rule::text(*field, op, text))).collect(),
            }));
            note("text", ConditionValue::Words(text.to_owned()));
        }
        let types = words(args, "types", &TYPES)?;
        if !types.is_empty() {
            nodes.push(Node::Rule(Rule {
                bits: types.iter().fold(0, |bits, (_, kind)| bits | 1 << kind),
                ..Rule::of(Field::Type)
            }));
            types.iter().for_each(|(name, _)| note("type", ConditionValue::Label(name)));
        }
        let rights = words(args, "rights", &RIGHTS)?;
        if !rights.is_empty() {
            nodes.push(Node::Rule(Rule {
                bits: rights.iter().fold(0, |bits, (_, right)| bits | right),
                ..Rule::of(Field::Permissions)
            }));
            rights.iter().for_each(|(name, _)| note("right", ConditionValue::Label(name)));
        }
        if let Some(worn) = flag(args, "worn")? {
            nodes.push(Node::Rule(Rule {
                not: !worn,
                ..Rule::of(Field::Worn)
            }));
            note("worn", ConditionValue::Label(if worn { "yes" } else { "no" }));
        }
        for (name, field, age) in [
            ("newer_than_days", "acquired_after", Age::Newer),
            ("older_than_days", "acquired_before", Age::Older),
        ] {
            if let Some(days) = number(args, name, 1..=36_500)? {
                nodes.push(Node::Rule(Rule {
                    age,
                    hours: days as u32 * 24,
                    ..Rule::of(Field::Date)
                }));
                note(field, ConditionValue::Day(acquired(time, days)));
            }
        }
        match args.get("tag") {
            None | Some(Value::Null) => {}
            Some(value) => {
                let tag = value.as_str().filter(|tag| tag.chars().count() <= MAX_TEXT).map_or("", str::trim);
                let op = match TagPath::parse(tag) {
                    Ok(_) => Op::Is,
                    Err(_) if tag.contains(['*', '?']) => Op::Pattern,
                    Err(_) => return bad("`tag` is not the path of a tag, nor a pattern of one."),
                };
                nodes.push(Node::Rule(Rule::text(Field::Tag, op, tag)));
                note("tag", ConditionValue::Words(tag.to_owned()));
            }
        }
        if let Some(tagged) = flag(args, "tagged")? {
            nodes.push(Node::Rule(Rule {
                not: !tagged,
                ..Rule::of(Field::Tagged)
            }));
            note("tagged", ConditionValue::Label(if tagged { "yes" } else { "no" }));
        }
        let (links_name, links) = word(args, "links", &LINKS)?.unwrap_or(LINKS[0]);
        if links != Links::Exclude {
            note("links", ConditionValue::Label(links_name));
        }
        let (trash, library) = (flag(args, "trash")?.unwrap_or(false), flag(args, "library")?.unwrap_or(false));
        for (name, on) in [("trash", trash), ("library", library)] {
            if on {
                note(name, ConditionValue::Label("included"));
            }
        }
        Ok(Search {
            query: SmartQuery {
                root: Group { nodes, ..Group::default() },
            },
            links,
            folder: id(args, "folder")?,
            trash,
            library,
            sort: word(args, "sort", &SORTS)?.map_or(Sort::Name, |(_, sort)| sort),
            limit: number(args, "limit", 1..=MAX_ROWS)?.unwrap_or(50) as usize,
            conditions,
        })
    }
}

/// The moment an age in days goes back to, to the hour as the search takes it.
fn acquired(time: i64, days: i64) -> i64 {
    time / 3600 * 3600 - days * 86_400
}

/// The inventory as one call sees it.
struct Look<'a> {
    inv: &'a Inventory,
    worn: &'a HashSet<Uuid>,
    /// Calling cards and landmarks may be in the answer.
    friends_and_places: bool,
    /// The user has inventory tags turned on.
    tags_on: bool,
}

/// What the item is, or its original when it is a link.
fn original<'a>(inv: &'a Inventory, it: &'a InvItem) -> &'a InvItem {
    actions::original(inv, it.id).and_then(|id| inv.items.get(&id)).unwrap_or(it)
}

/// Who the user's friends are and where they go: a calling card or a
/// landmark, or a link to one, broken or not.
pub(super) fn personal(inv: &Inventory, it: &InvItem) -> bool {
    let personal = |it: &InvItem| matches!(it.inv_type, 2 | 3) || matches!(it.asset_type, 2 | 3);
    personal(it) || personal(original(inv, it))
}

fn is_link(it: &InvItem) -> bool {
    matches!(it.asset_type, 24 | 25)
}

fn type_name(kind: i32) -> &'static str {
    TYPES.iter().find(|(_, k)| *k == kind).map_or("other", |(name, _)| name)
}

/// The folders the viewer keeps for a use, by the name an assistant reads.
fn system_name(kind: i32) -> Output {
    let name = TYPES.iter().find(|(_, k)| *k == kind && *k != 6 && *k != 25 && *k != 26);
    match kind {
        _ if name.is_some() => Output::Label(name.map_or("", |(name, _)| name)),
        5 => Output::Label("clothing"),
        6 => Output::Label("objects"),
        8 => Output::Label("root"),
        13 => Output::Label("body_parts"),
        TRASH => Output::Label("trash"),
        16 => Output::Label("lost_and_found"),
        23 => Output::Label("favorites"),
        46 => Output::Label("current_outfit"),
        48 => Output::Label("outfits"),
        _ => Output::None,
    }
}

impl<'a> Look<'a> {
    fn original(&self, it: &'a InvItem) -> &'a InvItem {
        original(self.inv, it)
    }

    fn personal(&self, it: &'a InvItem) -> bool {
        personal(self.inv, it)
    }

    fn known_folder(&self, folder: Option<Uuid>) -> Read<Option<Uuid>> {
        match folder {
            Some(id) if !self.inv.folders.contains_key(&id) => bad("There is no such folder."),
            folder => Ok(folder),
        }
    }

    /// The folders a search looks in, and whether one is not loaded.
    fn scope(&self, search: &Search) -> Read<(HashSet<Uuid>, bool)> {
        let start = match self.known_folder(search.folder)? {
            Some(folder) => vec![folder],
            None if search.library => vec![self.inv.root, self.inv.lib_root],
            None => vec![self.inv.root],
        };
        // a folder of the Trash the assistant names is looked in
        let trash = (!search.trash).then(|| actions::system(self.inv, TRASH)).flatten();
        let mut todo = start.clone();
        let mut scope = HashSet::with_capacity(self.inv.folders.len());
        let mut missing = false;
        while let Some(id) = todo.pop() {
            if trash == Some(id) && !start.contains(&id) || !scope.insert(id) {
                continue;
            }
            match self.inv.folders.get(&id) {
                Some(folder) => {
                    missing |= folder.state != FetchState::Fetched;
                    todo.extend(&folder.children);
                }
                None => missing = true,
            }
        }
        Ok((scope, missing))
    }

    fn search(&self, search: &Search, time: i64) -> Read<Answered> {
        let (scope, incomplete) = self.scope(search)?;
        let by_tag = search.query.uses_tags();
        if by_tag && !self.tags_on {
            return Err(Refusal::Tool("The user has turned off inventory tags in the viewer's Preferences."));
        }
        if by_tag && !self.inv.tags.ready() {
            return Err(Refusal::Tool("The tags are not loaded yet: try again in a moment."));
        }
        // no rule on creators, nor on the last logout
        let matcher = Matcher::new(&search.query, &HashMap::new(), 0, time, &self.inv.tags);
        let folder_names: HashMap<Uuid, String> = if search.query.uses(Field::Folder) {
            let named = |id: &Uuid| self.inv.folders.get(id).map(|f| (*id, f.info.name.to_lowercase()));
            scope.iter().filter_map(named).collect()
        } else {
            HashMap::new()
        };
        let described = search.query.uses(Field::Description);
        let items: Vec<&InvItem> = self.inv.items.values().filter(|it| scope.contains(&it.parent)).collect();
        let mut found: Vec<&InvItem> = items
            .into_par_iter()
            .filter(|it| match search.links {
                Links::Exclude => !is_link(it),
                Links::Only => is_link(it),
                Links::Include => true,
            })
            .filter(|it| {
                let name = it.name.to_lowercase();
                let desc = if described { it.desc.to_lowercase() } else { String::new() };
                let texts = Texts {
                    name: &name,
                    desc: &desc,
                    parent_name: folder_names.get(&it.parent).map_or("", String::as_str),
                };
                let mut subject = Subject::item(self.inv, it, texts, self.worn, it.created_at);
                if by_tag {
                    subject.tag_subject = tags::subject(self.inv, it.id);
                }
                matcher.matches(&subject)
            })
            .collect();
        let all = found.len();
        if !self.friends_and_places {
            found.retain(|it| !self.personal(it));
        }
        let left_out = all - found.len();
        match search.sort {
            Sort::Name => found.par_sort_by_cached_key(|it| (it.name.to_lowercase(), it.id)),
            Sort::Newest => found.par_sort_by_key(|it| (std::cmp::Reverse(it.created_at), it.id)),
        }
        let mut output = vec![
            ("total", Output::Int(found.len() as i64)),
            (
                "rows",
                Output::List(found.iter().take(search.limit).map(|it| self.row(it)).collect()),
            ),
        ];
        note_left_out(&mut output, left_out);
        if self.tags_on && !self.inv.tags.ready() {
            output.push(("tags_not_loaded", Output::Bool(true)));
        }
        let unknown = |node: &Node| matches!(node, Node::Rule(rule) if smart::tag_unknown(rule, &self.inv.tags));
        if search.query.root.nodes.iter().any(unknown) {
            output.push(("no_such_tag", Output::Bool(true)));
        }
        let mut conditions = search.conditions.clone();
        if let Some(folder) = search.folder.and_then(|id| self.inv.folders.get(&id)) {
            conditions.push(Condition {
                field: "folder",
                value: ConditionValue::Words(folder.info.name.clone()),
            });
        }
        let found = if found.len() > MAX_IDS {
            output.push(("no_set", Output::Label("Too many items for a set: narrow the search.")));
            None
        } else {
            Some(Found {
                kind: EntityKind::Item,
                ids: found.iter().map(|it| it.id).collect(),
                query: conditions,
            })
        };
        Ok(Answered {
            output: Output::Map(output),
            found,
            incomplete,
        })
    }

    fn rights(&self, original: &InvItem) -> Output {
        let held = actions::held(self.inv, original);
        Output::List(
            RIGHTS
                .iter()
                .filter(|(_, right)| held & right == *right)
                .map(|(name, _)| Output::Label(name))
                .collect(),
        )
    }

    fn row(&self, it: &'a InvItem) -> Output {
        let original = self.original(it);
        let subject = Subject::item(self.inv, it, Texts::default(), self.worn, it.created_at);
        let mut row = vec![
            ("id", Output::Item(it.id)),
            ("name", Output::yours(&it.name)),
            ("type", Output::Label(type_name(subject.kind))),
            ("folder", Output::Folder(it.parent)),
            ("rights", self.rights(original)),
        ];
        if subject.worn {
            row.push(("worn", Output::Bool(true)));
        }
        if subject.linked {
            row.push(("link", Output::Bool(true)));
        }
        if self.tags_on
            && let Some(tags) = tags::subject(self.inv, it.id).map(|id| self.inv.tags.of(id))
            && !tags.is_empty()
        {
            let path = |tag: &tags::TagId| Output::yours(self.inv.tags.path(*tag).as_str());
            row.push(("tags", Output::List(tags.iter().map(path).collect())));
        }
        Output::Map(row)
    }

    fn items(&self, ids: &[Uuid], args: &Value) -> Read<Answered> {
        let offset = number(args, "offset", 0..=i64::from(u32::MAX))?.unwrap_or(0) as usize;
        let limit = number(args, "limit", 1..=MAX_DETAILS)?.unwrap_or(25) as usize;
        let page = ids.iter().skip(offset).take(limit);
        let known: Vec<&InvItem> = page.clone().filter_map(|id| self.inv.items.get(id)).collect();
        let gone = page.count() - known.len();
        let shown: Vec<Output> = known
            .iter()
            .filter(|it| self.friends_and_places || !self.personal(it))
            .map(|it| self.detail(it))
            .collect();
        let left_out = known.len() - shown.len();
        let mut output = vec![("total", Output::Int(ids.len() as i64)), ("items", Output::List(shown))];
        if gone > 0 {
            output.push(("not_found", Output::Int(gone as i64)));
        }
        note_left_out(&mut output, left_out);
        note_next(&mut output, offset + limit, ids.len());
        Ok(answered(output, false))
    }

    fn detail(&self, it: &'a InvItem) -> Output {
        let Output::Map(mut detail) = self.row(it) else {
            return Output::None;
        };
        let original = self.original(it);
        detail.push(("description", Output::yours(&it.desc)));
        let mut path: Vec<Output> = actions::ancestors(self.inv, it.parent)
            .take(MAX_DEPTH)
            .filter_map(|id| self.inv.folders.get(&id))
            .map(|folder| Output::yours(&folder.info.name))
            .collect();
        path.reverse();
        detail.push(("path", Output::List(path)));
        if it.created_at > 0 {
            detail.push(("created_unix", Output::Int(it.created_at)));
        }
        // still a link: to a folder, or to something that is not there. Its
        // asset is no asset, it is the id it names
        if is_link(original) {
            detail.push(match actions::original(self.inv, it.id) {
                Some(folder) if self.inv.folders.contains_key(&folder) => ("original_folder", Output::Folder(folder)),
                _ => ("broken_link", Output::Bool(true)),
            });
            return Output::Map(detail);
        }
        if original.id != it.id {
            detail.push(("original", Output::Item(original.id)));
        }
        let holder = if original.group_owned { original.group_id } else { original.owner };
        detail.push(("owner", someone(holder)));
        detail.push(("creator", someone(original.creator)));
        if !original.asset_id.is_nil() {
            detail.push(("asset", Output::Asset(original.asset_id)));
        }
        if Subject::item(self.inv, it, Texts::default(), self.worn, 0).coalesced {
            detail.push(("several_objects", Output::Bool(true)));
        }
        if actions::in_type(self.inv, it.id, TRASH) {
            detail.push(("in_trash", Output::Bool(true)));
        }
        if actions::library(self.inv, it.id) {
            detail.push(("in_library", Output::Bool(true)));
        }
        Output::Map(detail)
    }

    fn folder(&self, args: &Value) -> Read<Answered> {
        let id = self.known_folder(id(args, "folder")?)?.unwrap_or(self.inv.root);
        let offset = number(args, "offset", 0..=i64::from(u32::MAX))?.unwrap_or(0) as usize;
        let limit = number(args, "limit", 1..=MAX_ROWS)?.unwrap_or(100) as usize;
        let Some(folder) = self.inv.folders.get(&id) else {
            return Err(Refusal::Tool("The inventory is not loaded yet."));
        };
        let mut folders: Vec<_> = folder.children.iter().filter_map(|id| self.inv.folders.get(id)).collect();
        folders.sort_by_cached_key(|f| (f.info.name.to_lowercase(), f.info.id));
        let known: Vec<&InvItem> = folder.items.iter().filter_map(|id| self.inv.items.get(id)).collect();
        let mut items: Vec<&InvItem> = known
            .iter()
            .copied()
            .filter(|it| self.friends_and_places || !self.personal(it))
            .collect();
        items.sort_by_cached_key(|it| (it.name.to_lowercase(), it.id));
        let total = folders.len() + items.len();
        let folder_rows = folders.iter().skip(offset).take(limit).map(|f| {
            Output::Map(vec![
                ("id", Output::Folder(f.info.id)),
                ("name", Output::yours(&f.info.name)),
                ("purpose", system_name(f.info.type_default)),
                ("folders", Output::Int(f.children.len() as i64)),
                (
                    "items",
                    if f.state == FetchState::Fetched {
                        Output::Int(f.items.len() as i64)
                    } else {
                        Output::None
                    },
                ),
            ])
        });
        let folder_rows: Vec<Output> = folder_rows.collect();
        let item_rows = items
            .iter()
            .skip(offset.saturating_sub(folders.len()))
            .take(limit - folder_rows.len())
            .map(|it| self.row(it))
            .collect();
        let mut output = vec![
            ("id", Output::Folder(id)),
            ("name", Output::yours(&folder.info.name)),
            ("total", Output::Int(total as i64)),
            ("folders", Output::List(folder_rows)),
            ("items", Output::List(item_rows)),
        ];
        note_left_out(&mut output, known.len() - items.len());
        note_next(&mut output, offset + limit, total);
        Ok(answered(output, folder.state != FetchState::Fetched))
    }
}

fn answered(output: Vec<(&'static str, Output)>, incomplete: bool) -> Answered {
    Answered {
        output: Output::Map(output),
        found: None,
        incomplete,
    }
}

/// What to say of a thing that is not in the inventory: gone, unless some of
/// it is not loaded.
pub(super) fn missing(inv: &Inventory) -> &'static str {
    let loaded = inv.folders.values().all(|f| f.library || f.state == FetchState::Fetched);
    if loaded { "gone" } else { "not_loaded" }
}

fn someone(id: Uuid) -> Output {
    if id.is_nil() { Output::None } else { Output::Resident(id) }
}

/// Says that something is missing, and why, without telling what.
fn note_left_out(output: &mut Vec<(&'static str, Output)>, count: usize) {
    if count > 0 {
        output.push(("friends_and_places_left_out", Output::Int(count as i64)));
    }
}

pub(super) fn note_next(output: &mut Vec<(&'static str, Output)>, next: usize, total: usize) {
    if next < total {
        output.push(("next_offset", Output::Int(next as i64)));
    }
}

#[cfg(test)]
mod tests;
