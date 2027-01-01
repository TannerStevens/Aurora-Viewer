//! The user's own tags on inventory items, hierarchical
//! (`clothing.accessory.necklace`). Aurora's own feature: no reference viewer
//! has one. They stay on this computer, in a file of the account, keyed by
//! inventory item id: nothing of them is written to the inventory or sent to
//! anyone, and no asset id is kept.
//!
//! Memory answers every query (`index`); the file (`store`) only makes the
//! tags last. It is read off the frame thread, and nothing can be edited
//! until it is there ([`Tags::ready`]): an edit of an empty list would
//! otherwise end up over the real one. Changes name tags by their path, so
//! the writer's copy of the index never has to agree on ids.
//!
//! A tag is never taken off an item because the item is missing: the
//! inventory loads folder by folder, and absence is not deletion. Only what
//! this viewer deleted for good loses its tags (`follow::purged`).

use super::{Inventory, actions as rules};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

pub mod file;
pub mod follow;
mod index;
pub mod lost;
mod path;
mod store;
#[cfg(test)]
mod tests;

pub use path::{MAX_PATH, MAX_SEGMENT, MAX_SEGMENTS, PathError, TagPath};

pub const FILE: &str = "inventory-tags.json";
/// The longest description of a tag, in characters.
pub const MAX_DESCRIPTION: usize = 300;
/// The steps [`Tags::undo`] keeps.
const UNDO: usize = 32;

/// A tag in memory, the same for the session whatever its name becomes;
/// never saved. Its order is the order of creation: sort by [`Tags::path`].
/// The id of a deleted tag names nothing (the calls that take one give
/// nothing for it) and is not given again; a tag brought back by an undo has
/// a new one, so what must outlive a frame is better kept as a path.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd, Debug)]
pub struct TagId(u32);

/// A tagged item as it was when first tagged, so that a tag whose item is
/// gone (rezzed and taken back, it has another id) still says what it was on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub name: String,
    pub creator: Uuid,
    /// The inventory type.
    pub kind: i32,
}

impl Snapshot {
    pub fn of(item: &aurora_net::inventory::InvItem) -> Self {
        Snapshot {
            name: item.name.clone(),
            creator: item.creator,
            kind: item.inv_type,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// Makes the tag, and its ancestors, when missing.
    Assign {
        items: Vec<(Uuid, Snapshot)>,
        tag: TagPath,
    },
    Unassign {
        items: Vec<Uuid>,
        tag: TagPath,
    },
    Create {
        tag: TagPath,
    },
    /// Renames or moves the tag with all that is under it.
    Rename {
        tag: TagPath,
        to: TagPath,
    },
    /// With all that is under it, off every item.
    Delete {
        tag: TagPath,
    },
    /// Says what the tag is for, as [`described`] makes it; empty for
    /// nothing. The tags under it have their own.
    Describe {
        tag: TagPath,
        text: String,
    },
    /// Links the tag to a notecard of the inventory, by its item's id, or to
    /// none. Nothing is written to the notecard.
    Link {
        tag: TagPath,
        notecard: Option<Uuid>,
    },
}

/// `text` as the description of a tag: one paragraph, its line breaks, runs
/// of spaces and control characters each one space.
pub fn described(text: &str) -> String {
    let words = text.split(|c: char| c.is_whitespace() || c.is_control());
    words.filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Why a change was not made; nothing of it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The file is still being read.
    NotReady,
    ReadOnly,
    UnknownTag,
    /// A tag has that path already: only [`Tags::merge`] joins two.
    Exists,
    IntoItself,
    TooDeep,
    TooLong,
    /// Over [`MAX_DESCRIPTION`].
    DescriptionTooLong,
}

/// A step of the undo ([`Tags::step`]), for who made it to take back that one
/// alone ([`Tags::undo_step`]). Never given twice in the run, not even to the
/// tags of another account.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StepId(u64);

impl StepId {
    fn next() -> Self {
        static STEP: AtomicU64 = AtomicU64::new(1);
        StepId(STEP.fetch_add(1, Ordering::Relaxed))
    }
}

/// What [`Tags::undo_step`] did: nothing at all but for `Undone`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub enum StepUndo {
    Undone,
    /// Steps were made since: they go first.
    NotNewest,
    /// Undone already, or too old to be kept.
    Gone,
    Refused(Refused),
}

struct Step {
    id: StepId,
    /// The changes that take it back.
    inverse: Vec<Change>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Loading,
    Ready,
    ReadOnly,
}

pub struct Tags {
    index: index::Index,
    store: Option<store::Store>,
    state: State,
    revision: u64,
    /// The newest last.
    undo: VecDeque<Step>,
    renames: Vec<(TagPath, TagPath)>,
}

/// Numbered for the whole run, not per account: after a relog, a view cached
/// for the tags of before never takes the new ones for them.
fn next_revision() -> u64 {
    static REVISION: AtomicU64 = AtomicU64::new(1);
    REVISION.fetch_add(1, Ordering::Relaxed)
}

impl Default for Tags {
    fn default() -> Self {
        Self::memory()
    }
}

impl Tags {
    /// Tags of this run only, ready at once: the demo and the tests.
    pub fn memory() -> Self {
        Self::with(None, State::Ready)
    }

    /// The account's file, read off the frame thread ([`Tags::poll`]).
    pub fn open(path: PathBuf) -> Self {
        Self::from_store(store::Store::open(path))
    }

    /// Without a thread to save them, tags would be lost without a word at
    /// the exit: none can be made.
    fn from_store(store: Option<store::Store>) -> Self {
        let state = if store.is_some() { State::Loading } else { State::ReadOnly };
        Self::with(store, state)
    }

    fn with(store: Option<store::Store>, state: State) -> Self {
        Tags {
            index: index::Index::default(),
            store,
            state,
            revision: next_revision(),
            undo: VecDeque::new(),
            renames: Vec::new(),
        }
    }

    /// Takes the file's tags once they are read: true that one time.
    pub fn poll(&mut self) -> bool {
        use crossbeam_channel::TryRecvError;
        if self.state != State::Loading {
            return false;
        }
        let loaded = match self.store.as_ref().map(|store| store.loaded.try_recv()) {
            Some(Err(TryRecvError::Empty)) => return false,
            Some(Ok(loaded)) => loaded,
            // the thread ended without an answer
            Some(Err(TryRecvError::Disconnected)) | None => store::Loaded {
                index: index::Index::default(),
                read_only: true,
            },
        };
        self.index = loaded.index;
        self.state = if loaded.read_only { State::ReadOnly } else { State::Ready };
        self.undo.clear();
        self.renames.clear();
        self.revision = next_revision();
        true
    }

    /// False until the file is read: nothing can be edited.
    pub fn ready(&self) -> bool {
        self.state != State::Loading
    }

    /// The tags can be seen, not edited: a file from a newer build, or one
    /// that cannot be written without losing what it holds.
    pub fn read_only(&self) -> bool {
        self.state == State::ReadOnly
    }

    /// Another number after every change and once the file is read.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The tags put on the item itself, by path. `subject` is [`subject`]'s.
    pub fn of(&self, subject: Uuid) -> &[TagId] {
        self.index.of(subject)
    }

    pub fn path(&self, tag: TagId) -> &TagPath {
        self.index.path(tag)
    }

    pub fn find(&self, path: &TagPath) -> Option<TagId> {
        self.index.find(path)
    }

    /// The tag right above it.
    pub fn parent(&self, tag: TagId) -> Option<TagId> {
        self.index.parent(tag)
    }

    /// The tags under no other, by name.
    pub fn roots(&self) -> &[TagId] {
        self.index.roots()
    }

    /// The tags right under it, by name.
    pub fn children(&self, tag: TagId) -> &[TagId] {
        self.index.children(tag)
    }

    /// The items the tag itself is on, not those of the tags under it,
    /// whether or not the inventory has them; in no order.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn items(&self, tag: TagId) -> &HashSet<Uuid> {
        self.index.items(tag)
    }

    /// What the user says the tag is for; empty for nothing.
    pub fn description(&self, tag: TagId) -> &str {
        self.index.description(tag)
    }

    /// The item of the notecard linked to the tag, in the inventory or not.
    pub fn notecard(&self, tag: TagId) -> Option<Uuid> {
        self.index.notecard(tag)
    }

    /// For every tag, how many items hold it or a tag under it, each item
    /// once. The whole tree in one pass: to be kept until the next revision.
    pub fn branch_totals(&self) -> HashMap<TagId, usize> {
        self.index.branch_totals()
    }

    /// The tag and all that is under it, by path.
    pub fn subtree(&self, tag: TagId) -> Vec<TagId> {
        self.index.subtree(tag)
    }

    /// The tags whose whole path matches, by path: `*` is any run of
    /// characters, dots included, `?` one character. Case does not count.
    pub fn glob(&self, pattern: &str) -> Vec<TagId> {
        let pattern = pattern.trim().to_lowercase();
        if pattern.is_empty() {
            return Vec::new();
        }
        // the value is escaped: only these two are pattern syntax
        let source = regex::escape(&pattern).replace(r"\*", ".*").replace(r"\?", ".");
        // (escaped, it cannot fail but for its size)
        let Ok(regex) = Regex::new(&format!("^{source}$")) else {
            return Vec::new();
        };
        let mut found = self.index.all();
        found.retain(|tag| regex.is_match(self.path(*tag).as_str()));
        found
    }

    /// The tags `typed` may become: those whose path starts with it, then
    /// those with a segment that does, then those that hold it anywhere; by
    /// path in each. Nothing typed gives the first ones.
    pub fn complete(&self, typed: &str, limit: usize) -> Vec<TagId> {
        let typed = typed.trim_start().to_lowercase();
        // as `TagPath::parse` reads it, but a path not finished stays so
        let typed = typed.strip_suffix('*').unwrap_or(&typed);
        let typed = typed.split_whitespace().collect::<Vec<_>>().join("-");
        let segment = format!(".{typed}");
        let mut ranked: Vec<(u8, TagId)> = self
            .index
            .all()
            .into_iter()
            .filter_map(|tag| {
                let path = self.path(tag).as_str();
                let rank = if path.starts_with(&typed) {
                    0
                } else if path.contains(&segment) {
                    1
                } else if path.contains(&typed) {
                    2
                } else {
                    return None;
                };
                Some((rank, tag))
            })
            .collect();
        // (stable: by path within a rank)
        ranked.sort_by_key(|(rank, _)| *rank);
        ranked.into_iter().take(limit).map(|(_, tag)| tag).collect()
    }

    fn editable(&self) -> Result<(), Refused> {
        match self.state {
            State::Loading => Err(Refused::NotReady),
            State::ReadOnly => Err(Refused::ReadOnly),
            State::Ready => Ok(()),
        }
    }

    /// Makes `change`, whole or not at all, as one step to undo: its id, as
    /// [`Tags::step`] gives it.
    pub fn apply(&mut self, change: Change) -> Result<Option<StepId>, Refused> {
        self.step(vec![change], true)
    }

    /// Makes `changes` in order, all of them or none, as one step to undo;
    /// without `journal` it is none (what the viewer does on its own, which
    /// the user's undo would not expect). Changes that change nothing (a tag
    /// the items have already) are accepted, and are no step. The id of the
    /// step, when one was made.
    pub fn step(&mut self, changes: Vec<Change>, journal: bool) -> Result<Option<StepId>, Refused> {
        self.editable()?;
        let inverse = self.make(changes, false)?;
        if !journal || inverse.is_empty() {
            return Ok(None);
        }
        let id = StepId::next();
        self.undo.push_back(Step { id, inverse });
        while self.undo.len() > UNDO {
            self.undo.pop_front();
        }
        Ok(Some(id))
    }

    /// Puts all that is tagged `from` or under it on `to` and what is under
    /// it, and deletes `from`: one step to undo. What named `from` elsewhere
    /// follows it ([`Tags::take_renames`]), and an undo does not bring that
    /// back. The id of the step; none when they are the same tag.
    pub fn merge(&mut self, from: &TagPath, to: &TagPath) -> Result<Option<StepId>, Refused> {
        self.editable()?;
        let changes = self.index.merged(from, to)?;
        if changes.is_empty() {
            return Ok(None);
        }
        let step = self.step(changes, true)?;
        self.renames.push((from.clone(), to.clone()));
        Ok(step)
    }

    /// Whether [`Tags::merge`] would leave out a description or a notecard of
    /// `from`, or of a tag under it, as the tag it joins has another.
    pub fn merge_drops(&self, from: &TagPath, to: &TagPath) -> bool {
        self.index.merge_drops(from, to)
    }

    /// Takes every tag off `items`, which are no more, and out of the steps
    /// kept: an undo does not tag them again. No step itself. A step left with
    /// nothing to give back stays one: its undo takes it and changes nothing.
    pub fn forget(&mut self, items: &[Uuid]) {
        let mut tagged: BTreeMap<TagPath, Vec<Uuid>> = BTreeMap::new();
        for item in items {
            for tag in self.of(*item) {
                tagged.entry(self.path(*tag).clone()).or_default().push(*item);
            }
        }
        let changes = tagged.into_iter().map(|(tag, items)| Change::Unassign { items, tag }).collect();
        if let Err(refused) = self.step(changes, false) {
            log::warn!("inventory tags: deleted items keep their tags ({refused:?})");
            return;
        }
        let gone: HashSet<&Uuid> = items.iter().collect();
        for change in self.undo.iter_mut().flat_map(|step| &mut step.inverse) {
            if let Change::Assign { items, .. } = change {
                items.retain(|(item, _)| !gone.contains(item));
            }
        }
    }

    /// Makes `changes` here, then in the writer's copy; the changes that take
    /// them back. The writer gets the step in one message, once all of it is
    /// accepted: the file never holds a part of one. When `undoing`, a deleted
    /// tag comes back even if [`Tags::forget`] left it no item.
    fn make(&mut self, changes: Vec<Change>, undoing: bool) -> Result<Vec<Change>, Refused> {
        let mut made = Vec::with_capacity(changes.len());
        let mut inverses = Vec::new();
        for change in changes {
            let change = match change {
                Change::Assign { items, tag } if undoing && items.is_empty() && self.find(&tag).is_none() => Change::Create { tag },
                change => change,
            };
            match self.index.apply(&change) {
                Ok(applied) if applied.inverse.is_empty() => {}
                Ok(applied) => {
                    inverses.push(applied.inverse);
                    made.push(change);
                }
                Err(refused) => {
                    self.take_back(inverses);
                    return Err(refused);
                }
            }
        }
        if made.is_empty() {
            return Ok(Vec::new());
        }
        self.revision = next_revision();
        self.renames.extend(made.iter().filter_map(|change| match change {
            Change::Rename { tag, to } => Some((tag.clone(), to.clone())),
            _ => None,
        }));
        if let Some(store) = &self.store
            && !store.send(made)
        {
            // the writer is gone: no more edits that would be lost
            log::warn!("the inventory tags' writer stopped: they can no longer be edited");
            self.state = State::ReadOnly;
        }
        Ok(inverses.into_iter().rev().flatten().collect())
    }

    /// Undoes the first changes of a refused step, which the writer never
    /// saw.
    fn take_back(&mut self, inverses: Vec<Vec<Change>>) {
        if inverses.is_empty() {
            return;
        }
        for change in inverses.into_iter().rev().flatten() {
            // cannot be refused: the tags are as that change left them
            if let Err(refused) = self.index.apply(&change) {
                log::warn!("inventory tags: a refused step was not wholly taken back ({refused:?})");
            }
        }
        // (a tag deleted then brought back has another id)
        self.revision = next_revision();
    }

    /// Takes back the last step; false when there is none.
    pub fn undo(&mut self) -> bool {
        if self.editable().is_err() {
            return false;
        }
        let Some(step) = self.undo.pop_back() else { return false };
        // cannot be refused: the tags are as the step left them
        if let Err(refused) = self.make(step.inverse, true) {
            log::warn!("inventory tags: undo refused ({refused:?})");
            return false;
        }
        true
    }

    /// Takes back the step `id` alone, and only while it is the newest: the
    /// ones after it, which may be someone else's, are left as they are, and
    /// so is it, as its inverse expects the tags as it left them.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn undo_step(&mut self, id: StepId) -> StepUndo {
        if let Err(refused) = self.editable() {
            return StepUndo::Refused(refused);
        }
        if !self.has_step(id) {
            return StepUndo::Gone;
        }
        let Some(step) = self.undo.pop_back_if(|step| step.id == id) else {
            return StepUndo::NotNewest;
        };
        if let Err(refused) = self.make(step.inverse.clone(), true) {
            log::warn!("inventory tags: undo of a step refused ({refused:?})");
            self.undo.push_back(step);
            return StepUndo::Refused(refused);
        }
        StepUndo::Undone
    }

    /// The step can still be undone, once those made since are.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn has_step(&self, id: StepId) -> bool {
        self.undo.iter().any(|step| step.id == id)
    }

    /// The steps made since `id`, which go before it; none when that one can
    /// no longer be undone.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn steps_since(&self, id: StepId) -> Option<impl Iterator<Item = StepId>> {
        let at = self.undo.iter().position(|step| step.id == id)?;
        Some(self.undo.iter().skip(at + 1).map(|step| step.id))
    }

    pub fn can_undo(&self) -> bool {
        self.editable().is_ok() && !self.undo.is_empty()
    }

    /// The renames (from, to) made since the last call, in order, those an
    /// undo took back included: for what names tags elsewhere (the saved
    /// searches). What is under a renamed tag moved with it, without an
    /// entry of its own.
    pub fn take_renames(&mut self) -> Vec<(TagPath, TagPath)> {
        std::mem::take(&mut self.renames)
    }
}

/// The item whose tags the entry `id` shows: itself, or what a link points
/// at, even before that one is loaded. Folders, their links, links that
/// point at each other and unknown entries have none. The one place that
/// decides it, for the search, the editor and the pills alike.
pub fn subject(inv: &Inventory, id: Uuid) -> Option<Uuid> {
    let mut at = id;
    // (a link points at an item; more steps than this is a loop)
    for _ in 0..8 {
        let Some(item) = inv.items.get(&at) else {
            return (at != id && !at.is_nil() && !inv.folders.contains_key(&at)).then_some(at);
        };
        match item.asset_type {
            24 => at = item.asset_id,
            25 => return None,
            _ => return Some(at),
        }
    }
    None
}

/// The item whose tags the entry `id` shows and edits: its [`subject`], none
/// for a folder, nor for what is in the Trash, the entry or the item it
/// points at. The one rule for what can be tagged, for the window and for
/// anything else that edits tags.
pub fn taggable(inv: &Inventory, id: Uuid) -> Option<Uuid> {
    let subject = subject(inv, id)?;
    (!rules::in_type(inv, id, 14) && !rules::in_type(inv, subject, 14)).then_some(subject)
}

/// What [`Change::Assign`] takes for the entry `id`: its subject, and what
/// the inventory says of it. For a link whose target is not loaded, that is
/// the link's own name and type, without a creator (the link's is whoever
/// made the link).
pub fn snapshot(inv: &Inventory, id: Uuid) -> Option<(Uuid, Snapshot)> {
    let subject = subject(inv, id)?;
    let target = inv.items.get(&subject);
    let shown = target.or_else(|| inv.items.get(&id))?;
    Some((
        subject,
        Snapshot {
            name: shown.name.clone(),
            creator: target.map_or(Uuid::nil(), |item| item.creator),
            kind: shown.inv_type,
        },
    ))
}
