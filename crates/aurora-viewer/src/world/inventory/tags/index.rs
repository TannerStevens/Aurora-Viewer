//! The tags and what they are on, in memory: every query is answered here.
//! The frame's index and the writer's copy (`store`) are the same type and
//! take the same [`Change`]s, so both stay equal without sharing anything.

use super::path::{PathError, TagPath};
use super::{Change, MAX_DESCRIPTION, Refused, Snapshot, TagId, described};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use uuid::Uuid;

#[derive(Clone)]
struct Node {
    path: TagPath,
    parent: Option<TagId>,
    /// By name.
    children: Vec<TagId>,
    /// The items holding this very tag.
    items: HashSet<Uuid>,
    /// As [`described`] gives it; empty for none.
    description: String,
    /// The notecard of the inventory linked to it, by its item's id.
    notecard: Option<Uuid>,
    /// False once deleted: the node stays, empty, so that an id a window
    /// still holds names nothing instead of another tag.
    alive: bool,
}

/// What an id of no node gives (an id kept from another account's tags).
static NO_NODE: LazyLock<Node> = LazyLock::new(|| Node {
    path: TagPath::none(),
    parent: None,
    children: Vec::new(),
    items: HashSet::new(),
    description: String::new(),
    notecard: None,
    alive: false,
});

#[derive(Clone, Default)]
pub struct Index {
    nodes: Vec<Node>,
    by_path: HashMap<TagPath, TagId>,
    /// By name.
    roots: Vec<TagId>,
    /// The tags of each tagged item, by path; no entry without a tag.
    of: HashMap<Uuid, Vec<TagId>>,
    /// The tagged items as they were when first tagged.
    snapshots: HashMap<Uuid, Snapshot>,
}

/// What a change did.
#[derive(Default)]
pub struct Applied {
    /// The changes that take it back, in order; none when it changed
    /// nothing.
    pub inverse: Vec<Change>,
}

impl Index {
    fn node(&self, tag: TagId) -> &Node {
        self.nodes.get(tag.0 as usize).unwrap_or(&NO_NODE)
    }

    pub fn contains(&self, tag: TagId) -> bool {
        self.node(tag).alive
    }

    pub fn of(&self, subject: Uuid) -> &[TagId] {
        self.of.get(&subject).map_or(&[], Vec::as_slice)
    }

    pub fn path(&self, tag: TagId) -> &TagPath {
        &self.node(tag).path
    }

    pub fn find(&self, path: &TagPath) -> Option<TagId> {
        self.by_path.get(path).copied()
    }

    pub fn parent(&self, tag: TagId) -> Option<TagId> {
        self.node(tag).parent
    }

    pub fn roots(&self) -> &[TagId] {
        &self.roots
    }

    pub fn children(&self, tag: TagId) -> &[TagId] {
        &self.node(tag).children
    }

    pub fn items(&self, tag: TagId) -> &HashSet<Uuid> {
        &self.node(tag).items
    }

    pub fn description(&self, tag: TagId) -> &str {
        &self.node(tag).description
    }

    pub fn notecard(&self, tag: TagId) -> Option<Uuid> {
        self.node(tag).notecard
    }

    pub fn snapshots(&self) -> &HashMap<Uuid, Snapshot> {
        &self.snapshots
    }

    /// The tag and all that is under it, by path.
    pub fn subtree(&self, tag: TagId) -> Vec<TagId> {
        let mut out = Vec::new();
        let mut left = vec![tag];
        while let Some(tag) = left.pop().filter(|tag| self.contains(*tag)) {
            out.push(tag);
            left.extend(self.children(tag).iter().rev());
        }
        out
    }

    /// How many items hold each tag or one under it, each item once: from the
    /// leaves up, a tag handing its items on to the one above it.
    pub fn branch_totals(&self) -> HashMap<TagId, usize> {
        let mut totals = HashMap::new();
        let mut under: HashMap<TagId, HashSet<Uuid>> = HashMap::new();
        // (`all` has a tag before what is under it)
        for tag in self.all().into_iter().rev() {
            let mut items = under.remove(&tag).unwrap_or_default();
            items.extend(self.items(tag));
            totals.insert(tag, items.len());
            let Some(parent) = self.node(tag).parent else {
                continue;
            };
            let above = under.entry(parent).or_default();
            // the smaller set goes into the larger one
            if above.len() < items.len() {
                std::mem::swap(above, &mut items);
            }
            above.extend(items);
        }
        totals
    }

    /// Every tag, by path.
    pub fn all(&self) -> Vec<TagId> {
        self.roots.iter().flat_map(|root| self.subtree(*root)).collect()
    }

    /// The tag at `path`, made with its missing ancestors: each is a tag of
    /// its own, there until it is deleted. With it, the topmost one made.
    pub fn ensure(&mut self, path: &TagPath) -> (TagId, Option<TagPath>) {
        if let Some(tag) = self.find(path) {
            return (tag, None);
        }
        let (parent, made) = match path.parent() {
            Some(parent) => {
                let (tag, made) = self.ensure(&parent);
                (Some(tag), made)
            }
            None => (None, None),
        };
        let tag = TagId(self.nodes.len() as u32);
        self.nodes.push(Node {
            path: path.clone(),
            parent,
            children: Vec::new(),
            items: HashSet::new(),
            description: String::new(),
            notecard: None,
            alive: true,
        });
        self.by_path.insert(path.clone(), tag);
        self.link(tag, parent);
        (tag, made.or_else(|| Some(path.clone())))
    }

    fn siblings(&mut self, parent: Option<TagId>) -> &mut Vec<TagId> {
        match parent {
            Some(parent) => &mut self.nodes[parent.0 as usize].children,
            None => &mut self.roots,
        }
    }

    /// Lists `tag` under `parent`, at its place by name.
    fn link(&mut self, tag: TagId, parent: Option<TagId>) {
        let list = parent.map_or(&self.roots, |parent| &self.nodes[parent.0 as usize].children);
        let name = self.path(tag).leaf();
        let at = list.partition_point(|other| self.path(*other).leaf() < name);
        self.siblings(parent).insert(at, tag);
    }

    fn unlink(&mut self, tag: TagId, parent: Option<TagId>) {
        self.siblings(parent).retain(|other| *other != tag);
    }

    /// Puts `tag` on `item`; whether it was not there yet.
    pub fn attach(&mut self, item: Uuid, tag: TagId) -> bool {
        if !self.nodes[tag.0 as usize].items.insert(item) {
            return false;
        }
        let nodes = &self.nodes;
        let path = &nodes[tag.0 as usize].path;
        let tags = self.of.entry(item).or_default();
        let at = tags.partition_point(|other| nodes[other.0 as usize].path < *path);
        tags.insert(at, tag);
        true
    }

    /// Takes `tag` off `item`; its snapshot goes with its last tag.
    fn detach(&mut self, item: Uuid, tag: TagId) -> bool {
        if !self.nodes[tag.0 as usize].items.remove(&item) {
            return false;
        }
        if let Some(tags) = self.of.get_mut(&item) {
            tags.retain(|other| *other != tag);
            if tags.is_empty() {
                self.of.remove(&item);
                self.snapshots.remove(&item);
            }
        }
        true
    }

    /// Keeps `snapshot` of a tagged item, unless it has one: what it was
    /// when first tagged is what will help to find it again. A blank one
    /// says nothing and is not kept.
    pub fn remember(&mut self, item: Uuid, snapshot: &Snapshot) {
        if *snapshot != Snapshot::default() && self.of.contains_key(&item) {
            self.snapshots.entry(item).or_insert_with(|| snapshot.clone());
        }
    }

    /// `items` with their snapshots, as [`Change::Assign`] takes them.
    fn with_snapshots(&self, items: impl IntoIterator<Item = Uuid>) -> Vec<(Uuid, Snapshot)> {
        items
            .into_iter()
            .map(|item| (item, self.snapshots.get(&item).cloned().unwrap_or_default()))
            .collect()
    }

    /// Applies `change` whole, or refuses it and changes nothing.
    pub fn apply(&mut self, change: &Change) -> Result<Applied, Refused> {
        let inverse = match change {
            Change::Assign { items, tag } => self.assign(items, tag),
            Change::Unassign { items, tag } => self.unassign(items, tag)?,
            Change::Create { tag } => {
                if self.find(tag).is_some() {
                    return Err(Refused::Exists);
                }
                let (_, made) = self.ensure(tag);
                made.map(|tag| Change::Delete { tag }).into_iter().collect()
            }
            Change::Rename { tag, to } => self.rename(tag, to)?,
            Change::Delete { tag } => self.delete(tag)?,
            Change::Describe { tag, text } => self.describe(tag, text)?,
            Change::Link { tag, notecard } => self.link_notecard(tag, *notecard)?,
        };
        Ok(Applied { inverse })
    }

    fn assign(&mut self, items: &[(Uuid, Snapshot)], path: &TagPath) -> Vec<Change> {
        if items.is_empty() {
            return Vec::new();
        }
        let (tag, made) = self.ensure(path);
        let mut added = Vec::new();
        for (item, snapshot) in items {
            if self.attach(*item, tag) {
                added.push(*item);
                self.remember(*item, snapshot);
            }
        }
        match made {
            // (the items lose it with the tag)
            Some(tag) => vec![Change::Delete { tag }],
            None if added.is_empty() => Vec::new(),
            None => vec![Change::Unassign {
                items: added,
                tag: path.clone(),
            }],
        }
    }

    fn unassign(&mut self, items: &[Uuid], path: &TagPath) -> Result<Vec<Change>, Refused> {
        let tag = self.find(path).ok_or(Refused::UnknownTag)?;
        let held: HashSet<Uuid> = items.iter().copied().filter(|item| self.items(tag).contains(item)).collect();
        if held.is_empty() {
            return Ok(Vec::new());
        }
        let items = self.with_snapshots(held);
        for (item, _) in &items {
            self.detach(*item, tag);
        }
        Ok(vec![Change::Assign { items, tag: path.clone() }])
    }

    fn describe(&mut self, path: &TagPath, text: &str) -> Result<Vec<Change>, Refused> {
        let tag = self.find(path).ok_or(Refused::UnknownTag)?;
        let text = described(text);
        if text.chars().count() > MAX_DESCRIPTION {
            return Err(Refused::DescriptionTooLong);
        }
        let old = std::mem::replace(&mut self.nodes[tag.0 as usize].description, text);
        if old == self.description(tag) {
            return Ok(Vec::new());
        }
        Ok(vec![Change::Describe {
            tag: path.clone(),
            text: old,
        }])
    }

    fn link_notecard(&mut self, path: &TagPath, notecard: Option<Uuid>) -> Result<Vec<Change>, Refused> {
        let tag = self.find(path).ok_or(Refused::UnknownTag)?;
        let notecard = notecard.filter(|id| !id.is_nil());
        let old = std::mem::replace(&mut self.nodes[tag.0 as usize].notecard, notecard);
        if old == notecard {
            return Ok(Vec::new());
        }
        Ok(vec![Change::Link {
            tag: path.clone(),
            notecard: old,
        }])
    }

    /// The changes that give `to` what `tag` says of itself and `to`, when it
    /// is a tag that stays (`there`), does not say yet.
    fn handed(&self, tag: TagId, to: &TagPath, there: Option<TagId>) -> Vec<Change> {
        let mut changes = Vec::new();
        let text = self.description(tag);
        if !text.is_empty() && there.is_none_or(|there| self.description(there).is_empty()) {
            changes.push(Change::Describe {
                tag: to.clone(),
                text: text.to_owned(),
            });
        }
        let notecard = self.notecard(tag);
        if notecard.is_some() && there.is_none_or(|there| self.notecard(there).is_none()) {
            changes.push(Change::Link { tag: to.clone(), notecard });
        }
        changes
    }

    /// The branch of `tag`, `from`, with its paths once it is `to`.
    fn moved(&self, tag: TagId, from: &TagPath, to: &TagPath) -> Result<Vec<(TagId, TagPath)>, Refused> {
        self.subtree(tag)
            .into_iter()
            .map(|tag| self.path(tag).moved(from, to).map(|path| (tag, path)))
            .collect::<Result<Vec<_>, PathError>>()
            .map_err(|error| match error {
                PathError::TooDeep => Refused::TooDeep,
                _ => Refused::TooLong,
            })
    }

    /// The changes that make `from` a part of `to`; none when they are the
    /// same. `from` goes first: `to` may be the tag it is under, with a name
    /// of the branch left behind among the new ones. A tag that has a
    /// description or a notecard keeps its own, and takes the one of the tag
    /// that joins it otherwise.
    pub fn merged(&self, from: &TagPath, to: &TagPath) -> Result<Vec<Change>, Refused> {
        let tag = self.find(from).ok_or(Refused::UnknownTag)?;
        if from == to {
            return Ok(Vec::new());
        }
        if to.is_or_under(from) {
            return Err(Refused::IntoItself);
        }
        let mut changes = vec![Change::Delete { tag: from.clone() }];
        // (a parent before what is under it: none is made by its child)
        for (tag, path) in self.moved(tag, from, to)? {
            let items = self.items(tag);
            let there = self.find(&path).filter(|_| !path.is_or_under(from));
            let notes = self.handed(tag, &path, there);
            if !items.is_empty() {
                changes.push(Change::Assign {
                    items: self.with_snapshots(items.iter().copied()),
                    tag: path,
                });
            } else if there.is_none() {
                changes.push(Change::Create { tag: path });
            }
            changes.extend(notes);
        }
        Ok(changes)
    }

    /// Whether [`Index::merged`] leaves out what a tag says of itself, for
    /// the other words or the other notecard of the one it joins.
    pub fn merge_drops(&self, from: &TagPath, to: &TagPath) -> bool {
        let Some(tag) = self.find(from).filter(|_| !to.is_or_under(from)) else {
            return false;
        };
        let moved = self.moved(tag, from, to).unwrap_or_default();
        moved.into_iter().any(|(tag, path)| {
            let Some(there) = self.find(&path).filter(|_| !path.is_or_under(from)) else {
                return false;
            };
            let (text, other) = (self.description(tag), self.description(there));
            let words = !text.is_empty() && !other.is_empty() && text != other;
            let cards = self.notecard(tag).zip(self.notecard(there)).is_some_and(|(a, b)| a != b);
            words || cards
        })
    }

    fn rename(&mut self, from: &TagPath, to: &TagPath) -> Result<Vec<Change>, Refused> {
        let tag = self.find(from).ok_or(Refused::UnknownTag)?;
        if from == to {
            return Ok(Vec::new());
        }
        if to.is_or_under(from) {
            return Err(Refused::IntoItself);
        }
        if self.find(to).is_some() {
            return Err(Refused::Exists);
        }
        // every new path is checked before anything moves
        let moved = self.moved(tag, from, to)?;
        self.unlink(tag, self.parent(tag));
        for (tag, _) in &moved {
            let path = self.path(*tag).clone();
            self.by_path.remove(&path);
        }
        let (parent, made) = match to.parent() {
            Some(parent) => {
                let (parent, made) = self.ensure(&parent);
                (Some(parent), made)
            }
            None => (None, None),
        };
        self.nodes[tag.0 as usize].parent = parent;
        let mut touched: HashSet<Uuid> = HashSet::new();
        for (tag, path) in moved {
            self.by_path.insert(path.clone(), tag);
            let node = &mut self.nodes[tag.0 as usize];
            node.path = path;
            touched.extend(&node.items);
        }
        self.link(tag, parent);
        let nodes = &self.nodes;
        for item in touched {
            if let Some(tags) = self.of.get_mut(&item) {
                tags.sort_by(|a, b| nodes[a.0 as usize].path.cmp(&nodes[b.0 as usize].path));
            }
        }
        let mut inverse = vec![Change::Rename {
            tag: to.clone(),
            to: from.clone(),
        }];
        inverse.extend(made.map(|tag| Change::Delete { tag }));
        Ok(inverse)
    }

    fn delete(&mut self, path: &TagPath) -> Result<Vec<Change>, Refused> {
        let tag = self.find(path).ok_or(Refused::UnknownTag)?;
        let subtree = self.subtree(tag);
        // all read before the first item loses its snapshot; a parent comes
        // before what is under it, so each is made by its own change
        let inverse = subtree
            .iter()
            .flat_map(|tag| {
                let tag_path = self.path(*tag).clone();
                let notes = self.handed(*tag, &tag_path, None);
                let made = match self.items(*tag) {
                    items if items.is_empty() => Change::Create { tag: tag_path },
                    items => Change::Assign {
                        items: self.with_snapshots(items.iter().copied()),
                        tag: tag_path,
                    },
                };
                std::iter::once(made).chain(notes)
            })
            .collect();
        self.unlink(tag, self.parent(tag));
        for tag in subtree {
            let items: Vec<Uuid> = self.items(tag).iter().copied().collect();
            for item in items {
                self.detach(item, tag);
            }
            let node = &mut self.nodes[tag.0 as usize];
            node.alive = false;
            node.parent = None;
            node.children = Vec::new();
            node.description = String::new();
            node.notecard = None;
            let path = node.path.clone();
            self.by_path.remove(&path);
        }
        Ok(inverse)
    }
}
