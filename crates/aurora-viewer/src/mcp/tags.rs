//! Agent Link's tools for the user's own tags (`world::inventory::tags`):
//! list them, make some, put them on items and take them off. The tags are
//! Aurora's own and stay on this computer: nothing here is sent to the grid,
//! and nothing is written to the inventory (AGENTS.md, "No data of our own in
//! shared places").
//!
//! What can be tagged is the tags' own rule (`tags::taggable`), and calling
//! cards and landmarks count only while the user shares them, as in the
//! inventory's tools. A call is read and checked in [`plan`], then done at
//! once, as one step of the tags' own journal: the link's Undo takes that
//! step back while it is the newest. Later, the step is the user's to reach in
//! the Tags window, and the log says what it did ([`Did`]). What changes a tag
//! itself, deleting, renaming or joining it with all under it, is in [`whole`].

use super::inventory::{missing, note_next, number, personal};
use super::{Context, Provider};
use crate::world::inventory::Inventory;
use crate::world::inventory::actions as rules;
use crate::world::inventory::tags::lost::{Found, lost};
use crate::world::inventory::tags::{self, Change, StepId, StepUndo, TagId, TagPath, Tags};
use aurora_mcp::approval::Proposal;
use aurora_mcp::core::Answered;
use aurora_mcp::history::{Described, pack};
use aurora_mcp::job::{JobId, Undoable};
use aurora_mcp::output::Output;
use aurora_mcp::spec::{EntityKind, Flag, Flags, Scope};
use aurora_mcp::{Applied, ApprovedCall, CallResult, Refusal, ToolSpec};
use plan::{Act, Given, MAX_TAGS, Plan};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;
use whole::{Held, Whole};

/// The tags of one answer: a whole hierarchy, most of the time.
const MAX_ROWS: i64 = 1000;
const DEFAULT_ROWS: i64 = 200;
const TRASH: i32 = 14;

const OFF: Refusal = Refusal::Tool("The user has turned off inventory tags in the viewer's Preferences.");
const LOADING: Refusal = Refusal::Tool("The tags are not loaded yet: try again in a moment.");
const READ_ONLY: Refusal =
    Refusal::Tool("The tags can be read, not changed: their file comes from a newer version of the viewer, or cannot be written.");
const CHANGED: Refusal =
    Refusal::Tool("The tags changed since the request was made: nothing was changed. Look at tags_list and ask again if it still applies.");
const REFUSED: Refusal = Refusal::Tool("The viewer could not change the tags.");

const TOOLS: &[ToolSpec] = &[
    ToolSpec {
        name: "tags_list",
        description: "The user's own tags on their inventory items, a private hierarchy written with dots (object.prim is under \
object), by path. `items` counts those under each tag, what is under it included, as inventory_search finds them; `directly` \
those with that very tag. Read further with `offset`.",
        schema: list_schema,
        scope: Scope::INVENTORY,
        flags: Flags::NONE,
        requires: &[],
        accepts: &[],
        each: None,
        folders: false,
        sets_in: None,
        unasked: false,
    },
    ToolSpec {
        name: "tags_create",
        description: "Make tags, up to 100 at once with those above them, before anything has them: a whole hierarchy in one \
call. The user sees their names. To make a tag and put it on items, tags_assign alone does both. Tags are only on this \
computer: nothing in Second Life changes. undo_last_batch removes them.",
        schema: create_schema,
        scope: Scope::INVENTORY,
        flags: Flags::of(&[Flag::ChangesLocal]),
        requires: &[],
        accepts: &[],
        each: None,
        folders: false,
        sets_in: None,
        unasked: true,
    },
    ToolSpec {
        name: "tags_change",
        description: "Put tags on inventory items and take others off, in one request and one undo: the way to correct or refine \
tags. Each of `changes` puts all of its `add` on all of its items and takes all of its `remove` off them; one of the two may \
be left out. As in tags_assign, a tag to add that does not exist is made; as in tags_unassign, only the very tags to remove \
come off. The items are `ids`, a `set`, or those inside `folders` at any depth. An item with a tag needs none of those above it: a search finds it under them too. undo_last_batch takes it all \
back. Each tag put on or taken off each item is one change, and so is each tag made.",
        schema: change_schema,
        scope: Scope::INVENTORY,
        flags: Flags::of(&[Flag::ChangesLocal]),
        requires: &[],
        accepts: &[EntityKind::Item],
        each: Some("changes"),
        folders: true,
        sets_in: None,
        unasked: true,
    },
    ToolSpec {
        name: "tags_assign",
        description: "Put tags on inventory items, thousands at once if need be: give the `set` of an inventory_search rather \
than its ids, or `folders` for the items inside them at any depth. Each of `changes` puts all of its `tags` on all of its items. A tag that does not exist is made, and shown as \
new. What has the tag already, or cannot have one (folders, what is in the Trash), is left out and counted. The items stay \
where they are. undo_last_batch takes it back. Each tag on each item is one change, and so is each tag made.",
        schema: assign_schema,
        scope: Scope::INVENTORY,
        flags: Flags::of(&[Flag::ChangesLocal]),
        requires: &[],
        accepts: &[EntityKind::Item],
        each: Some("changes"),
        folders: true,
        sets_in: None,
        unasked: true,
    },
    ToolSpec {
        name: "tags_unassign",
        description: "Take tags off inventory items, as many as tags_assign puts them on, by `ids`, by a `set`, or by the \
`folders` they are in at any depth. Only the very tags given: to clear a \
branch, name each of its tags. The tags themselves stay. undo_last_batch takes it back. Each tag taken off each \
item is one change.",
        schema: unassign_schema,
        scope: Scope::INVENTORY,
        flags: Flags::of(&[Flag::ChangesLocal]),
        requires: &[],
        accepts: &[EntityKind::Item],
        each: Some("changes"),
        folders: true,
        sets_in: None,
        unasked: true,
    },
    ToolSpec {
        name: "tags_rename",
        description: "Rename tags, or move them elsewhere in the hierarchy, up to 100 in one request: all of them or none. Each \
goes with what is under it, and the items keep their tags under the new names. They are done in the order given: two tags \
swap names through a third one. A name that a tag has already is refused: tags_merge joins two. The user's saved searches \
follow the new names. undo_last_batch takes it back, in the saved searches too. Each tag renamed, made or moved along is \
one change.",
        schema: rename_schema,
        scope: Scope::INVENTORY,
        flags: Flags::of(&[Flag::ChangesLocal]),
        requires: &[],
        accepts: &[],
        each: None,
        folders: false,
        sets_in: None,
        unasked: true,
    },
    ToolSpec {
        name: "tags_merge",
        description: "Join a tag to another one that is there: the items of `from` get `into`, those of a tag under `from` the \
one of the same name under `into`, made if need be; then `from` and what is under it are gone. One merge a call. The user's \
saved searches for `from` look for `into` from then on. The user is always asked to approve it, because it cannot be \
wholly undone: undo_last_batch brings `from` back on its items, but does not turn those searches back.",
        schema: merge_schema,
        scope: Scope::INVENTORY,
        flags: Flags::of(&[Flag::ChangesLocal]),
        requires: &[],
        accepts: &[],
        each: None,
        folders: false,
        sets_in: None,
        unasked: false,
    },
    ToolSpec {
        name: "tags_delete",
        description: "Delete tags, up to 100 in one request, each with all that is under it: they come off every item that has \
them. The items themselves stay. To take a tag off some items only, use tags_unassign. undo_last_batch \
brings the tags back on all their items, those that are not in the inventory or not loaded too, which tags_assign cannot \
tag. Each tag that goes is one change, and so is each tag an item loses.",
        schema: delete_schema,
        scope: Scope::INVENTORY,
        flags: Flags::of(&[Flag::ChangesLocal]),
        requires: &[],
        accepts: &[],
        each: None,
        folders: false,
        sets_in: None,
        unasked: true,
    },
];

fn list_schema() -> Value {
    json!({ "type": "object", "properties": {
        "under": { "type": "string", "description": "Only this tag and what is under it." },
        "offset": { "type": "integer", "minimum": 0 },
        "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ROWS, "description": "Default: 200." },
    } })
}

fn paths_schema(what: &str) -> Value {
    json!({ "type": "array", "minItems": 1, "maxItems": MAX_TAGS, "items": { "type": "string" }, "description": what })
}

fn create_schema() -> Value {
    json!({ "type": "object", "properties": {
        "tags": paths_schema("Whole paths, such as style.modern.kitchen: letters, digits, - and _, 48 characters between two dots, 8 levels, 200 characters in all. Upper case and spaces are changed to lower case and -."),
    }, "required": ["tags"] })
}

fn changes_schema(tags: &str) -> Value {
    json!({ "type": "object", "properties": {
        "changes": { "type": "array", "minItems": 1, "items": {
            "type": "object",
            "properties": { "tags": paths_schema(tags) },
            "required": ["tags"],
        } },
    }, "required": ["changes"] })
}

fn change_schema() -> Value {
    json!({ "type": "object", "properties": {
        "changes": { "type": "array", "minItems": 1, "items": {
            "type": "object",
            "properties": {
                "add": paths_schema("Whole paths of the tags to put on, there already or to be made."),
                "remove": paths_schema("Whole paths of the tags to take off, none of them in `add`."),
            },
        } },
    }, "required": ["changes"] })
}

fn assign_schema() -> Value {
    changes_schema("Whole paths, there already or to be made.")
}

fn unassign_schema() -> Value {
    changes_schema("Whole paths of tags that are there.")
}

fn rename_schema() -> Value {
    json!({ "type": "object", "properties": {
        "renames": { "type": "array", "minItems": 1, "maxItems": MAX_TAGS, "items": {
            "type": "object",
            "properties": {
                "tag": { "type": "string", "description": "The whole path of a tag that is there." },
                "to": { "type": "string", "description": "Its new whole path, not its last part alone: those above it are made if need be." },
            },
            "required": ["tag", "to"],
            "additionalProperties": false,
        } },
    }, "required": ["renames"] })
}

fn merge_schema() -> Value {
    json!({ "type": "object", "properties": {
        "from": { "type": "string", "description": "The whole path of the tag that goes." },
        "into": { "type": "string", "description": "The whole path of the tag that stays: one that is there, not under `from`." },
    }, "required": ["from", "into"] })
}

fn delete_schema() -> Value {
    json!({ "type": "object", "properties": {
        "tags": paths_schema("Whole paths of tags that are there. What is under them goes too, named or not."),
    }, "required": ["tags"] })
}

/// What a request that waits is about.
#[derive(Debug)]
enum Asked {
    Items(Plan),
    Whole(Whole),
}

/// What a job did, for its undo.
#[derive(Debug)]
struct Record {
    step: StepId,
    what: Done,
    /// The things it changed, each once; the tags, when it is about them only.
    /// (counted once: it is asked at each frame)
    things: u32,
    /// What an undo left as it is.
    left: u32,
}

#[derive(Debug)]
enum Done {
    Items {
        /// Each tag, and the items it was put on or taken off. None: it only
        /// made tags.
        done: Vec<Given>,
        /// The tags it made.
        made: Vec<TagPath>,
    },
    Whole(Whole),
}

#[derive(Default)]
pub struct TagsProvider {
    plans: HashMap<JobId, Asked>,
    records: HashMap<JobId, Record>,
    /// What each job did, until the core takes it for the log.
    did: HashMap<JobId, Vec<Value>>,
}

/// The tags, when an assistant may use them now.
pub(super) fn open<'a>(cx: &'a Context<'_>) -> Result<&'a Tags, Refusal> {
    let tags = &cx.world.inventory.tags;
    match () {
        () if !cx.tags_on => Err(OFF),
        () if !tags.ready() => Err(LOADING),
        () => Ok(tags),
    }
}

fn editable(cx: &Context<'_>) -> Result<(), Refusal> {
    if open(cx)?.read_only() { Err(READ_ONLY) } else { Ok(()) }
}

fn count(n: usize) -> Output {
    Output::Int(n as i64)
}

fn paths<'a>(tags: impl IntoIterator<Item = &'a TagPath>) -> Output {
    Output::List(tags.into_iter().map(|tag| Output::yours(tag.as_str())).collect())
}

impl Provider for TagsProvider {
    fn tools(&self) -> Vec<ToolSpec> {
        TOOLS.to_vec()
    }

    fn kind(&self) -> Option<&'static str> {
        Some("tags")
    }

    fn call(&mut self, cx: &mut Context<'_>, _job: JobId, call: &ApprovedCall) -> CallResult {
        let answer = match call.tool() {
            "tags_list" => open(cx).and_then(|_| list(&cx.world.inventory, call.arguments(), call.friends_and_places())),
            _ => Err(Refusal::UnknownTool),
        };
        answer.map_or_else(CallResult::Refused, CallResult::Done)
    }

    fn prepare(&mut self, cx: &mut Context<'_>, job: JobId, call: &ApprovedCall) -> Result<Proposal, Refusal> {
        editable(cx)?;
        let inv = &cx.world.inventory;
        let (asked, proposal) = if Whole::is_for(call.tool()) {
            let whole = Whole::of(&inv.tags, call)?;
            let proposal = whole.request(&inv.tags);
            (Asked::Whole(whole), proposal)
        } else {
            let (plan, proposal) = Plan::of(inv, call)?;
            (Asked::Items(plan), proposal)
        };
        self.plans.insert(job, asked);
        Ok(proposal)
    }

    fn discard(&mut self, _cx: &mut Context<'_>, job: JobId) {
        self.plans.remove(&job);
    }

    /// All of it, at once: a step of the tags is made whole or not at all.
    fn apply(&mut self, cx: &mut Context<'_>, job: JobId, call: &ApprovedCall) -> Applied {
        let Some(asked) = self.plans.remove(&job) else {
            return Applied::Refused(Refusal::UnknownJob);
        };
        if let Err(why) = editable(cx) {
            return Applied::Refused(why);
        }
        let plan = match asked {
            Asked::Items(plan) => plan,
            Asked::Whole(whole) => return self.apply_whole(&mut cx.world.inventory, job, call, whole),
        };
        let inv = &mut cx.world.inventory;
        if !plan.still_holds(&inv.tags) {
            return Applied::Refused(CHANGED);
        }
        let started = std::time::Instant::now();
        let (done, left) = plan.now(inv, call.friends_and_places());
        let only_makes = plan.gives.is_empty();
        // (not one whose items were all moved to the Trash since)
        let used = |tag: &&TagPath| only_makes || done.iter().any(|given| given.tag.is_or_under(tag));
        let made: Vec<TagPath> = plan.makes.iter().filter(used).cloned().collect();
        let changes: Vec<Change> = if only_makes {
            made.iter().map(|tag| Change::Create { tag: tag.clone() }).collect()
        } else {
            let change = |given: &Given| match given.act {
                Act::Tagged => Change::Assign {
                    items: given.items.iter().filter_map(|item| tags::snapshot(inv, item.id)).collect(),
                    tag: given.tag.clone(),
                },
                Act::Untagged => Change::Unassign {
                    items: given.items.iter().map(|item| item.subject).collect(),
                    tag: given.tag.clone(),
                },
            };
            done.iter().map(change).collect()
        };
        let step = match inv.tags.step(changes, true) {
            Ok(Some(step)) => step,
            Ok(None) => return Applied::Refused(Refusal::NothingToChange),
            Err(why) => {
                log::warn!("agent link: {job}: tags not changed: {why:?}");
                return Applied::Refused(REFUSED);
            }
        };
        let mut rows: Vec<Value> = made.iter().map(|tag| Did::tag(Word::TagMade, tag)).collect();
        let kinds = kinds_of(inv, done.iter().chain(&left));
        for given in &done {
            Did::things(
                &mut rows,
                &kinds,
                given.act.word(),
                &given.tag,
                given.items.iter().map(|item| item.id),
            );
        }
        for given in &left {
            Did::things(&mut rows, &kinds, Word::Left, &given.tag, given.items.iter().map(|item| item.id));
        }
        self.did.insert(job, rows);
        let changed: HashSet<Uuid> = done.iter().flat_map(|given| &given.items).map(|item| item.subject).collect();
        let things = if only_makes { made.len() } else { changed.len() };
        let things = u32::try_from(things).unwrap_or(u32::MAX);
        log::info!(
            "agent link: {job}: tags changed on {things} things in {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
        let mut output = Vec::new();
        if !only_makes {
            output.push(("done", Output::Int(i64::from(things))));
            let still: HashSet<Uuid> = left.iter().flat_map(|given| &given.items).map(|item| item.subject).collect();
            output.push(("left_as_they_are", count(still.difference(&changed).count())));
        }
        if !made.is_empty() {
            output.push(("new_tags", paths(&made)));
        }
        let record = Record {
            step,
            what: Done::Items { done, made },
            things,
            left: 0,
        };
        self.records.insert(job, record);
        Applied::Done(Output::Map(output))
    }

    fn undoable(&mut self, cx: &Context<'_>, job: JobId) -> Option<Undoable> {
        let record = self.records.get(&job)?;
        let tags = &cx.world.inventory.tags;
        let mut since = tags.steps_since(record.step)?;
        let ours = |step: StepId| self.records.values().any(|record| record.step == step);
        Some(Undoable {
            things: record.things,
            // (its own later changes are undone first)
            superseded: !since.all(ours) || !tags.ready() || tags.read_only(),
        })
    }

    /// What cannot be put back is counted as left: it never keeps the changes
    /// of other tools from going back.
    fn undo(&mut self, cx: &mut Context<'_>, job: JobId, target: JobId) -> Applied {
        let Some(record) = self.records.get_mut(&target) else {
            return Applied::Refused(Refusal::NothingToUndo);
        };
        let inv = &mut cx.world.inventory;
        // (what a delete or a merge took off, or put on, is not in the record)
        let before = match &record.what {
            Done::Whole(whole) => Some(Held::of(inv, &whole.touches())),
            Done::Items { .. } => None,
        };
        let undone = inv.tags.undo_step(record.step);
        if undone != StepUndo::Undone {
            log::info!("agent link: {job}: the tags of {target} stay as they are: {undone:?}");
        }
        let (done, made) = match (&record.what, before) {
            (Done::Items { done, made }, _) => (done, made),
            (Done::Whole(whole), before) => {
                let (mut rows, back, left) = if undone == StepUndo::Undone {
                    (whole.rows_back(), record.things, 0)
                } else {
                    (whole.rows_left(), 0, record.things)
                };
                if let Some(before) = before {
                    before.changes(&Held::of(inv, &whole.touches()), &mut rows);
                }
                record.left = left;
                self.did.insert(job, rows);
                let count = |n| Output::Int(i64::from(n));
                return Applied::Done(Output::Map(vec![("put_back", count(back)), ("left_as_they_are", count(left))]));
            }
        };
        let mut rows = Vec::new();
        for tag in made {
            let gone = inv.tags.find(tag).is_none();
            rows.push(Did::tag(if gone { Word::TagRemoved } else { Word::Left }, tag));
        }
        // what the tags say now, not what was asked for
        let kinds = kinds_of(inv, done);
        let (mut back, mut left) = (HashSet::new(), HashSet::new());
        for given in done {
            let tag = inv.tags.find(&given.tag);
            let (put_back, stays): (Vec<plan::Item>, Vec<plan::Item>) = given.items.iter().partition(|item| {
                let held = tag.is_some_and(|tag| inv.tags.of(item.subject).contains(&tag));
                !given.act.is_done(held)
            });
            back.extend(put_back.iter().map(|item| item.subject));
            left.extend(stays.iter().map(|item| item.subject));
            for (word, items) in [(given.act.back(), put_back), (Word::Left, stays)] {
                Did::things(&mut rows, &kinds, word, &given.tag, items.iter().map(|item| item.id));
            }
        }
        let (back, left) = if done.is_empty() {
            let left = made.iter().filter(|tag| inv.tags.find(tag).is_some()).count();
            (made.len() - left, left)
        } else {
            (back.difference(&left).count(), left.len())
        };
        record.left = u32::try_from(left).unwrap_or(u32::MAX);
        self.did.insert(job, rows);
        Applied::Done(Output::Map(vec![("put_back", count(back)), ("left_as_they_are", count(left))]))
    }

    fn undone(&mut self, target: JobId) -> u32 {
        self.records.remove(&target).map_or(0, |record| record.left)
    }

    fn forget(&mut self, job: JobId) {
        self.records.remove(&job);
    }

    fn changes(&mut self, job: JobId) -> Vec<Value> {
        self.did.remove(&job).unwrap_or_default()
    }

    fn describe(&self, cx: &Context<'_>, things: &[Value], friends_and_places: bool) -> Vec<Described> {
        describe(&cx.world.inventory, things, friends_and_places)
    }
}

impl TagsProvider {
    /// All of it, at once, when it is still what the user read.
    fn apply_whole(&mut self, inv: &mut Inventory, job: JobId, call: &ApprovedCall, whole: Whole) -> Applied {
        if Whole::of(&inv.tags, call).as_ref() != Ok(&whole) {
            return Applied::Refused(CHANGED);
        }
        let started = std::time::Instant::now();
        let touches = whole.touches();
        let before = Held::of(inv, &touches);
        let step = match whole.make(&mut inv.tags) {
            Ok(Some(step)) => step,
            Ok(None) => return Applied::Refused(Refusal::NothingToChange),
            Err(why) => {
                log::warn!("agent link: {job}: tags not changed: {why:?}");
                return Applied::Refused(REFUSED);
            }
        };
        let mut rows = whole.rows();
        before.changes(&Held::of(inv, &touches), &mut rows);
        self.did.insert(job, rows);
        let tags = whole.count();
        log::info!(
            "agent link: {job}: {tags} tags changed whole in {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
        let record = Record {
            step,
            what: Done::Whole(whole),
            things: u32::try_from(tags).unwrap_or(u32::MAX),
            left: 0,
        };
        self.records.insert(job, record);
        // (those under the ones named are counted too)
        Applied::Done(Output::Map(vec![("tags_changed", count(tags))]))
    }
}

/// `tags_list`. What the user does not share now is not counted, and a tag
/// that is on nothing else is not named.
fn list(inv: &Inventory, args: &Value, friends_and_places: bool) -> Result<Answered, Refusal> {
    let offset = number(args, "offset", 0..=i64::from(u32::MAX))?.unwrap_or(0) as usize;
    let limit = number(args, "limit", 1..=MAX_ROWS)?.unwrap_or(DEFAULT_ROWS) as usize;
    let tags = &inv.tags;
    let mut wanted: Vec<TagId> = match args.get("under").filter(|value| !value.is_null()) {
        None => tags.roots().iter().flat_map(|root| tags.subtree(*root)).collect(),
        Some(under) => {
            let path = under.as_str().and_then(|under| TagPath::parse(under).ok());
            let tag = path.and_then(|path| tags.find(&path));
            tags.subtree(tag.ok_or(Refusal::Tool("There is no such tag."))?)
        }
    };
    let trash = rules::system(inv, TRASH);
    // the user's own, the Trash left out, as a search without options looks
    let mine = |id| {
        let mut around = rules::ancestors(inv, id);
        around.by_ref().take_while(|at| Some(*at) != trash).any(|at| at == inv.root)
    };
    let (mut branch, mut own): (HashMap<TagId, usize>, HashMap<TagId, usize>) = Default::default();
    let mut withheld: HashSet<TagId> = HashSet::new();
    let mut tagged = 0;
    for (id, item) in &inv.items {
        let held = tags.of(*id);
        if held.is_empty() || !mine(*id) {
            continue;
        }
        let mut around: Vec<TagId> = held
            .iter()
            .flat_map(|tag| std::iter::successors(Some(*tag), |tag| tags.parent(*tag)))
            .collect();
        around.sort_unstable();
        around.dedup();
        if !friends_and_places && personal(inv, item) {
            withheld.extend(around);
            continue;
        }
        tagged += 1;
        held.iter().for_each(|tag| *own.entry(*tag).or_default() += 1);
        around.iter().for_each(|tag| *branch.entry(*tag).or_default() += 1);
    }
    let all = wanted.len();
    wanted.retain(|tag| branch.contains_key(tag) || !withheld.contains(tag));
    let rows = wanted.iter().skip(offset).take(limit).map(|tag| {
        let of = |counts: &HashMap<TagId, usize>| count(counts.get(tag).copied().unwrap_or(0));
        Output::Map(vec![
            ("tag", Output::yours(tags.path(*tag).as_str())),
            ("items", of(&branch)),
            ("directly", of(&own)),
        ])
    });
    let mut output = vec![
        ("total", count(wanted.len())),
        ("tagged_items", count(tagged)),
        ("tags", Output::List(rows.collect())),
    ];
    if all > wanted.len() {
        output.push(("friends_and_places_left_out", count(all - wanted.len())));
    }
    if tags.read_only() {
        output.push(("read_only", Output::Bool(true)));
    }
    note_next(&mut output, offset + limit, wanted.len());
    Ok(Answered {
        output: Output::Map(output),
        found: None,
        incomplete: missing(inv) != "gone",
    })
}

/// What became of a thing, or of a tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Word {
    Tagged,
    Untagged,
    /// It had the tag already, or not any more; or an undo came too late.
    #[serde(rename = "left_as_it_was")]
    Left,
    TagMade,
    TagRemoved,
    /// With what is under it: `to` is its name since.
    TagRenamed,
    /// Its items have `to` instead.
    TagMerged,
}

impl Word {
    fn label(self) -> &'static str {
        match self {
            Word::Tagged => "tagged",
            Word::Untagged => "untagged",
            Word::Left => "left_as_it_was",
            Word::TagMade => "tag_made",
            Word::TagRemoved => "tag_removed",
            Word::TagRenamed => "tag_renamed",
            Word::TagMerged => "tag_merged",
        }
    }
}

/// What a job did, as the log keeps it: a tag, by its path (it has no other
/// name to look up later), and the item, one row standing for all the items
/// that became the same ([`pack`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Did {
    did: Word,
    tag: String,
    /// The name it was given, or the tag it was joined to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    /// None: the row is about the tag itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<Uuid>,
    /// A calling card or a landmark: once it is gone, nothing else says so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    personal: bool,
    /// The item was not there, and nothing said whether it was one of these.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    kind_unknown: bool,
}

impl Did {
    fn tag(did: Word, tag: &TagPath) -> Value {
        json!({ "did": did, "tag": tag.as_str() })
    }

    fn tag_to(did: Word, tag: &TagPath, to: &TagPath) -> Value {
        json!({ "did": did, "tag": tag.as_str(), "to": to.as_str() })
    }

    /// The rows of all of `items`, by what `kinds` knows of each.
    fn things(rows: &mut Vec<Value>, kinds: &HashMap<Uuid, bool>, did: Word, tag: &TagPath, items: impl IntoIterator<Item = Uuid>) {
        let (mut others, mut theirs, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
        for id in items {
            match kinds.get(&id) {
                Some(false) => others.push(id),
                Some(true) => theirs.push(id),
                None => unknown.push(id),
            }
        }
        for (items, mark) in [(others, None), (theirs, Some("personal")), (unknown, Some("kind_unknown"))] {
            if items.is_empty() {
                continue;
            }
            let mut row = Did::tag(did, tag);
            if let Some(mark) = mark {
                row[mark] = json!(true);
            }
            rows.push(pack(row, items));
        }
    }
}

/// Which of `items` are calling cards or landmarks, and which are not. An item
/// that is gone is what it was when it was tagged; one that is only not loaded
/// yet, or that a broken link still points at, is not in the answer.
fn kinds(inv: &Inventory, items: &HashSet<Uuid>) -> HashMap<Uuid, bool> {
    let here = |id: &Uuid| Some((*id, personal(inv, inv.items.get(id)?)));
    let mut kinds: HashMap<Uuid, bool> = items.iter().filter_map(here).collect();
    if kinds.len() < items.len()
        && let Found::Items(gone) = lost(inv)
    {
        let gone = gone.into_iter().filter(|gone| items.contains(&gone.id));
        kinds.extend(gone.map(|gone| (gone.id, matches!(gone.kind, 2 | 3))));
    }
    kinds
}

/// The same for the things a call gave.
fn kinds_of<'a>(inv: &Inventory, given: impl IntoIterator<Item = &'a Given>) -> HashMap<Uuid, bool> {
    kinds(inv, &given.into_iter().flat_map(|given| &given.items).map(|item| item.id).collect())
}

/// Rows of the log as they may be told now.
fn describe(inv: &Inventory, things: &[Value], friends_and_places: bool) -> Vec<Described> {
    let word = std::cell::OnceCell::new();
    let absent = || (*word.get_or_init(|| missing(inv)), Output::Bool(true));
    let tell = |thing: &Value| {
        // (a damaged id is not the tag itself)
        let whole = thing.get("id").is_none_or(|id| !id.is_null());
        let Some(row) = Did::deserialize(thing).ok().filter(|_| whole) else {
            return Described::Unreadable;
        };
        let item = row.id.and_then(|id| inv.items.get(&id));
        if !friends_and_places && (row.personal || item.is_some_and(|it| personal(inv, it))) {
            return Described::FriendOrPlace;
        }
        // (once it is loaded, the item itself says it)
        if !friends_and_places && row.kind_unknown && item.is_none() {
            return Described::KindUnknown;
        }
        let known = TagPath::parse(&row.tag).is_ok_and(|tag| inv.tags.find(&tag).is_some());
        let mut told = vec![("did", Output::Label(row.did.label())), ("tag", Output::yours(row.tag))];
        if let Some(to) = row.to {
            told.push(("to", Output::yours(to)));
        }
        if !known && inv.tags.ready() {
            told.push(("no_such_tag_now", Output::Bool(true)));
        }
        if let Some(id) = row.id {
            told.push(("id", Output::Item(id)));
            told.push(item.map_or_else(absent, |it| ("name", Output::yours(&it.name))));
        }
        Described::Shown(Output::Map(told))
    };
    things.iter().map(tell).collect()
}

mod plan;
#[cfg(test)]
mod tests;
mod whole;
