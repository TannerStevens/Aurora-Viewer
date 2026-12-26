//! The tagged items that are no longer in the inventory: deleted, given away,
//! or rezzed. An item taken back is a new one, without the tags of the first,
//! which wait here for the user to give them on or to forget them.

use super::{Snapshot, TagPath};
use crate::world::inventory::background::MARKETPLACE_LISTINGS;
use crate::world::inventory::{FetchState, Inventory};
use std::collections::HashSet;
use uuid::Uuid;

pub struct Lost {
    pub id: Uuid,
    /// The item's name when it was tagged.
    pub name: String,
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
        .map(|(id, snapshot)| Lost {
            id: *id,
            name: snapshot.name.clone(),
            tags: inv.tags.of(*id).iter().map(|tag| inv.tags.path(*tag).clone()).collect(),
        })
        .collect();
    lost.sort_by_cached_key(|lost| (lost.name.to_lowercase(), lost.id));
    Found::Items(lost)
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
