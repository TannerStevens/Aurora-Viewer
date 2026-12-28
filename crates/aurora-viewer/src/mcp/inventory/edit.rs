//! The changes an assistant can ask for in the user's own inventory: things
//! moved to another folder, a folder made; and putting them back.
//!
//! The rules are the inventory window's (`world::inventory::actions`), then
//! stricter: nothing goes into, out of or stays under a folder the viewer or
//! Second Life keeps for a use ([`closed`]). A tool only says what it wants:
//! [`Change`], a closed list, which [`mutation`] turns into the window's own
//! change, under the same rules read again, at the moment it is sent.
//!
//! What a job did is kept here, apart from the inventory's own Undo: that one
//! undoes what the user did last, never what an assistant did. The log keeps
//! it too, thing by thing ([`Did`]), for the assistant to read back.

use super::{id, personal};
use crate::mcp::{AgentCmd, Context};
use crate::world::inventory::actions as rules;
use crate::world::inventory::{FetchState, Inventory};
use aurora_mcp::approval::{Line, Proposal, QUOTE, Shown};
use aurora_mcp::budget::CHUNK;
use aurora_mcp::history::Described;
use aurora_mcp::job::{JobId, JobSpec, Step, Tick, Undoable};
use aurora_mcp::output::Output;
use aurora_mcp::spec::{EntityKind, Flag, Flags, Scope};
use aurora_mcp::{Applied, ApprovedCall, Refusal, ToolSpec};
use aurora_net::inventory::operations::Mutation;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// The things one plan moves.
const MAX_THINGS: usize = 1000;
/// The things looked at for one plan: what is left out counts.
const MAX_GIVEN: usize = 5000;
/// The time a job may run, its waits for the user left out.
const TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Without an answer of the server after this long, a job gives up.
const ANSWER: Duration = Duration::from_secs(60);
/// The path of the destination, cut from its start: the folder itself is
/// what the user must read.
const MAX_PATH: usize = 72;

const REFUSED: Refusal = Refusal::Tool("The server refused the change. What was already done can be undone.");
const NO_ANSWER: Refusal = Refusal::Tool("The server did not answer. What was already done can be undone.");
const CLOSED: Refusal = Refusal::Tool("That folder cannot receive anything from an assistant.");

pub const TOOLS: &[ToolSpec] = &[
    ToolSpec {
        name: "inventory_move",
        description: "Move items or folders of the user's own inventory, never both at once, to one folder: `to`, or \
a new folder named `new_folder_name` made in `new_folder_in`. What is already there or may not be moved is left out \
and counted. At most 1000 at once. The user approves it; what it did can be undone with undo_last_batch.",
        schema: move_schema,
        scope: Scope::INVENTORY,
        flags: Flags::of(&[Flag::ReachesGrid]),
        requires: &[],
        accepts: &[EntityKind::Item, EntityKind::Folder],
    },
    ToolSpec {
        name: "inventory_create_folder",
        description: "Make one empty folder in the user's own inventory. The user approves its name. To move things \
into a new folder, use inventory_move alone.",
        schema: create_schema,
        scope: Scope::INVENTORY,
        flags: Flags::of(&[Flag::ReachesGrid]),
        requires: &[],
        accepts: &[],
    },
];

fn name_schema() -> Value {
    json!({ "type": "string", "minLength": 1, "maxLength": QUOTE, "description": "Plain ASCII, without \"|\", not starting with \"#\"." })
}

fn move_schema() -> Value {
    json!({ "type": "object", "properties": {
        "to": { "type": "string", "format": "uuid", "description": "An existing folder." },
        "new_folder_in": { "type": "string", "format": "uuid", "description": "Where to make the new folder." },
        "new_folder_name": name_schema(),
    } })
}

fn create_schema() -> Value {
    json!({ "type": "object", "properties": {
        "in": { "type": "string", "format": "uuid", "description": "The folder to make it in." },
        "name": name_schema(),
    }, "required": ["in", "name"] })
}

/// One change sent to the server: all an assistant can cause.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    CreateFolder {
        parent: Uuid,
        name: String,
    },
    /// Each thing, and the folder it goes to.
    Move(Vec<(Uuid, Uuid)>),
    /// For an undo only: a folder the job made, while it is empty.
    TrashFolder(Uuid),
}

impl Change {
    /// The things it changes.
    pub fn things(&self) -> usize {
        match self {
            Change::Move(moves) => moves.len(),
            Change::CreateFolder { .. } | Change::TrashFolder(_) => 1,
        }
    }
}

/// `change` as the inventory window would send it, or why it may not be.
pub fn mutation(inv: &Inventory, change: &Change, protected: &HashSet<Uuid>, worn: &HashSet<Uuid>) -> Result<Mutation, String> {
    let refused = || Err("not allowed any more".to_owned());
    match change {
        Change::CreateFolder { parent, name } => {
            if !open_destination(inv, *parent) {
                return refused();
            }
            rules::create_folder(*parent, name)
        }
        Change::Move(moves) => {
            let mut to: Vec<Uuid> = moves.iter().map(|(_, to)| *to).collect();
            to.sort_unstable();
            to.dedup();
            let mut whole = Mutation::default();
            for to in to {
                let ids: Vec<Uuid> = moves.iter().filter(|(_, other)| *other == to).map(|(id, _)| *id).collect();
                if !open_destination(inv, to) || ids.iter().any(|id| closed(inv, *id)) {
                    return refused();
                }
                let part = rules::move_selection(inv, &ids, to, protected, worn)?;
                whole.operations.extend(part.operations);
                whole.refresh.extend(part.refresh);
            }
            whole.refresh.sort_unstable();
            whole.refresh.dedup();
            Ok(whole)
        }
        Change::TrashFolder(folder) => {
            let Some(trash) = rules::system(inv, super::TRASH).filter(|_| empty(inv, *folder) && !closed(inv, *folder)) else {
                return refused();
            };
            rules::move_selection(inv, &[*folder], trash, protected, worn)
        }
    }
}

/// Where an assistant changes nothing, whatever the window allows: the
/// Library, the Trash, the Current Outfit, My Outfits, Received Items, the
/// Marketplace listings, and the viewers' own folders (#RLV, #Firestorm,
/// #Aurora), with all they hold; and what is not under the user's inventory.
fn closed(inv: &Inventory, id: Uuid) -> bool {
    const KEPT: [i32; 5] = [super::TRASH, 46, 48, 50, crate::world::marketplace::LISTINGS];
    let kept: Vec<Uuid> = KEPT.iter().filter_map(|kind| rules::system(inv, *kind)).collect();
    let mut in_inventory = false;
    for at in rules::ancestors(inv, id) {
        if kept.contains(&at) || rules::pinned(inv, at) || inv.folders.get(&at).is_some_and(|f| f.library) {
            return true;
        }
        in_inventory |= at == inv.root;
    }
    !in_inventory
}

fn open_destination(inv: &Inventory, id: Uuid) -> bool {
    rules::destination(inv, id) && !closed(inv, id)
}

/// Known to hold nothing.
fn empty(inv: &Inventory, folder: Uuid) -> bool {
    inv.folders
        .get(&folder)
        .is_some_and(|f| f.state == FetchState::Fetched && f.children.is_empty() && f.items.is_empty())
}

/// Why one of the things given stays where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Left {
    /// In the destination already.
    There,
    /// The rules of the inventory, or the stricter ones above.
    Protected,
    Unknown,
    /// An item given as a folder, or the reverse.
    Kind,
    /// In a folder that moves too, or a folder that would go into itself.
    Inside,
}

impl Left {
    const ALL: [(Left, &'static str); 5] = [
        (Left::There, "left_already_there"),
        (Left::Protected, "left_protected"),
        (Left::Unknown, "left_unknown"),
        (Left::Kind, "left_wrong_kind"),
        (Left::Inside, "left_inside"),
    ];
}

/// Where a plan puts things.
#[derive(Debug, Clone, PartialEq)]
enum Destination {
    Folder(Uuid),
    New { parent: Uuid, name: String },
}

/// What decides of one thing.
struct Judge<'a> {
    inv: &'a Inventory,
    protected: &'a HashSet<Uuid>,
    kind: EntityKind,
    /// Calling cards and landmarks may be moved: the assistant sees them.
    friends_and_places: bool,
}

impl Judge<'_> {
    /// Gives the folder it is in.
    fn thing(&self, id: Uuid, to: &Destination) -> Result<Uuid, Left> {
        let inv = self.inv;
        let from = rules::parent(inv, id).ok_or(Left::Unknown)?;
        if inv.folders.contains_key(&id) != (self.kind == EntityKind::Folder) {
            return Err(Left::Kind);
        }
        let hidden = |it| !self.friends_and_places && personal(inv, it);
        if inv.items.get(&id).is_some_and(hidden) {
            return Err(Left::Protected);
        }
        if closed(inv, id) || !rules::relocatable(inv, id, self.protected) || inv.listing_holds.active.contains(&id) {
            return Err(Left::Protected);
        }
        let near = match to {
            Destination::Folder(to) if from == *to => return Err(Left::There),
            Destination::Folder(to) => *to,
            Destination::New { parent, .. } => *parent,
        };
        if self.kind == EntityKind::Folder && rules::under(inv, near, id) {
            return Err(Left::Inside);
        }
        Ok(from)
    }
}

/// A folder's name from the assistant, exactly as the server will keep it:
/// what the user approves is what they get.
fn new_name(inv: &Inventory, parent: Uuid, given: &str) -> Result<String, Refusal> {
    let bad = Err(Refusal::BadArguments(
        "The name of a folder is 1 to 40 plain ASCII characters, without \"|\", and does not start with \"#\".",
    ));
    let name = given.trim();
    if name.chars().count() > QUOTE || name.starts_with('#') {
        return bad;
    }
    match rules::clean_name(name) {
        Ok(clean) if clean == name && crate::text_validation::generated_name(name, 63) == name => {}
        _ => return bad,
    }
    // (an assistant that tries again makes no second one)
    let same = |id: &Uuid| inv.folders.get(id).is_some_and(|f| f.info.name.eq_ignore_ascii_case(name));
    if inv.folders.get(&parent).is_some_and(|f| f.children.iter().any(same)) {
        return Err(Refusal::Tool("There is a folder of that name there already: give its id as `to`."));
    }
    Ok(name.to_owned())
}

fn text<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name).and_then(Value::as_str)
}

impl Destination {
    fn read(inv: &Inventory, args: &Value) -> Result<Destination, Refusal> {
        const ONE: Refusal = Refusal::BadArguments("Give either `to`, or `new_folder_in` with `new_folder_name`.");
        let given = (id(args, "to")?, id(args, "new_folder_in")?, text(args, "new_folder_name"));
        match given {
            (Some(to), None, None) => Destination::Folder(to).checked(inv),
            (None, Some(parent), Some(name)) => {
                let new = |name| Destination::New { parent, name };
                new(String::new()).checked(inv)?;
                new_name(inv, parent, name).map(new)
            }
            _ => Err(ONE),
        }
    }

    fn existing(&self) -> Uuid {
        match self {
            Destination::Folder(id) | Destination::New { parent: id, .. } => *id,
        }
    }

    fn checked(self, inv: &Inventory) -> Result<Destination, Refusal> {
        if !inv.folders.contains_key(&self.existing()) {
            return Err(Refusal::BadArguments("There is no such folder."));
        }
        if !open_destination(inv, self.existing()) {
            return Err(CLOSED);
        }
        Ok(self)
    }
}

/// Where a folder is, for the user: "… / Clothes / Hats".
fn path(inv: &Inventory, folder: Uuid) -> String {
    let mut path = String::new();
    for at in rules::ancestors(inv, folder) {
        let Some(info) = inv.folders.get(&at).map(|f| &f.info) else { break };
        // the inventory itself is named only when it is the destination
        if at == inv.root && at != folder {
            break;
        }
        if path.is_empty() {
            path.clone_from(&info.name);
        } else if path.chars().count() + info.name.chars().count() > MAX_PATH {
            path = format!("… / {path}");
            break;
        } else {
            path = format!("{} / {path}", info.name);
        }
    }
    path
}

/// All that a folder holds, at any depth; None: some of it is not loaded.
fn contents(inv: &Inventory, folder: Uuid) -> Option<usize> {
    let (mut todo, mut seen, mut count) = (vec![folder], HashSet::new(), 0);
    while let Some(id) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        let folder = inv.folders.get(&id).filter(|f| f.state == FetchState::Fetched)?;
        count += folder.items.len() + folder.children.len();
        todo.extend(&folder.children);
    }
    Some(count)
}

/// What the user is asked to approve.
#[derive(Debug)]
struct Plan {
    /// Each thing, and the folder it was in.
    moves: Vec<(Uuid, Uuid)>,
    to: Destination,
    kind: EntityKind,
}

/// What a job did, for its undo.
#[derive(Debug, Default)]
struct Record {
    /// Each thing sent, the folder it was in, the one it went to.
    moves: Vec<(Uuid, Uuid, Uuid)>,
    folder: Made,
    /// What an undo left as it is.
    left: u32,
}

/// The folder a job makes.
#[derive(Debug, Default)]
enum Made {
    #[default]
    None,
    /// Sent, not answered yet.
    Asked {
        parent: Uuid,
        name: String,
    },
    Yes {
        id: Uuid,
        parent: Uuid,
        name: String,
    },
}

impl Made {
    fn id(&self) -> Option<Uuid> {
        match self {
            Made::Yes { id, .. } => Some(*id),
            Made::None | Made::Asked { .. } => None,
        }
    }
}

/// What became of a thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Act {
    /// Seen in its new folder.
    Moved,
    FolderMade,
    FolderTrashed,
    /// Sent to the server, and not seen done.
    SentNotSeen,
    /// Not touched: moved or locked by the user since, for example.
    Left,
    /// For an undo: it was there already.
    BackAlready,
}

impl Act {
    fn label(self) -> &'static str {
        match self {
            Act::Moved => "moved",
            Act::FolderMade => "folder_made",
            Act::FolderTrashed => "folder_trashed",
            Act::SentNotSeen => "sent_not_seen",
            Act::Left => "left",
            Act::BackAlready => "back_already",
        }
    }
}

/// What a job did to one thing, as the log keeps it: ids only. The names are
/// looked up when it is read ([`describe`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Did {
    did: Act,
    /// None: a folder the server did not say it made.
    id: Option<Uuid>,
    #[serde(default)]
    folder: bool,
    from: Option<Uuid>,
    to: Option<Uuid>,
    /// A calling card or a landmark, as [`personal`] saw it: once it is gone,
    /// nothing else says so.
    #[serde(default)]
    personal: bool,
}

impl Did {
    fn thing(inv: &Inventory, did: Act, id: Uuid, to: Option<Uuid>) -> Did {
        Did {
            did,
            id: Some(id),
            folder: inv.folders.contains_key(&id),
            from: rules::parent(inv, id),
            to,
            personal: inv.items.get(&id).is_some_and(|it| personal(inv, it)),
        }
    }

    /// The rows of a change that is about to be sent.
    fn sent(inv: &Inventory, change: &Change) -> Vec<Did> {
        match change {
            Change::Move(moves) => {
                let row = |(id, to): &(Uuid, Uuid)| Did::thing(inv, Act::SentNotSeen, *id, Some(*to));
                moves.iter().map(row).collect()
            }
            Change::CreateFolder { parent, .. } => vec![Did {
                did: Act::SentNotSeen,
                id: None,
                folder: true,
                from: None,
                to: Some(*parent),
                personal: false,
            }],
            Change::TrashFolder(id) => vec![Did::thing(inv, Act::SentNotSeen, *id, rules::system(inv, super::TRASH))],
        }
    }

    /// The inventory has the server's answer: what is there is done. `made`:
    /// the folder of the job.
    fn look(&mut self, inv: &Inventory, made: Option<Uuid>) {
        if self.did != Act::SentNotSeen {
            return;
        }
        let trash = rules::system(inv, super::TRASH);
        match self.id {
            None if made.is_some() => (self.did, self.id) = (Act::FolderMade, made),
            Some(id) if self.to.is_some() && rules::parent(inv, id) == self.to => {
                self.did = if self.to == trash { Act::FolderTrashed } else { Act::Moved };
            }
            _ => {}
        }
    }
}

/// Rows of the log as they may be told now: the names of now, and nothing of
/// a calling card or a landmark unless the user shares them now.
pub fn describe(inv: &Inventory, things: &[Value], friends_and_places: bool) -> Vec<Described> {
    // (looked up once: it goes through all the folders)
    let word = std::cell::OnceCell::new();
    let missing = || (*word.get_or_init(|| super::missing(inv)), Output::Bool(true));
    let folder = |id: Uuid| {
        let name = inv.folders.get(&id).map(|f| ("name", Output::yours(&f.info.name)));
        Output::Map(vec![("id", Output::Folder(id)), name.unwrap_or_else(missing)])
    };
    let tell = |thing: &Value| {
        let Ok(row) = Did::deserialize(thing) else {
            return Described::Unreadable;
        };
        let item = row.id.and_then(|id| inv.items.get(&id));
        if !friends_and_places && (row.personal || item.is_some_and(|it| personal(inv, it))) {
            return Described::FriendOrPlace;
        }
        let mut told = vec![("did", Output::Label(row.did.label()))];
        match row.id {
            Some(id) if row.folder => told.push(("folder", folder(id))),
            Some(id) => {
                told.push(("id", Output::Item(id)));
                told.push(item.map_or_else(missing, |it| ("name", Output::yours(&it.name))));
            }
            None => {}
        }
        told.extend(row.from.map(|from| ("from", folder(from))));
        told.extend(row.to.map(|to| ("to", folder(to))));
        if row.id.is_some_and(|id| rules::in_type(inv, id, super::TRASH)) {
            told.push(("in_trash", Output::Bool(true)));
        }
        Described::Shown(Output::Map(told))
    };
    things.iter().map(tell).collect()
}

/// A job that runs.
#[derive(Debug)]
struct Run {
    /// The job whose record it writes, or puts back.
    record: JobId,
    undo: bool,
    kind: EntityKind,
    friends_and_places: bool,
    /// The folder to make first.
    make: Option<(Uuid, String)>,
    /// Each thing, where it must still be, and where it goes; None: into the
    /// folder this job makes.
    moves: VecDeque<(Uuid, Uuid, Option<Uuid>)>,
    /// An undo ends with the folder the job made.
    trash: bool,
    destination: Option<Uuid>,
    done: u32,
    left: u32,
    total: u32,
}

/// What was sent, and its answer.
#[derive(Debug)]
struct Waiting {
    /// The job that sent it: it may be over since.
    run: JobId,
    record: JobId,
    request: Uuid,
    since: Instant,
    change: Change,
    answer: Option<bool>,
}

/// The state of the tools: one change in flight at a time, for all jobs.
#[derive(Debug, Default)]
pub struct Edits {
    plans: HashMap<JobId, Plan>,
    runs: HashMap<JobId, Run>,
    records: HashMap<JobId, Record>,
    /// What each job did, until the core takes it for the log.
    did: HashMap<JobId, Vec<Did>>,
    waiting: Option<Waiting>,
}

impl Edits {
    pub fn prepare(&mut self, cx: &Context<'_>, job: JobId, call: &ApprovedCall) -> Result<Proposal, Refusal> {
        let (plan, proposal) = match call.tool() {
            "inventory_move" => plan_move(&cx.world.inventory, cx.protected, call)?,
            "inventory_create_folder" => plan_folder(&cx.world.inventory, call.arguments())?,
            _ => return Err(Refusal::UnknownTool),
        };
        self.plans.insert(job, plan);
        Ok(proposal)
    }

    pub fn discard(&mut self, job: JobId) {
        self.plans.remove(&job);
    }

    pub fn apply(&mut self, job: JobId, call: &ApprovedCall) -> Applied {
        let Some(plan) = self.plans.remove(&job) else {
            return Applied::Refused(Refusal::UnknownJob);
        };
        let (make, destination) = match plan.to {
            Destination::Folder(to) => (None, Some(to)),
            Destination::New { parent, name } => (Some((parent, name)), None),
        };
        let run = Run {
            record: job,
            undo: false,
            kind: plan.kind,
            friends_and_places: call.friends_and_places(),
            total: plan.moves.len() as u32 + u32::from(make.is_some()),
            make,
            moves: plan.moves.into_iter().map(|(id, from)| (id, from, destination)).collect(),
            trash: false,
            destination,
            done: 0,
            left: 0,
        };
        self.runs.insert(job, run);
        self.records.insert(job, Record::default());
        Applied::Later(JobSpec { timeout: TIMEOUT })
    }

    /// The job is over: what it sent stays in its record.
    pub fn cancel(&mut self, job: JobId) {
        self.runs.remove(&job);
        self.plans.remove(&job);
    }

    pub fn undoable(&self, job: JobId) -> Option<Undoable> {
        let record = self.records.get(&job)?;
        let folder = !matches!(record.folder, Made::None);
        let things = record.moves.len() as u32 + u32::from(folder);
        (things > 0).then_some(Undoable { things })
    }

    pub fn undo(&mut self, job: JobId, target: JobId) -> Applied {
        let Some(record) = self.records.get(&target) else {
            return Applied::Refused(Refusal::NothingToUndo);
        };
        let back = record.moves.iter().rev().map(|(id, from, to)| (*id, *to, Some(*from)));
        let run = Run {
            record: target,
            undo: true,
            kind: EntityKind::Item,
            friends_and_places: true,
            make: None,
            moves: back.collect(),
            trash: true,
            destination: None,
            done: 0,
            left: 0,
            total: self.undoable(target).map_or(0, |undo| undo.things),
        };
        self.runs.insert(job, run);
        Applied::Later(JobSpec { timeout: TIMEOUT })
    }

    pub fn undone(&mut self, target: JobId) -> u32 {
        self.records.remove(&target).map_or(0, |record| record.left)
    }

    pub fn forget(&mut self, job: JobId) {
        self.records.remove(&job);
    }

    pub fn changes(&mut self, job: JobId) -> Vec<Value> {
        let did = self.did.remove(&job).unwrap_or_default();
        did.iter().filter_map(|did| serde_json::to_value(did).ok()).collect()
    }

    /// The server's answer to a change sent; the inventory has it already.
    /// The record takes it even if the job is over. `made`: the folder.
    pub fn edited(&mut self, request: Uuid, accepted: bool, made: Option<Uuid>) {
        let Some(waiting) = self.waiting.as_mut().filter(|w| w.request == request) else {
            return;
        };
        waiting.answer = Some(accepted);
        if matches!(waiting.change, Change::CreateFolder { .. })
            && let Some(record) = self.records.get_mut(&waiting.record)
            && let Made::Asked { parent, name } = std::mem::take(&mut record.folder)
            && let Some(id) = made.filter(|_| accepted)
        {
            record.folder = Made::Yes { id, parent, name };
        }
    }

    pub fn step(&mut self, cx: &mut Context<'_>, job: JobId, tick: &mut Tick<'_>) -> Step {
        let now = tick.now().instant;
        let Some(run) = self.runs.get_mut(&job) else {
            return Step::Failed(Refusal::UnknownJob);
        };
        if let Some(waiting) = &self.waiting {
            let mine = waiting.run == job;
            let late = now.saturating_duration_since(waiting.since) >= ANSWER;
            let (done, total) = (run.done, run.total);
            match waiting.answer {
                None if !late && mine => return Step::InFlight { done, total },
                None if !late => return Step::Working { done, total },
                answer => {
                    let change = self.waiting.take().map(|w| w.change);
                    if let Some(change) = change.filter(|_| mine) {
                        let made = self
                            .records
                            .get(&run.record)
                            .and_then(|record| record.folder.id())
                            .filter(|_| !run.undo);
                        for did in self.did.get_mut(&job).into_iter().flatten() {
                            did.look(&cx.world.inventory, made);
                        }
                        let result = match answer {
                            Some(true) => run.answered(&cx.world.inventory, &self.records, &change),
                            Some(false) => Err(REFUSED),
                            None => Err(NO_ANSWER),
                        };
                        if let Err(why) = result {
                            self.runs.remove(&job);
                            return Step::Failed(why);
                        }
                    }
                }
            }
        }
        // the user's own change goes first
        if cx.busy {
            return run.working();
        }
        let record = self.records.entry(run.record).or_default();
        let did = self.did.entry(job).or_default();
        let change = match run.next(&cx.world.inventory, cx.protected, record, did) {
            Ok(Some(change)) => change,
            Ok(None) => {
                record.left = run.left;
                let output = run.output();
                self.runs.remove(&job);
                return Step::Done(output);
            }
            Err(why) => {
                self.runs.remove(&job);
                return Step::Failed(why);
            }
        };
        let Some(token) = tick.grid_chunk(change.things() as u32) else {
            run.put_back(&cx.world.inventory, change);
            return run.working();
        };
        did.extend(Did::sent(&cx.world.inventory, &change));
        if !run.undo {
            // kept before it is sent: whatever happens next, it can be undone
            match &change {
                Change::Move(moves) => {
                    let from = |id| rules::parent(&cx.world.inventory, id);
                    let sent = moves.iter().filter_map(|(id, to)| Some((*id, from(*id)?, *to)));
                    record.moves.extend(sent);
                }
                Change::CreateFolder { parent, name } => {
                    record.folder = Made::Asked {
                        parent: *parent,
                        name: name.clone(),
                    };
                }
                Change::TrashFolder(_) => {}
            }
        }
        let request = Uuid::new_v4();
        self.waiting = Some(Waiting {
            run: job,
            record: run.record,
            request,
            since: now,
            change: change.clone(),
            answer: None,
        });
        let (done, total) = (run.done, run.total);
        cx.sends.push(AgentCmd::Inventory {
            job,
            request,
            change,
            token,
        });
        Step::InFlight { done, total }
    }
}

impl Run {
    fn working(&self) -> Step {
        Step::Working {
            done: self.done,
            total: self.total,
        }
    }

    /// The next change to send; None: it is done. What the user moved, or
    /// locked, since the plan was made is left where it is. `did` gets what is
    /// not sent.
    fn next(&mut self, inv: &Inventory, protected: &HashSet<Uuid>, record: &Record, did: &mut Vec<Did>) -> Result<Option<Change>, Refusal> {
        if let Some((parent, name)) = self.make.take() {
            if !open_destination(inv, parent) {
                return Err(CLOSED);
            }
            return Ok(Some(Change::CreateFolder { parent, name }));
        }
        let mut chunk = Vec::new();
        while chunk.len() < CHUNK as usize
            && let Some((id, from, to)) = self.moves.pop_front()
        {
            let Some(to) = to.or(self.destination) else {
                return Err(REFUSED);
            };
            if self.undo && rules::parent(inv, id) == Some(to) {
                // put back by hand, or by an undo that was stopped
                self.done += 1;
                did.push(Did::thing(inv, Act::BackAlready, id, None));
                continue;
            }
            let judge = Judge {
                inv,
                protected,
                kind: if self.undo { kind(inv, id) } else { self.kind },
                friends_and_places: self.friends_and_places,
            };
            if open_destination(inv, to) && judge.thing(id, &Destination::Folder(to)) == Ok(from) {
                chunk.push((id, to));
            } else {
                self.left += 1;
                did.push(Did::thing(inv, Act::Left, id, None));
            }
        }
        if !chunk.is_empty() {
            return Ok(Some(Change::Move(chunk)));
        }
        if std::mem::take(&mut self.trash)
            && let Made::Yes { id, parent, name } = &record.folder
            && let Some(folder) = inv.folders.get(id)
        {
            // still the folder the job made, and nothing in it
            if folder.info.parent == *parent && folder.info.name == *name && empty(inv, *id) {
                return Ok(Some(Change::TrashFolder(*id)));
            }
            let act = if rules::in_type(inv, *id, super::TRASH) {
                self.done += 1;
                Act::BackAlready
            } else {
                self.left += 1;
                Act::Left
            };
            did.push(Did::thing(inv, act, *id, None));
        }
        Ok(None)
    }

    /// A change that must wait for its turn: judged again then.
    fn put_back(&mut self, inv: &Inventory, change: Change) {
        match change {
            Change::CreateFolder { parent, name } => self.make = Some((parent, name)),
            Change::TrashFolder(_) => self.trash = true,
            Change::Move(moves) => {
                for (id, to) in moves.into_iter().rev() {
                    // each was where it had to be, a moment ago
                    if let Some(from) = rules::parent(inv, id) {
                        self.moves.push_front((id, from, Some(to)));
                    }
                }
            }
        }
    }

    /// The server took `change`: what the inventory says of it now. A move
    /// has no answer of its own, "accepted" means it was passed on.
    fn answered(&mut self, inv: &Inventory, records: &HashMap<JobId, Record>, change: &Change) -> Result<(), Refusal> {
        match change {
            Change::CreateFolder { .. } => {
                let Some(Made::Yes { id, .. }) = records.get(&self.record).map(|record| &record.folder) else {
                    return Err(REFUSED);
                };
                self.destination = Some(*id);
                self.done += 1;
            }
            Change::Move(moves) => {
                let there = moves.iter().filter(|(id, to)| rules::parent(inv, *id) == Some(*to)).count() as u32;
                self.done += there;
                self.left += moves.len() as u32 - there;
            }
            Change::TrashFolder(id) => {
                if rules::in_type(inv, *id, super::TRASH) {
                    self.done += 1;
                } else {
                    self.left += 1;
                }
            }
        }
        Ok(())
    }

    fn output(&self) -> Output {
        let count = |n: u32| Output::Int(i64::from(n));
        let left = ("left_as_they_are", count(self.left));
        if self.undo {
            return Output::Map(vec![("put_back", count(self.done)), left]);
        }
        let mut output = vec![("done", count(self.done)), left];
        if let Some(folder) = self.destination {
            output.push(("folder", Output::Folder(folder)));
        }
        Output::Map(output)
    }
}

fn kind(inv: &Inventory, id: Uuid) -> EntityKind {
    if inv.folders.contains_key(&id) {
        EntityKind::Folder
    } else {
        EntityKind::Item
    }
}

fn plan_move(inv: &Inventory, protected: &HashSet<Uuid>, call: &ApprovedCall) -> Result<(Plan, Proposal), Refusal> {
    let selection = call.selection().ok_or(Refusal::BadArguments("Say what to move."))?;
    let to = Destination::read(inv, call.arguments())?;
    if selection.ids.len() > MAX_GIVEN {
        return Err(Refusal::TooManyIds);
    }
    let judge = Judge {
        inv,
        protected,
        kind: selection.kind,
        friends_and_places: call.friends_and_places(),
    };
    let chosen: HashSet<Uuid> = selection.ids.iter().copied().collect();
    let within = |id| selection.kind == EntityKind::Folder && rules::ancestors(inv, id).skip(1).any(|at| chosen.contains(&at));
    let mut moves = Vec::new();
    let mut left: HashMap<Left, i64> = HashMap::new();
    for id in selection.ids.iter().copied() {
        match judge.thing(id, &to) {
            Ok(_) if within(id) => *left.entry(Left::Inside).or_default() += 1,
            Ok(from) => moves.push((id, from)),
            Err(why) => *left.entry(why).or_default() += 1,
        }
    }
    if moves.len() > MAX_THINGS {
        return Err(Refusal::TooManyIds);
    }
    let folders = selection.kind == EntityKind::Folder;
    let label = if folders { "move_folders" } else { "move_items" };
    let mut lines = vec![line("operation", Shown::Label(label))];
    lines.extend(destination_lines(inv, &to));
    // a folder takes along all it holds: that counts as changed too
    let inside = if folders {
        moves.iter().try_fold(0, |sum, (id, _)| Some(sum + contents(inv, *id)?))
    } else {
        Some(0)
    };
    match inside {
        Some(0) => {}
        Some(n) => lines.push(line("with_contents", Shown::Number(n as i64))),
        None => lines.push(line("with_contents", Shown::Label("not_loaded"))),
    }
    let reasons = Left::ALL
        .into_iter()
        .filter_map(|(why, label)| Some(line(label, Shown::Number(*left.get(&why)?))));
    lines.extend(reasons);
    let new = matches!(to, Destination::New { .. });
    let things = moves.len();
    let proposal = Proposal {
        lines,
        samples: moves
            .iter()
            .take(aurora_mcp::approval::MAX_SAMPLES)
            .map(|(id, _)| rules::name(inv, *id))
            .collect(),
        count: things,
        things: Some(moves.iter().map(|(id, _)| *id).collect()),
        ask: new || inside.is_none(),
        carried: inside.map_or(u32::MAX, |n| u32::try_from(n).unwrap_or(u32::MAX)),
        grid_actions: things as u32 + u32::from(new),
        ..Proposal::default()
    };
    let kind = selection.kind;
    Ok((Plan { moves, to, kind }, proposal))
}

fn plan_folder(inv: &Inventory, args: &Value) -> Result<(Plan, Proposal), Refusal> {
    const BOTH: Refusal = Refusal::BadArguments("`in` and `name` say what to make.");
    let parent = id(args, "in")?.ok_or(BOTH)?;
    Destination::Folder(parent).checked(inv)?;
    let name = new_name(inv, parent, text(args, "name").ok_or(BOTH)?)?;
    let to = Destination::New { parent, name };
    let mut lines = vec![line("operation", Shown::Label("create_folder"))];
    lines.extend(destination_lines(inv, &to));
    let proposal = Proposal {
        lines,
        count: 1,
        ask: true,
        grid_actions: 1,
        ..Proposal::default()
    };
    let kind = EntityKind::Folder;
    let moves = Vec::new();
    Ok((Plan { moves, to, kind }, proposal))
}

fn line(label: &'static str, value: Shown) -> Line {
    Line { label, value }
}

fn destination_lines(inv: &Inventory, to: &Destination) -> Vec<Line> {
    match to {
        Destination::Folder(to) => vec![line("destination", Shown::Name(path(inv, *to)))],
        Destination::New { parent, name } => vec![
            line("new_folder", Shown::Name(name.clone())),
            line("made_in", Shown::Name(path(inv, *parent))),
        ],
    }
}

#[cfg(test)]
mod tests;
