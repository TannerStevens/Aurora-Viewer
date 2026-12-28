//! The tagged items that are no longer in the inventory: deleted, given away,
//! or rezzed. An item taken back is a new one, without the tags of the first,
//! which wait here for the user to give them on or to forget them.

use super::{Snapshot, TagPath};
use crate::world::inventory::actions;
use crate::world::inventory::background::MARKETPLACE_LISTINGS;
use crate::world::inventory::{FetchState, Inventory};
use aurora_net::inventory::InvItem;
use std::collections::HashSet;
use uuid::Uuid;

pub struct Lost {
    pub id: Uuid,
    /// The item's name when it was tagged.
    pub name: String,
    /// Its inventory type and its creator, nil when it was not loaded then.
    pub kind: i32,
    pub creator: Uuid,
    /// By path.
    pub tags: Vec<TagPath>,
}

pub enum Found {
    /// Some may be missing, but the inventory is not all there to tell.
    Unknown,
    /// By name; mostly none.
    Items(Vec<Lost>),
}

/// The tagged items the inventory does not hold. One a link still points at
/// is left out: a broken link is no proof that its item is gone.
pub fn lost(inv: &Inventory) -> Found {
    let mut missing: Vec<(&Uuid, &Snapshot)> = inv
        .tags
        .index
        .snapshots()
        .iter()
        .filter(|(id, _)| !inv.items.contains_key(id))
        .collect();
    if missing.is_empty() {
        return Found::Items(Vec::new());
    }
    if !whole(inv) {
        return Found::Unknown;
    }
    let linked: HashSet<Uuid> = inv
        .items
        .values()
        .filter(|item| item.asset_type == 24)
        .map(|item| item.asset_id)
        .collect();
    missing.retain(|(id, _)| !linked.contains(id));
    let mut lost: Vec<Lost> = missing
        .into_iter()
        .map(|(id, snapshot)| {
            let mut tags: Vec<TagPath> = inv.tags.of(*id).iter().map(|tag| inv.tags.path(*tag).clone()).collect();
            tags.sort_unstable();
            Lost {
                id: *id,
                name: snapshot.name.clone(),
                kind: snapshot.kind,
                creator: snapshot.creator,
                tags,
            }
        })
        .collect();
    lost.sort_by_cached_key(|lost| (lost.name.to_lowercase(), lost.id));
    Found::Items(lost)
}

/// The lost item that `item`, about to enter the inventory, may be: one the
/// agent cannot copy (a copyable one never leaves when it is rezzed), without
/// tags, of the same type and creator. `source` is the item that the object
/// it was taken from had been rezzed from, when that is known: it is that
/// one, whatever its name, and true comes with it. Otherwise it is one of the
/// same name. Several can match; the first is told only when they all have
/// the same tags, so that it matters to none. That is a guess, from what is
/// known here: the server does not say that an item was rezzed before.
/// `claimed` are already offered to other items.
pub fn taken_back(inv: &Inventory, item: &InvItem, claimed: &[Uuid], source: Option<Uuid>) -> Option<(Lost, bool)> {
    let tags = &inv.tags;
    if matches!(item.asset_type, 24 | 25)
        || actions::held(inv, item) & actions::COPY != 0
        || !tags.ready()
        || tags.read_only()
        || !tags.of(item.id).is_empty()
        || actions::in_type(inv, item.parent, 14)
    {
        return None;
    }
    let like = |kind: i32, creator: Uuid| kind == item.inv_type && (creator.is_nil() || creator == item.creator);
    // (before the whole inventory is looked at)
    let snapshots = tags.index.snapshots();
    let source = source.filter(|id| snapshots.get(id).is_some_and(|s| like(s.kind, s.creator)));
    if source.is_none() && !snapshots.values().any(|s| s.name == item.name && like(s.kind, s.creator)) {
        return None;
    }
    let Found::Items(mut lost) = lost(inv) else { return None };
    lost.retain(|lost| lost.id != item.id && like(lost.kind, lost.creator) && !claimed.contains(&lost.id));
    if let Some(at) = lost.iter().position(|lost| Some(lost.id) == source) {
        return Some((lost.swap_remove(at), true));
    }
    lost.retain(|lost| lost.name == item.name);
    let alike = lost.windows(2).all(|pair| pair[0].tags == pair[1].tags);
    // (of one name, they are by id)
    alike.then(|| lost.into_iter().next()).flatten().map(|lost| (lost, false))
}

/// Every folder of the inventory was read, so that an item not there is not
/// in it. The Marketplace listings are not read until their window is opened
/// (`background`): what is only there cannot be told, and the user is.
pub fn whole(inv: &Inventory) -> bool {
    if inv.root.is_nil() || !inv.background_idle || !inv.too_big.is_empty() || !inv.retrying_folders.is_empty() {
        return false;
    }
    let mut left = vec![inv.root, inv.lib_root];
    let mut seen = HashSet::new();
    while let Some(id) = left.pop() {
        let Some(folder) = inv.folders.get(&id).filter(|_| seen.insert(id)) else {
            continue;
        };
        if folder.info.type_default == MARKETPLACE_LISTINGS {
            continue;
        }
        if folder.state != FetchState::Fetched {
            return false;
        }
        left.extend(&folder.children);
    }
    true
}
