//! The tags in a file of the user's: a copy to keep, or to bring to another
//! computer. It is the account's file (`store`) with a `format` that tells
//! it from any other JSON, and only the names of the items beside their ids.

use super::index::Index;
use super::{Change, Snapshot, Tags, store};
use crate::world::inventory::Inventory;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

const FORMAT: &str = "aurora-inventory-tags";

/// Why a file is not imported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unusable {
    /// Another file, or a broken one.
    Invalid,
    /// Written by a newer version.
    Newer,
}

/// The tags out of the account: what a file holds.
pub struct Copy(Index);

/// What an import does to the inventory's tags.
pub struct Import {
    pub changes: Vec<Change>,
    /// The items of the file that are in the inventory, and the others.
    pub tagged: usize,
    pub skipped: usize,
}

impl Copy {
    pub fn of(tags: &Tags) -> Self {
        Copy(tags.index.clone())
    }

    pub fn bytes(&self) -> serde_json::Result<Vec<u8>> {
        #[derive(serde::Serialize)]
        struct Named<'a> {
            name: &'a str,
        }
        #[derive(serde::Serialize)]
        struct Document<'a> {
            format: &'static str,
            version: u64,
            tags: BTreeMap<&'a str, Vec<Uuid>>,
            items: BTreeMap<Uuid, Named<'a>>,
            #[serde(skip_serializing_if = "BTreeMap::is_empty")]
            notes: BTreeMap<&'a str, store::Note<'a>>,
        }
        let (version, notes) = store::notes(&self.0);
        let items = self.0.snapshots().iter();
        serde_json::to_vec_pretty(&Document {
            format: FORMAT,
            version,
            tags: store::by_path(&self.0),
            items: items.map(|(id, snapshot)| (*id, Named { name: &snapshot.name })).collect(),
            notes,
        })
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, Unusable> {
        let root: Value = serde_json::from_slice(bytes).map_err(|_| Unusable::Invalid)?;
        if root["format"].as_str() != Some(FORMAT) {
            return Err(Unusable::Invalid);
        }
        match store::parse_value(&root) {
            Ok(store::Read { newer: true, .. }) => Err(Unusable::Newer),
            Ok(store::Read { index, damaged, .. }) => {
                if damaged {
                    log::warn!("inventory tags: a part of the imported file is not readable, and left out");
                }
                Ok(Copy(index))
            }
            Err(_) => Err(Unusable::Invalid),
        }
    }

    /// Adds these tags to those of `inv`: nothing there is taken off. The
    /// items are known by their ids, so only those in this inventory are
    /// tagged; a tag without any is made all the same. A tag there keeps its
    /// description and its notecard, and gets the file's when it has none,
    /// the notecard only if this inventory has it.
    pub fn import(&self, inv: &Inventory) -> Import {
        let mut changes = Vec::new();
        let mut unlinked = 0;
        // (every ancestor is in the list, before what is under it)
        for tag in self.0.all() {
            let path = self.0.path(tag);
            let mut items: Vec<(Uuid, Snapshot)> = self
                .0
                .items(tag)
                .iter()
                .filter_map(|id| held(inv, id).map(|item| (*id, item)))
                .collect();
            items.sort_unstable_by_key(|(id, _)| *id);
            if !items.is_empty() {
                changes.push(Change::Assign { items, tag: path.clone() });
            } else if inv.tags.find(path).is_none() {
                changes.push(Change::Create { tag: path.clone() });
            }
            let here = inv.tags.find(path);
            let text = self.0.description(tag);
            if !text.is_empty() && here.is_none_or(|here| inv.tags.description(here).is_empty()) {
                changes.push(Change::Describe {
                    tag: path.clone(),
                    text: text.to_owned(),
                });
            }
            let Some(notecard) = self.0.notecard(tag) else { continue };
            if inv.items.get(&notecard).is_none_or(|item| item.asset_type != 7) {
                unlinked += 1;
            } else if here.is_none_or(|here| inv.tags.notecard(here).is_none()) {
                changes.push(Change::Link {
                    tag: path.clone(),
                    notecard: Some(notecard),
                });
            }
        }
        if unlinked > 0 {
            log::info!("inventory tags: {unlinked} imported tags are linked to a notecard this inventory does not have: left without");
        }
        let all: HashSet<&Uuid> = self.0.all().into_iter().flat_map(|tag| self.0.items(tag)).collect();
        let tagged = all.iter().filter(|id| held(inv, id).is_some()).count();
        Import {
            changes,
            tagged,
            skipped: all.len() - tagged,
        }
    }
}

/// The item `id` of the inventory; a link holds no tag of its own.
fn held(inv: &Inventory, id: &Uuid) -> Option<Snapshot> {
    let item = inv.items.get(id).filter(|item| !matches!(item.asset_type, 24 | 25))?;
    Some(Snapshot::of(item))
}
