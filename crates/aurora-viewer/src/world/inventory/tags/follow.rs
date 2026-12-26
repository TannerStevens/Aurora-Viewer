//! What becomes of the tags when the viewer itself gives an item another id:
//! the copies a paste makes have the tags of their original, and an item the
//! server replaces on a save keeps its own. None of it is the user's change:
//! [`Tags::undo`] does not know of it.

use super::{Change, Snapshot, TagPath, subject};
use crate::world::inventory::Inventory;
use aurora_net::inventory::InvItem;
use aurora_net::inventory::operations::Mutation;
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

#[derive(Default)]
pub struct Follow {
    /// The edits whose copies take the tags of their original.
    copying: HashSet<Uuid>,
    /// The tags to give to the copies made since the last [`apply`]: a folder
    /// of thousands of items is one step, not one per item.
    owed: BTreeMap<TagPath, Vec<(Uuid, Snapshot)>>,
    /// The edits submitted meanwhile are not the user's pastes (the star of a
    /// place copies its landmark to the Favorites).
    pub paused: bool,
}

impl Follow {
    /// An edit of the inventory window leaves: what copies items there is a
    /// paste or a drop, wherever it lands.
    pub fn submitted(&mut self, request: Uuid, change: &Mutation, copies_keep_tags: bool) {
        if copies_keep_tags && !self.paused && !change.copies.is_empty() {
            self.copying.insert(request);
        }
    }

    /// The edit is done, or failed: no more copies of it will come.
    pub fn ended(&mut self, request: Uuid) {
        self.copying.remove(&request);
    }
}

/// `item`, not in the inventory yet, is the copy of `source` that the edit
/// `request` made. The original's tags are read now, and given by [`apply`].
pub fn copied(inv: &mut Inventory, request: Uuid, source: Uuid, item: &InvItem) {
    // (the copy of a link is a link: it shows the tags of what it points at)
    if !inv.tag_follow.copying.contains(&request) || matches!(item.asset_type, 24 | 25) {
        return;
    }
    let source = subject(inv, source).unwrap_or(source);
    for tag in inv.tags.of(source) {
        let tag = inv.tags.path(*tag).clone();
        inv.tag_follow.owed.entry(tag).or_default().push((item.id, Snapshot::of(item)));
    }
}

/// Gives the copies their tags; once a frame, after the network's events.
pub fn apply(inv: &mut Inventory) {
    if inv.tag_follow.owed.is_empty() {
        return;
    }
    let owed = std::mem::take(&mut inv.tag_follow.owed);
    // a tag deleted meanwhile does not come back
    let changes = owed
        .into_iter()
        .filter(|(tag, _)| inv.tags.find(tag).is_some())
        .map(|(tag, items)| Change::Assign { items, tag })
        .collect();
    if let Err(refused) = inv.tags.step(changes, false) {
        log::warn!("inventory tags: copies left without the tags of their original ({refused:?})");
    }
}

/// The server put `item` in the place of `old`, as it can when a notecard is
/// saved: the same item for the user, with its tags.
pub fn replaced(inv: &mut Inventory, old: Uuid, item: &InvItem) {
    let tags: Vec<TagPath> = inv.tags.of(old).iter().map(|tag| inv.tags.path(*tag).clone()).collect();
    let changes = tags
        .into_iter()
        .flat_map(|tag| {
            [
                Change::Assign {
                    items: vec![(item.id, Snapshot::of(item))],
                    tag: tag.clone(),
                },
                Change::Unassign { items: vec![old], tag },
            ]
        })
        .collect();
    if let Err(refused) = inv.tags.step(changes, false) {
        log::warn!("inventory tags: an item replaced by the server lost its tags ({refused:?})");
    }
}
