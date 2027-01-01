//! Agent Link's outfit tools: what the user wears and where, things of their
//! own inventory put on and taken off, and putting that back.
//!
//! The user's own windows do the same through the same plan
//! (`world::appearance::plan`) and the same sends (`App::change_outfit`).
//! What is stricter here: nothing is left to be refused half-way, so an item
//! that cannot be worn refuses the call; and the request the user approves
//! names what comes off or moves too, worked out by the viewer. If that is no
//! longer true when the change is sent, it is not sent.
//!
//! The server says that the outfit is written, never what became of an
//! object: a tool looks at the avatar, and says which things it did not see.
//! No alert is read: their texts are for people, and not always about this.

use super::inventory::{flag, number};
use super::{AgentCmd, Context, Dressed, Provider};
use crate::ui::appearance::items::{point_name, worn_items};
use crate::world::World;
use crate::world::appearance::{self, Action, WearRequest};
use crate::world::bridge;
use crate::world::dressing::{self, Difference, NotWearable};
use crate::world::inventory::Inventory;
use aurora_mcp::approval::{Line, Proposal, Shown};
use aurora_mcp::budget::CHUNK;
use aurora_mcp::core::Answered;
use aurora_mcp::diff::{self, Delta, Thing, Worn};
use aurora_mcp::history::Described;
use aurora_mcp::job::{JobId, JobSpec, Step, Tick, Undoable};
use aurora_mcp::output::Output;
use aurora_mcp::spec::{EntityKind, Flag, Flags, Scope};
use aurora_mcp::{Applied, ApprovedCall, CallResult, Refusal, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// The things one call names.
const MAX_ITEMS: usize = 20;
/// The objects `appearance::plan` lets an outfit hold, whatever the account
/// allows.
const PLAN_LIMIT: usize = 38;
/// The time a job may run, its waits for the user left out.
const TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Without an answer of the server after this long, a job gives up.
const ANSWER: Duration = Duration::from_secs(60);
/// The time the objects have to come on or off once the outfit is written,
/// and what each one adds to it.
const SETTLE: Duration = Duration::from_secs(20);
const SETTLE_EACH: Duration = Duration::from_secs(3);

const LOADING: Refusal = Refusal::Tool("The outfit is still loading: try again in a moment.");
const TOO_MANY: Refusal = Refusal::Tool("At most 20 items at once.");
const UNKNOWN: Refusal = Refusal::Tool("One of the ids is not an item of the user's inventory.");
const LIBRARY: Refusal = Refusal::Tool("An item of the Library cannot be worn from here: only the user's own can.");
const IN_TRASH: Refusal = Refusal::Tool("One of the items is in the Trash.");
const LINK: Refusal = Refusal::Tool("One of the items is a link: give the item it leads to (`original` in inventory_items).");
const GESTURE: Refusal = Refusal::Tool("A gesture is not worn: this tool takes clothing, body parts and objects.");
const KIND: Refusal = Refusal::Tool("One of the items is neither clothing, nor a body part, nor an object.");
const SEVERAL: Refusal = Refusal::Tool("One of the items holds several objects in one: Second Life refuses to attach it.");
const BRIDGE: Refusal = Refusal::Tool("The viewer's own scripting bridge stays as it is.");
const BODY_PART: Refusal = Refusal::Tool("A body part cannot be taken off, only replaced: wear another one of its kind.");
const POINT_KIND: Refusal = Refusal::BadArguments("`point` is for objects only: wear clothing and body parts in another call.");
const NO_POINT: Refusal = Refusal::BadArguments("There is no such attachment point: see attach_points.");
const NO_SAVED_POINT: Refusal =
    Refusal::Tool("One of the objects was never worn, so what it would replace is not known: give `point`, or do not replace.");
const ONE_EACH: Refusal = Refusal::Tool("Several of these objects would replace each other on one point: replace with one, then add.");
const LIMIT: Refusal = Refusal::Tool("That is more attachments than the user can wear: take something off first.");
const CANNOT: Refusal = Refusal::Tool("The outfit cannot be changed that way.");
const CHANGED: Refusal = Refusal::Tool("The outfit changed since the user was asked: look at it and ask again.");
const NOT_SENT: Refusal = Refusal::Tool("The viewer could not make that change now. Nothing was changed.");
const REFUSED: Refusal = Refusal::Tool("The server refused the change. What was already done can be undone.");
const NO_ANSWER: Refusal = Refusal::Tool("The server did not answer in time. What was already done can be undone.");

const TOOLS: &[ToolSpec] = &[
    ToolSpec {
        name: "outfit_current",
        description: "What the user wears now: each item, whether it is an attachment, clothing or a body part, and \
where it is: its attachment point, or its type of clothing and its layer (0 closest to the body). Attachments an \
experience put on for a while are listed apart. `incomplete` means the outfit is still loading.",
        schema: nothing,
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
        name: "attach_points",
        description: "Every point an object can be worn on, of the body or of the screen (HUD), its id, and what is \
worn on it now.",
        schema: nothing,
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
        name: "outfit_wear",
        description: "Put on clothing, body parts or objects of the user's own inventory, at most 20 at once. They \
are added to what is worn, unless `replace` is true: then clothing takes the place of the top layer of its type, and \
an object of what is on its point. A body part always replaces the one of its kind. An object goes to `point`, or to \
where it was last worn; one that is worn already and given a `point` moves there. The user approves each call, and is \
shown all that comes off or moves. Others see the result. It can be undone with undo_last_batch.",
        schema: wear_schema,
        scope: Scope::INVENTORY,
        flags: Flags::of(&[Flag::ReachesGrid, Flag::ChangesOwnAvatar]),
        requires: &[],
        accepts: &[EntityKind::Item],
        each: None,
        folders: false,
        sets_in: None,
        unasked: false,
    },
    ToolSpec {
        name: "outfit_take_off",
        description: "Take off clothing or objects the user wears, at most 20 at once. They stay in the inventory. \
Body parts cannot be taken off. The user approves each call. Others see the result. It can be undone with \
undo_last_batch.",
        schema: nothing,
        scope: Scope::INVENTORY,
        flags: Flags::of(&[Flag::ReachesGrid, Flag::ChangesOwnAvatar]),
        requires: &[],
        accepts: &[EntityKind::Item],
        each: None,
        folders: false,
        sets_in: None,
        unasked: false,
    },
];

fn nothing() -> Value {
    json!({ "type": "object", "properties": {} })
}

fn wear_schema() -> Value {
    json!({ "type": "object", "properties": {
        "replace": { "type": "boolean", "description": "Take the place of what is there. Default: false." },
        "point": { "type": "integer", "minimum": 1, "maximum": 127, "description": "For objects only: the id of an attachment point." },
    } })
}

/// All an assistant can cause to the user's outfit.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Wear {
        items: Vec<Uuid>,
        replace: bool,
        /// 0: where each was last worn.
        point: u8,
    },
    TakeOff(Vec<Uuid>),
    /// For an undo only.
    PutBack {
        take_off: Vec<Uuid>,
        /// Each thing, and its attachment point (0 for clothing).
        wear: Vec<(Uuid, u8)>,
        /// The clothing, and its layer among its type, the lowest first.
        layers: Vec<(Uuid, usize)>,
    },
}

impl Change {
    /// The things it names.
    pub fn things(&self) -> usize {
        match self {
            Change::Wear { items, .. } | Change::TakeOff(items) => items.len(),
            Change::PutBack { take_off, wear, .. } => take_off.len() + wear.len(),
        }
    }

    /// The same, as the user's own windows ask for it.
    pub fn action(&self) -> Action {
        match self {
            Change::Wear { items, replace, point } => Action::WearItems {
                items: items.clone(),
                replace: *replace,
                point: *point,
            },
            Change::TakeOff(items) => Action::RemoveItems(items.clone()),
            Change::PutBack { take_off, wear, layers } => Action::PutBack {
                remove: take_off.clone(),
                wear: wear
                    .iter()
                    .map(|(item, point)| WearRequest {
                        item: *item,
                        replace: false,
                        point: *point,
                    })
                    .collect(),
                layers: layers.clone(),
            },
        }
    }

    /// Where it puts `item`; None: where it was last worn, which only the
    /// simulator knows for sure.
    fn point_of(&self, inv: &Inventory, item: Uuid) -> Option<u8> {
        match self {
            Change::Wear {
                point: 0, replace: true, ..
            } => dressing::saved_point(inv, item),
            Change::Wear { point, .. } => Some(*point).filter(|point| *point != 0),
            Change::TakeOff(_) | Change::PutBack { .. } => None,
        }
    }
}

/// What `change` would do now, all of it; None: it cannot be done.
fn effect(world: &World, change: &Change) -> Option<Difference> {
    let inv = &world.inventory;
    let worn = world.outfit_attachment_points();
    let action = change.action();
    let requests = appearance::attachments_for_action(inv, world.agent_id, &action);
    let (plan, _) = appearance::plan(inv, action, &worn)
        .inspect_err(|why| log::info!("agent link: no such outfit change: {why}"))
        .ok()?;
    Some(dressing::difference(inv, &plan, &requests, &worn))
}

/// The outfit is known: what is worn, and what each thing is.
fn loaded(world: &World) -> bool {
    let inv = &world.inventory;
    !world.outfit_restoring()
        && appearance::cof(inv).is_some_and(|cof| appearance::complete(inv, cof))
        && world.outfit_attachment_items().iter().all(|id| inv.items.contains_key(id))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Attachment,
    Clothing,
    BodyPart,
}

impl Kind {
    fn of(asset_type: i32) -> Option<Kind> {
        match asset_type {
            5 => Some(Kind::Clothing),
            6 => Some(Kind::Attachment),
            13 => Some(Kind::BodyPart),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Attachment => "attachment",
            Kind::Clothing => "clothing",
            Kind::BodyPart => "body_part",
        }
    }
}

/// The wearable types, by their number (LLWearableType).
const TYPES: [&str; 17] = [
    "shape",
    "skin",
    "hair",
    "eyes",
    "shirt",
    "pants",
    "shoes",
    "socks",
    "jacket",
    "gloves",
    "undershirt",
    "underpants",
    "skirt",
    "alpha",
    "tattoo",
    "physics",
    "universal",
];

/// Where a worn thing is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Place {
    kind: Kind,
    /// The attachment point, or the wearable type.
    slot: u8,
    /// Of clothing: its place among the layers of its type, 0 closest to the
    /// body.
    layer: usize,
}

impl Place {
    fn same_slot(&self, other: &Place) -> bool {
        self.kind == other.kind && self.slot == other.slot
    }
}

type Outfit = HashMap<Uuid, Place>;

/// What is worn now: the clothing and the body parts by the Current Outfit,
/// the objects by the avatar itself.
fn outfit(world: &World) -> Outfit {
    let inv = &world.inventory;
    let mut outfit: Outfit = world
        .outfit_attachment_points()
        .into_iter()
        .map(|(id, slot)| {
            let kind = Kind::Attachment;
            (id, Place { kind, slot, layer: 0 })
        })
        .collect();
    let links = appearance::cof(inv)
        .map(|cof| appearance::folder_links(inv, cof))
        .unwrap_or_default();
    let mut clothing: Vec<(u8, (u32, String), Uuid)> = Vec::new();
    for link in links.iter().filter(|link| !link.folder) {
        let Some(item) = inv.items.get(&link.target) else { continue };
        let slot = (item.flags & 0xff) as u8;
        match Kind::of(item.asset_type) {
            Some(Kind::Clothing) => clothing.push((slot, appearance::layer_rank(link, u32::from(slot)), item.id)),
            Some(kind @ Kind::BodyPart) => {
                outfit.insert(item.id, Place { kind, slot, layer: 0 });
            }
            _ => {}
        }
    }
    clothing.sort();
    for of_type in clothing.chunk_by(|a, b| a.0 == b.0) {
        for (layer, (slot, _, id)) in of_type.iter().enumerate() {
            let kind = Kind::Clothing;
            outfit.insert(*id, Place { kind, slot: *slot, layer });
        }
    }
    outfit
}

/// Where a change left a thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    Off,
    /// On its point; None: an object whose point was not seen yet.
    On(Option<u8>),
}

/// One thing a job changed.
#[derive(Debug, Clone, Copy)]
struct Entry {
    item: Uuid,
    kind: Kind,
    before: Option<Place>,
    after: After,
    /// The assistant named it; else the change takes it along.
    asked: bool,
}

impl Entry {
    /// Where the change puts it, as far as the viewer can tell.
    fn planned(&self) -> Spot {
        match self.after {
            After::Off => Spot::NotWorn,
            After::On(Some(slot)) if self.kind == Kind::Attachment => Spot::At(Place {
                kind: self.kind,
                slot,
                layer: 0,
            }),
            After::On(_) => Spot::Somewhere,
        }
    }

    /// Its row of the request: the same thing, from where to where, as the
    /// one the log will have ([`Did::entry`]).
    fn delta(&self, inv: &Inventory) -> Delta {
        let to = match self.planned() {
            // clothing has no point: it goes among its type
            Spot::Somewhere if self.kind != Kind::Attachment => match inv.items.get(&self.item) {
                Some(item) => diff::Place::Worn(Worn::Layer((item.flags & 0xff) as u8)),
                None => Spot::Somewhere.place(),
            },
            spot => spot.place(),
        };
        Delta {
            along: !self.asked,
            ..Delta::own(self.item, Spot::of(self.before.as_ref()).place(), to)
        }
    }

    /// It is where the change put it.
    fn there(&self, now: &Outfit) -> bool {
        match (self.after, now.get(&self.item)) {
            (After::Off, place) => place.is_none(),
            (After::On(_), None) => false,
            (After::On(point), Some(place)) => self.kind != Kind::Attachment || point.is_none_or(|point| point == place.slot),
        }
    }

    /// It is as it was before the change.
    fn back(&self, now: &Outfit) -> bool {
        match (self.before, now.get(&self.item)) {
            (None, place) => place.is_none(),
            (Some(_), None) => false,
            (Some(before), Some(place)) => before.same_slot(place),
        }
    }
}

/// What a job did, for its undo.
#[derive(Debug, Default)]
struct Record {
    /// All that was worn before.
    before: Outfit,
    entries: Vec<Entry>,
    /// The change that was sent, and until when its objects may still come.
    request: Uuid,
    until: Option<Instant>,
    /// What an undo left as it is.
    left: u32,
}

impl Record {
    /// Keeps the points the simulator chose, as soon as they are seen.
    fn note_points(&mut self, now: &Outfit) {
        for entry in &mut self.entries {
            if let (After::On(None), Kind::Attachment, Some(place)) = (entry.after, entry.kind, now.get(&entry.item)) {
                entry.after = After::On(Some(place.slot));
            }
        }
    }

    fn settled(&self, now: &Outfit) -> bool {
        self.entries.iter().all(|entry| entry.there(now))
    }

    /// The change that puts back what is still where the job left it. An old
    /// thing goes back only to a place the user has not used since: a point
    /// or a type of clothing that holds nothing but what was there before,
    /// and what the job put there.
    fn put_back(&self, inv: &Inventory, now: &Outfit) -> Change {
        let ours = |id: &Uuid| {
            let entry = self.entries.iter().find(|entry| entry.item == *id);
            entry.is_some_and(|entry| entry.after != After::Off && entry.there(now))
        };
        let free = |item: Uuid, place: &Place| {
            now.iter()
                .filter(|(id, there)| **id != item && there.same_slot(place))
                .all(|(id, _)| ours(id) || self.before.get(id).is_some_and(|before| before.same_slot(place)))
        };
        let (mut take_off, mut wear, mut layers) = (Vec::new(), Vec::new(), Vec::new());
        for entry in self.entries.iter().filter(|entry| entry.there(now) && !entry.back(now)) {
            match entry.before {
                // a body part goes with the return of the one it replaced
                None if entry.kind == Kind::BodyPart => {}
                None => take_off.push(entry.item),
                Some(place) => {
                    let can = dressing::wearable(inv, entry.item, &HashSet::new()).is_ok();
                    if !can || !free(entry.item, &place) {
                        continue;
                    }
                    let point = if entry.kind == Kind::Attachment { place.slot } else { 0 };
                    wear.push((entry.item, point));
                    if entry.kind == Kind::Clothing {
                        layers.push((entry.item, place.layer));
                    }
                }
            }
        }
        layers.sort_by_key(|(_, layer)| *layer);
        Change::PutBack { take_off, wear, layers }
    }
}

/// What the user is asked to approve.
#[derive(Debug)]
struct Plan {
    change: Change,
    effect: Difference,
    /// The points of the objects an experience attached for a while, which
    /// the change clears: they have no item.
    temporary: Vec<u8>,
}

/// What became of a thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Act {
    PutOn,
    TakenOff,
    Moved,
    /// An object of an experience, which cannot come back.
    TemporaryCameOff,
    /// Sent to the server, and not seen done.
    SentNotSeen,
    /// For an undo: the user changed something there since.
    Left,
    /// For an undo: it was as before already.
    BackAlready,
}

impl Act {
    fn label(self) -> &'static str {
        match self {
            Act::PutOn => "put_on",
            Act::TakenOff => "taken_off",
            Act::Moved => "moved",
            Act::TemporaryCameOff => "temporary_came_off",
            Act::SentNotSeen => "sent_not_seen",
            Act::Left => "left",
            Act::BackAlready => "back_already",
        }
    }
}

/// Where a change puts a thing, as the log keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Spot {
    NotWorn,
    At(Place),
    /// Worn, and its place was not seen.
    Somewhere,
}

impl Spot {
    fn of(place: Option<&Place>) -> Spot {
        place.map_or(Spot::NotWorn, |place| Spot::At(*place))
    }

    /// As a request names it.
    fn place(self) -> diff::Place {
        match self {
            Spot::NotWorn => diff::Place::Nowhere,
            Spot::At(place) => diff::Place::Worn(match place.kind {
                Kind::Attachment => Worn::Point(place.slot),
                Kind::Clothing | Kind::BodyPart => Worn::Layer(place.slot),
            }),
            Spot::Somewhere => diff::Place::Worn(Worn::WhereLast),
        }
    }
}

/// What a job did to one thing, as the log keeps it: ids and places only.
/// The names are looked up when it is read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Did {
    did: Act,
    /// None: an object without an item.
    id: Option<Uuid>,
    kind: Kind,
    from: Spot,
    to: Spot,
    /// The assistant did not name it: the change took it along.
    #[serde(default)]
    consequence: bool,
}

impl Did {
    /// What became of `entry`, from what was worn when the change was sent
    /// and what is now. `sent`: the change touches it.
    fn entry(entry: &Entry, undo: bool, sent: bool, was: &Outfit, now: &Outfit) -> Did {
        let there = |outfit| if undo { entry.back(outfit) } else { entry.there(outfit) };
        let (from, at) = (was.get(&entry.item), now.get(&entry.item));
        let did = match (from, at) {
            _ if undo && there(was) => Act::BackAlready,
            _ if !there(now) => {
                if sent {
                    Act::SentNotSeen
                } else {
                    Act::Left
                }
            }
            (None, _) => Act::PutOn,
            (_, None) => Act::TakenOff,
            _ => Act::Moved,
        };
        let planned = if undo { Spot::of(entry.before.as_ref()) } else { entry.planned() };
        Did {
            did,
            id: Some(entry.item),
            kind: entry.kind,
            from: Spot::of(from),
            to: match did {
                Act::SentNotSeen => planned,
                _ => Spot::of(at),
            },
            consequence: !entry.asked && !undo,
        }
    }

    fn temporary(world: &World, slot: u8) -> Did {
        let there = world.temp_attachments().iter().any(|temp| temp.point == slot);
        let kind = Kind::Attachment;
        Did {
            did: if there { Act::SentNotSeen } else { Act::TemporaryCameOff },
            id: None,
            kind,
            from: Spot::At(Place { kind, slot, layer: 0 }),
            to: Spot::NotWorn,
            consequence: true,
        }
    }
}

#[derive(Debug)]
enum Phase {
    /// To send, when it is its turn.
    Ready,
    Sent {
        request: Uuid,
        since: Instant,
        outcome: Option<Dressed>,
    },
    /// Written: the objects come on and off.
    Settling { until: Instant },
}

/// A job that runs.
#[derive(Debug)]
struct Run {
    /// The job whose record it writes, or puts back.
    record: JobId,
    /// None: an undo, worked out when it starts.
    plan: Option<Plan>,
    phase: Phase,
    /// The things it waits for, and how each must be.
    awaited: Vec<Entry>,
    /// What was worn when the change was sent.
    was: Outfit,
}

#[derive(Debug, Default)]
pub struct OutfitProvider {
    plans: HashMap<JobId, Plan>,
    runs: HashMap<JobId, Run>,
    records: HashMap<JobId, Record>,
    /// What each job did, until the core takes it for the log.
    did: HashMap<JobId, Vec<Did>>,
}

impl Provider for OutfitProvider {
    fn tools(&self) -> Vec<ToolSpec> {
        TOOLS.to_vec()
    }

    fn call(&mut self, cx: &mut Context<'_>, _job: JobId, call: &ApprovedCall) -> CallResult {
        let output = match call.tool() {
            "outfit_current" => current(cx.world),
            "attach_points" => points(cx.world),
            _ => return CallResult::Refused(Refusal::UnknownTool),
        };
        CallResult::Done(Answered {
            output,
            found: None,
            incomplete: !loaded(cx.world),
        })
    }

    fn prepare(&mut self, cx: &mut Context<'_>, job: JobId, call: &ApprovedCall) -> Result<Proposal, Refusal> {
        let given = call.selection().ok_or(Refusal::BadArguments("Say which items."))?;
        let mut seen = HashSet::new();
        let ids: Vec<Uuid> = given.ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        if ids.len() > MAX_ITEMS {
            return Err(TOO_MANY);
        }
        if !loaded(cx.world) {
            return Err(LOADING);
        }
        let (plan, proposal) = match call.tool() {
            "outfit_wear" => plan_wear(cx.world, &ids, call.arguments())?,
            "outfit_take_off" => plan_take_off(cx.world, &ids)?,
            _ => return Err(Refusal::UnknownTool),
        };
        self.plans.insert(job, plan);
        Ok(proposal)
    }

    fn discard(&mut self, _cx: &mut Context<'_>, job: JobId) {
        self.plans.remove(&job);
    }

    fn apply(&mut self, _cx: &mut Context<'_>, job: JobId, _call: &ApprovedCall) -> Applied {
        let Some(plan) = self.plans.remove(&job) else {
            return Applied::Refused(Refusal::UnknownJob);
        };
        self.start(job, job, Some(plan))
    }

    fn step(&mut self, cx: &mut Context<'_>, job: JobId, _call: &ApprovedCall, tick: &mut Tick<'_>) -> Step {
        let Some(mut run) = self.runs.remove(&job) else {
            return Step::Failed(Refusal::UnknownJob);
        };
        let step = self.advance(cx, job, &mut run, tick);
        if matches!(step, Step::Working { .. } | Step::InFlight { .. }) {
            self.runs.insert(job, run);
        }
        step
    }

    /// The job is over: what it sent stays in its record.
    fn cancel(&mut self, _cx: &mut Context<'_>, job: JobId) {
        self.runs.remove(&job);
        self.plans.remove(&job);
    }

    fn undoable(&mut self, _cx: &Context<'_>, job: JobId) -> Option<Undoable> {
        let things = self.records.get(&job)?.entries.len() as u32;
        (things > 0).then_some(Undoable { things, superseded: false })
    }

    fn undo(&mut self, _cx: &mut Context<'_>, job: JobId, target: JobId) -> Applied {
        if self.records.contains_key(&target) {
            self.start(job, target, None)
        } else {
            Applied::Refused(Refusal::NothingToUndo)
        }
    }

    fn undone(&mut self, target: JobId) -> u32 {
        self.records.remove(&target).map_or(0, |record| record.left)
    }

    fn forget(&mut self, job: JobId) {
        self.records.remove(&job);
    }

    fn kind(&self) -> Option<&'static str> {
        Some("outfit")
    }

    fn changes(&mut self, job: JobId) -> Vec<Value> {
        let did = self.did.remove(&job).unwrap_or_default();
        did.iter().filter_map(|did| serde_json::to_value(did).ok()).collect()
    }

    fn describe(&self, cx: &Context<'_>, things: &[Value], _friends_and_places: bool) -> Vec<Described> {
        // (nothing worn is a calling card or a landmark)
        let tell = |thing| Did::deserialize(thing).map_or(Described::Unreadable, |did| Described::Shown(told(cx.world, &did)));
        things.iter().map(tell).collect()
    }

    fn dressed(&mut self, request: Uuid, outcome: Dressed) {
        // the record takes it even if the job is over
        for record in self.records.values_mut().filter(|record| record.request == request) {
            match outcome {
                Dressed::Written => {}
                Dressed::Refused => record.until = None,
                Dressed::NotSent => *record = Record::default(),
            }
        }
        for run in self.runs.values_mut() {
            if let Phase::Sent {
                request: sent,
                outcome: known,
                ..
            } = &mut run.phase
                && *sent == request
            {
                *known = Some(outcome);
            }
        }
    }
}

impl OutfitProvider {
    fn start(&mut self, job: JobId, record: JobId, plan: Option<Plan>) -> Applied {
        self.records.entry(record).or_default();
        let run = Run {
            record,
            plan,
            phase: Phase::Ready,
            awaited: Vec::new(),
            was: Outfit::new(),
        };
        self.runs.insert(job, run);
        Applied::Later(JobSpec { timeout: TIMEOUT })
    }

    fn advance(&mut self, cx: &mut Context<'_>, job: JobId, run: &mut Run, tick: &mut Tick<'_>) -> Step {
        let time = tick.now().instant;
        if let Phase::Sent { since, outcome, .. } = run.phase {
            match outcome {
                Some(Dressed::Written) => {
                    let until = time + settle_time(run.awaited.len());
                    if let Some(record) = self.records.get_mut(&run.record).filter(|_| run.plan.is_some()) {
                        record.until = Some(until);
                    }
                    run.phase = Phase::Settling { until };
                }
                Some(Dressed::Refused) => return Step::Failed(REFUSED),
                Some(Dressed::NotSent) => {
                    self.did.remove(&job);
                    return Step::Failed(NOT_SENT);
                }
                None if time.saturating_duration_since(since) >= ANSWER => return Step::Failed(NO_ANSWER),
                None => {
                    let total = run.awaited.len() as u32;
                    return Step::InFlight { done: 0, total };
                }
            }
        }
        if let Phase::Settling { until } = run.phase {
            return self.settling(cx.world, job, run, time >= until);
        }
        // the change that is on its way goes first, and the outfit is read
        // once it is known
        if cx.busy || !loaded(cx.world) {
            return run.working(0);
        }
        self.send(cx, job, run, tick)
    }

    /// Keeps what the change came to until now.
    fn keep_did(&mut self, world: &World, job: JobId, run: &Run, now: &Outfit) {
        let undo = run.plan.is_none();
        let entries = match self.records.get(&run.record) {
            Some(record) if undo => &record.entries,
            _ => &run.awaited,
        };
        let sent = |entry: &Entry| run.awaited.iter().any(|awaited| awaited.item == entry.item);
        let row = |entry: &Entry| Did::entry(entry, undo, sent(entry), &run.was, now);
        let lost = run.plan.iter().flat_map(|plan| &plan.temporary);
        let did = entries.iter().map(row).chain(lost.map(|point| Did::temporary(world, *point)));
        self.did.insert(job, did.collect());
    }

    fn settling(&mut self, world: &World, job: JobId, run: &Run, late: bool) -> Step {
        let now = outfit(world);
        self.keep_did(world, job, run, &now);
        if let Some(record) = self.records.get_mut(&run.record).filter(|_| run.plan.is_some()) {
            record.note_points(&now);
        }
        let missing: Vec<&Entry> = run.awaited.iter().filter(|entry| !entry.there(&now)).collect();
        if !missing.is_empty() && !late {
            return run.working(run.awaited.len() - missing.len());
        }
        // nothing of it is on its way any more: what is not where it was put
        // from now on, the user moved
        if let Some(record) = self.records.get_mut(&run.record).filter(|_| missing.is_empty()) {
            record.until = None;
        }
        if run.plan.is_none() {
            return self.put_back_done(run.record, &now);
        }
        let of = |wanted: fn(&Entry) -> bool| run.awaited.iter().filter(|e| wanted(e) && e.there(&now)).count();
        let count = |n: usize| Output::Int(n as i64);
        let mut output = vec![
            ("put_on", count(of(|e| e.before.is_none()))),
            ("taken_off", count(of(|e| e.after == After::Off))),
            ("moved", count(of(|e| e.before.is_some() && e.after != After::Off))),
        ];
        if !missing.is_empty() {
            let rows = missing.iter().map(|entry| named(&world.inventory, entry.item));
            output.push(("not_seen", Output::List(rows.map(Output::Map).collect())));
        }
        Step::Done(Output::Map(output))
    }

    fn put_back_done(&mut self, record: JobId, now: &Outfit) -> Step {
        let Some(record) = self.records.get_mut(&record) else {
            return Step::Failed(Refusal::NothingToUndo);
        };
        let back = record.entries.iter().filter(|entry| entry.back(now)).count();
        record.left = (record.entries.len() - back) as u32;
        Step::Done(Output::Map(vec![
            ("put_back", Output::Int(back as i64)),
            ("left_as_they_are", Output::Int(i64::from(record.left))),
        ]))
    }

    fn send(&mut self, cx: &mut Context<'_>, job: JobId, run: &mut Run, tick: &mut Tick<'_>) -> Step {
        let time = tick.now().instant;
        let now = outfit(cx.world);
        let Some(record) = self.records.get_mut(&run.record) else {
            return Step::Failed(Refusal::UnknownJob);
        };
        let request = Uuid::new_v4();
        let (change, token) = if let Some(plan) = &run.plan {
            if effect(cx.world, &plan.change).as_ref() != Some(&plan.effect) {
                return Step::Failed(CHANGED);
            }
            let Some(token) = tick.grid_token() else {
                return run.working(0);
            };
            run.awaited = entries(&cx.world.inventory, &now, plan);
            run.was.clone_from(&now);
            // kept before it is sent: whatever happens next, it can be undone
            *record = Record {
                before: now,
                entries: run.awaited.clone(),
                request,
                until: Some(time + ANSWER + settle_time(run.awaited.len())),
                left: 0,
            };
            (plan.change.clone(), token)
        } else {
            // what the change sent may still be on its way: undone too early,
            // it would come back
            if record.until.is_some_and(|until| time < until) {
                record.note_points(&now);
                if !record.settled(&now) {
                    return run.working(0);
                }
            }
            record.until = None;
            let change = record.put_back(&cx.world.inventory, &now);
            let things = change.things();
            if things == 0 {
                run.was.clone_from(&now);
                self.keep_did(cx.world, job, run, &now);
                return self.put_back_done(run.record, &now);
            }
            let Some(token) = tick.grid_chunk((things as u32).min(CHUNK)) else {
                return run.working(0);
            };
            run.awaited = record.awaited(&change);
            run.was = now;
            (change, token)
        };
        // sent, and nothing seen yet
        self.keep_did(cx.world, job, run, &run.was);
        run.phase = Phase::Sent {
            request,
            since: time,
            outcome: None,
        };
        cx.sends.push(AgentCmd::Outfit {
            job,
            request,
            change,
            token,
        });
        let total = run.awaited.len() as u32;
        Step::InFlight { done: 0, total }
    }
}

impl Record {
    /// What an undo waits for: the things `change` names, as they were.
    fn awaited(&self, change: &Change) -> Vec<Entry> {
        let Change::PutBack { take_off, wear, .. } = change else {
            return Vec::new();
        };
        let named = |entry: &&Entry| take_off.contains(&entry.item) || wear.iter().any(|(item, _)| *item == entry.item);
        self.entries
            .iter()
            .filter(named)
            .map(|entry| Entry {
                after: entry.before.map_or(After::Off, |place| After::On(Some(place.slot))),
                ..*entry
            })
            .collect()
    }
}

impl Run {
    fn working(&self, done: usize) -> Step {
        let total = if self.awaited.is_empty() {
            self.plan.as_ref().map_or(1, |plan| plan.change.things())
        } else {
            self.awaited.len()
        };
        Step::Working {
            done: done as u32,
            total: total as u32,
        }
    }
}

fn settle_time(things: usize) -> Duration {
    SETTLE + SETTLE_EACH * things as u32
}

/// What `plan` changes, each thing with where it is now.
fn entries(inv: &Inventory, now: &Outfit, plan: &Plan) -> Vec<Entry> {
    let entry = |item: Uuid, after| {
        let kind = Kind::of(inv.items.get(&item)?.asset_type)?;
        let before = now.get(&item).copied();
        let asked = match &plan.change {
            Change::Wear { items, .. } | Change::TakeOff(items) => items.contains(&item),
            Change::PutBack { .. } => true,
        };
        Some(Entry {
            item,
            kind,
            before,
            after,
            asked,
        })
    };
    let effect = &plan.effect;
    let on = effect
        .goes_on
        .iter()
        .filter_map(|item| entry(*item, After::On(plan.change.point_of(inv, *item))));
    let off = effect.comes_off.iter().filter_map(|item| entry(*item, After::Off));
    let moved = effect.moves.iter().filter_map(|(item, _, to)| entry(*item, After::On(Some(*to))));
    on.chain(off).chain(moved).collect()
}

/// Whether the item may be changed at all; true: it is worn.
fn check(world: &World, id: Uuid, worn: &HashSet<Uuid>) -> Result<bool, Refusal> {
    let inv = &world.inventory;
    let Some(item) = inv.items.get(&id) else {
        return Err(UNKNOWN);
    };
    let is_worn = match dressing::wearable(inv, id, worn) {
        Ok(()) => false,
        Err(NotWearable::Worn) => true,
        Err(NotWearable::Unknown) => return Err(UNKNOWN),
        Err(NotWearable::Library) => return Err(LIBRARY),
        Err(NotWearable::Trash) => return Err(IN_TRASH),
        Err(NotWearable::Kind) => {
            return Err(match item.asset_type {
                21 => GESTURE,
                24 | 25 => LINK,
                _ => KIND,
            });
        }
    };
    // another viewer's bridge too: neither is part of what the user chose
    // to wear
    if bridge::own_bridge(inv, id) || bridge::viewer_bridge(world, id, bridge::POINT) {
        return Err(BRIDGE);
    }
    Ok(is_worn)
}

fn plan_wear(world: &World, ids: &[Uuid], args: &Value) -> Result<(Plan, Proposal), Refusal> {
    let inv = &world.inventory;
    let replace = flag(args, "replace")?.unwrap_or(false);
    let point = number(args, "point", 1..=127)?.map_or(0, |point| point as u8);
    if point != 0 && !world.attach_spots().iter().any(|spot| spot.id == point) {
        return Err(NO_POINT);
    }
    let worn = worn_items(world);
    let at = world.outfit_attachment_points();
    let mut items = Vec::new();
    let mut replaced = HashSet::new();
    for id in ids.iter().copied() {
        let is_worn = check(world, id, &worn)?;
        let Some(item) = inv.items.get(&id) else {
            return Err(UNKNOWN);
        };
        let object = item.asset_type == 6;
        if appearance::coalesced(item) {
            return Err(SEVERAL);
        }
        if point != 0 && !object {
            return Err(POINT_KIND);
        }
        // worn, and with nowhere else to go
        if is_worn && (point == 0 || at.get(&id) == Some(&point)) {
            continue;
        }
        if replace && object {
            let point = Some(point).filter(|point| *point != 0).or_else(|| dressing::saved_point(inv, id));
            if !replaced.insert(point.ok_or(NO_SAVED_POINT)?) {
                return Err(ONE_EACH);
            }
        }
        items.push(id);
    }
    if items.is_empty() {
        return Err(Refusal::NothingToChange);
    }
    let left = ids.len() - items.len();
    let object = |id: &&Uuid| inv.items.get(*id).is_some_and(|it| it.asset_type == 6);
    let new = items.iter().filter(|id| !at.contains_key(*id)).filter(object).count();
    let change = Change::Wear { items, replace, point };
    let Some(effect) = effect(world, &change) else {
        return Err(if at.len() + new > PLAN_LIMIT { LIMIT } else { CANNOT });
    };
    let gone = effect.comes_off.iter().filter(object).count();
    if (world.worn_attachment_points().len() + new).saturating_sub(gone) > world.attachment_limit() && new > 0 {
        return Err(LIMIT);
    }
    if effect.comes_off.iter().any(|id| bridge::own_bridge(inv, *id)) {
        return Err(BRIDGE);
    }
    let left = (left > 0).then(|| line("left_already_worn", Shown::Number(left as i64)));
    // the simulator clears the point of the objects it replaces, those an
    // experience attached included: they have no item, and cannot come back
    let temporary = world.temp_attachments().into_iter().map(|temp| temp.point);
    let temporary: Vec<u8> = temporary.filter(|point| replaced.contains(point)).collect();
    let plan = Plan { change, effect, temporary };
    let proposal = plan.proposal(world, if replace { "wear_replacing" } else { "wear" }, left);
    Ok((plan, proposal))
}

fn plan_take_off(world: &World, ids: &[Uuid]) -> Result<(Plan, Proposal), Refusal> {
    let inv = &world.inventory;
    let worn = worn_items(world);
    let mut items = Vec::new();
    for id in ids.iter().copied() {
        let is_worn = check(world, id, &worn)?;
        if inv.items.get(&id).is_some_and(|it| it.asset_type == 13) {
            return Err(BODY_PART);
        }
        if is_worn {
            items.push(id);
        }
    }
    if items.is_empty() {
        return Err(Refusal::NothingToChange);
    }
    let left = ids.len() - items.len();
    let change = Change::TakeOff(items);
    let effect = effect(world, &change).ok_or(CANNOT)?;
    let left = (left > 0).then(|| line("left_not_worn", Shown::Number(left as i64)));
    let plan = Plan {
        change,
        effect,
        temporary: Vec::new(),
    };
    let proposal = plan.proposal(world, "take_off", left);
    Ok((plan, proposal))
}

impl Plan {
    /// What the user is asked: `action`, and all it does.
    fn proposal(&self, world: &World, action: &'static str, left: Option<Line>) -> Proposal {
        Proposal {
            action,
            diff: Some(self.diff(world)),
            lines: left.into_iter().collect(),
            ask: true,
            // one change of the outfit, whatever it holds
            grid_actions: 1,
            ..Proposal::default()
        }
    }

    /// The things the call named, in its order, then what comes off or moves
    /// with them.
    fn diff(&self, world: &World) -> Vec<Delta> {
        let inv = &world.inventory;
        let now = outfit(world);
        let entries = entries(inv, &now, self);
        let mut diff: Vec<Delta> = Vec::new();
        if let Change::Wear { items, .. } | Change::TakeOff(items) = &self.change {
            diff.extend(items.iter().filter_map(|item| {
                if let Some(entry) = entries.iter().find(|entry| entry.item == *item) {
                    return Some(entry.delta(inv));
                }
                // in the outfit without being seen on the avatar: named all
                // the same, the count is of what was asked
                let after = match self.change {
                    Change::TakeOff(_) => After::Off,
                    _ => After::On(self.change.point_of(inv, *item)),
                };
                let entry = Entry {
                    item: *item,
                    kind: Kind::of(inv.items.get(item)?.asset_type)?,
                    before: now.get(item).copied(),
                    after,
                    asked: true,
                };
                Some(entry.delta(inv))
            }));
        }
        diff.extend(entries.iter().filter(|entry| !entry.asked).map(|entry| entry.delta(inv)));
        diff.extend(self.temporary.iter().map(|point| Delta {
            thing: Thing::Other(Shown::Label("temporary")),
            from: diff::Place::Worn(Worn::Point(*point)),
            to: diff::Place::Nowhere,
            along: true,
            holds: None,
        }));
        diff
    }
}

fn line(label: &'static str, value: Shown) -> Line {
    Line { label, value }
}

/// An attachment point, for the user.
pub fn place_name(world: &World, point: u8) -> &str {
    world.avatar_lib.attach_names.get(&point).map_or("?", |name| point_name(name))
}

fn named(inv: &Inventory, id: Uuid) -> Vec<(&'static str, Output)> {
    let mut row = vec![("id", Output::Item(id))];
    // (an object that arrived before its item)
    if let Some(item) = inv.items.get(&id) {
        row.push(("name", Output::yours(&item.name)));
    }
    row
}

fn point_output(world: &World, point: u8) -> Output {
    let mut output = vec![("id", Output::Int(i64::from(point)))];
    if let Some(name) = world.avatar_lib.attach_names.get(&point) {
        output.push(("name", Output::yours(name)));
    }
    let hud = world.avatar_lib.attach_points.get(&point).is_some_and(|p| p.hud);
    output.push(("on", Output::Label(if hud { "hud" } else { "body" })));
    Output::Map(output)
}

/// Where a thing is worn: on a point, or among its type.
fn place_output(world: &World, place: &Place) -> (&'static str, Output) {
    match place.kind {
        Kind::Attachment => ("point", point_output(world, place.slot)),
        Kind::Clothing | Kind::BodyPart => {
            let kind = TYPES.get(usize::from(place.slot)).copied().unwrap_or("other");
            ("type", Output::Label(kind))
        }
    }
}

/// A row of the log as it may be told now, under the names of now.
fn told(world: &World, did: &Did) -> Output {
    let spot = |spot: &Spot| match spot {
        Spot::NotWorn => Output::Label("not_worn"),
        Spot::Somewhere => Output::Label("worn"),
        Spot::At(place) => {
            let mut at = vec![place_output(world, place)];
            if place.kind == Kind::Clothing {
                at.push(("layer", Output::Int(place.layer as i64)));
            }
            Output::Map(at)
        }
    };
    let mut row = vec![("did", Output::Label(did.did.label()))];
    if let Some(id) = did.id {
        row.extend(named(&world.inventory, id));
        if !world.inventory.items.contains_key(&id) {
            row.push((super::inventory::missing(&world.inventory), Output::Bool(true)));
        }
    }
    row.push(("kind", Output::Label(did.kind.label())));
    row.push(("from", spot(&did.from)));
    row.push(("to", spot(&did.to)));
    if did.consequence {
        row.push(("as_a_consequence", Output::Bool(true)));
    }
    Output::Map(row)
}

fn current(world: &World) -> Output {
    let inv = &world.inventory;
    let mut worn: Vec<(Uuid, Place)> = outfit(world).into_iter().collect();
    worn.sort_by_key(|(id, place)| (place.kind.label(), place.slot, place.layer, *id));
    let attachments = world.worn_attachment_points().len();
    let rows = worn.iter().map(|(id, place)| {
        let mut row = named(inv, *id);
        row.push(("kind", Output::Label(place.kind.label())));
        row.push(place_output(world, place));
        if place.kind == Kind::Clothing {
            row.push(("layer", Output::Int(place.layer as i64)));
        }
        if bridge::viewer_bridge(world, *id, bridge::POINT) {
            row.push(("kept_by_the_viewer", Output::Bool(true)));
        }
        Output::Map(row)
    });
    let mut output = vec![
        ("worn", Output::List(rows.collect())),
        ("attachments", Output::Int(attachments as i64)),
        ("attachment_limit", Output::Int(world.attachment_limit() as i64)),
    ];
    let temporary = world.temp_attachments();
    if !temporary.is_empty() {
        // where, not what: they are not the user's
        let rows = temporary.iter().map(|temp| point_output(world, temp.point));
        output.push(("temporary_attachments_on", Output::List(rows.collect())));
    }
    Output::Map(output)
}

fn points(world: &World) -> Output {
    let mut at: Vec<(Uuid, u8)> = world.outfit_attachment_points().into_iter().collect();
    at.sort_unstable();
    let temporary = world.temp_attachments();
    let rows = world.attach_spots().into_iter().map(|spot| {
        let Output::Map(mut row) = point_output(world, spot.id) else {
            return Output::None;
        };
        let here = at.iter().filter(|(_, point)| *point == spot.id);
        let items: Vec<Output> = here.map(|(id, _)| Output::Map(named(&world.inventory, *id))).collect();
        if !items.is_empty() {
            row.push(("holds", Output::List(items)));
        }
        let count = temporary.iter().filter(|temp| temp.point == spot.id).count();
        if count > 0 {
            row.push(("temporary", Output::Int(count as i64)));
        }
        Output::Map(row)
    });
    Output::Map(vec![("points", Output::List(rows.collect()))])
}

#[cfg(test)]
mod tests;
