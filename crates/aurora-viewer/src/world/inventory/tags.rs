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
//! inventory loads folder by folder, and absence is not deletion.

// The windows and the search that use the rest of this API come in the next
// changes of the feature; the last of them removes this line.
#![allow(dead_code, unused_imports)]

use super::Inventory;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

mod index;
mod path;
mod store;
#[cfg(test)]
mod tests;

pub use path::{PathError, TagPath};

pub const FILE: &str = "inventory-tags.json";
/// The steps [`Tags::undo`] keeps.
const UNDO: usize = 32;

/// A tag in memory, the same for the session whatever its name becomes;
/// never saved. Its order is the order of creation: sort by [`Tags::path`].
/// The id of a deleted tag names nothing ([`Tags::contains`]) and is not
/// given again; a tag brought back by an undo has a new one, so what must
/// outlive a frame is better kept as a path.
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
}

/// Why a change was not made; nothing of it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The file is still being read.
    NotReady,
    ReadOnly,
    UnknownTag,
    /// A tag has that path already: tags are not merged.
    Exists,
    IntoItself,
    TooDeep,
    TooLong,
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
    /// Each step's inverse, the newest last.
    undo: VecDeque<Vec<Change>>,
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

    /// Whether the tag still exists. The other calls take the id of one that
    /// does not and give nothing for it.
    pub fn contains(&self, tag: TagId) -> bool {
        self.index.contains(tag)
    }

    /// The tags put on the item itself, by path. `subject` is [`subject`]'s.
    pub fn of(&self, subject: Uuid) -> &[TagId] {
        self.index.of(subject)
    }

    pub fn path(&self, tag: TagId) -> &TagPath {
        self.index.path(tag)
    }

    /// The last segment of its path.
    pub fn name(&self, tag: TagId) -> &str {
        self.path(tag).leaf()
    }

    pub fn find(&self, path: &TagPath) -> Option<TagId> {
        self.index.find(path)
    }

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

    /// The items holding this very tag.
    pub fn items(&self, tag: TagId) -> &HashSet<Uuid> {
        self.index.items(tag)
    }

    pub fn is_or_under(&self, tag: TagId, ancestor: TagId) -> bool {
        self.index.is_or_under(tag, ancestor)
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

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The number of tags.
    pub fn len(&self) -> usize {
        self.index.len()
    }

    fn editable(&self) -> Result<(), Refused> {
        match self.state {
            State::Loading => Err(Refused::NotReady),
            State::ReadOnly => Err(Refused::ReadOnly),
            State::Ready => Ok(()),
        }
    }

    /// Makes `change`, whole or not at all. One that changes nothing (a tag
    /// the items have already) is accepted and is no step to undo.
    pub fn apply(&mut self, change: Change) -> Result<(), Refused> {
        self.editable()?;
        let inverse = self.make(change)?;
        if !inverse.is_empty() {
            self.undo.push_back(inverse);
            while self.undo.len() > UNDO {
                self.undo.pop_front();
            }
        }
        Ok(())
    }

    /// Makes `change` here and in the writer's copy; the changes that take
    /// it back.
    fn make(&mut self, change: Change) -> Result<Vec<Change>, Refused> {
        let inverse = self.index.apply(&change)?.inverse;
        if inverse.is_empty() {
            return Ok(inverse);
        }
        self.revision = next_revision();
        if let Change::Rename { tag, to } = &change {
            self.renames.push((tag.clone(), to.clone()));
        }
        if let Some(store) = &self.store
            && !store.send(change)
        {
            // the writer is gone: no more edits that would be lost
            log::warn!("the inventory tags' writer stopped: they can no longer be edited");
            self.state = State::ReadOnly;
        }
        Ok(inverse)
    }

    /// Takes back the last change; false when there is none.
    pub fn undo(&mut self) -> bool {
        if self.editable().is_err() {
            return false;
        }
        let Some(step) = self.undo.pop_back() else { return false };
        for change in step {
            // cannot be refused: the tags are as that change left them
            if let Err(refused) = self.make(change) {
                log::warn!("inventory tags: undo refused ({refused:?})");
                break;
            }
        }
        true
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
