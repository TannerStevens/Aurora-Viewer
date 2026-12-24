//! The account's saved smart searches (advanced inventory search), shared by
//! every inventory window: the sidebar lists them, the chip bar and the rule
//! builder save into them. Aurora's own feature, no Legacy Viewer source.
//! Kept in `inventory-smart-searches.json` in the account's folder, read and
//! written by a thread of its own like the favourites' order
//! (`world/favorites.rs`); the demo keeps them in memory.
//!
//! The file is read entry by entry: a search this build cannot read (a rule
//! on a field a newer build added) is not listed, and is written back as it
//! was. Read as a whole, one such rule emptied the list, and the next save
//! emptied the file.

use super::smart::SmartQuery;
use crate::atomic_file::{Published, read_published, set_aside};
use crate::world::inventory::tags::TagPath;
use crossbeam_channel::{self as mpsc, Sender};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FILE: &str = "inventory-smart-searches.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub id: u64,
    pub name: String,
    pub query: SmartQuery,
}

/// An entry of the file this build cannot read, and its place in the list.
type Unread = (usize, Value);

/// What the file holds: the searches read, and the entries kept as they are.
#[derive(Clone, Debug, Default, PartialEq)]
struct Lists {
    saved: Vec<Saved>,
    /// In the file's order.
    unread: Vec<Unread>,
}

impl Lists {
    /// Each entry on its own; an error when the file is no list at all.
    fn parse(bytes: &[u8]) -> serde_json::Result<Lists> {
        let mut lists = Lists::default();
        for (at, entry) in serde_json::from_slice::<Vec<Value>>(bytes)?.into_iter().enumerate() {
            match Saved::deserialize(&entry) {
                Ok(saved) => lists.saved.push(saved),
                Err(error) => {
                    log::warn!("A saved smart search is not understood ({error}): not listed, kept in the file");
                    lists.unread.push((at, entry));
                }
            }
        }
        Ok(lists)
    }

    /// The file's list: the unread entries at their old places among the
    /// others, or last once the list is shorter.
    fn document(&self) -> serde_json::Result<Vec<Value>> {
        let mut entries = self.saved.iter().map(serde_json::to_value).collect::<Result<Vec<_>, _>>()?;
        for (at, entry) in &self.unread {
            entries.insert((*at).min(entries.len()), entry.clone());
        }
        Ok(entries)
    }

    /// An id no entry has, the unread ones included: the build that reads
    /// them finds each search under its own id.
    fn next_id(&self) -> u64 {
        let unread = self.unread.iter().filter_map(|(_, entry)| entry["id"].as_u64());
        self.saved
            .iter()
            .map(|s| s.id)
            .chain(unread)
            .max()
            .map_or(1, |id| id.saturating_add(1))
    }

    /// The searches saved before the file was read come after its own. They
    /// keep their ids, which a window may already hold (`active_smart`); a
    /// read one that collides takes a fresh id, nothing refers to it yet.
    fn append_early(&mut self, early: Vec<Saved>) {
        let taken = |id: u64| early.iter().any(|s| s.id == id);
        let mut next = self.next_id().max(early.iter().map(|s| s.id + 1).max().unwrap_or(1));
        let mut fresh = || {
            next += 1;
            next - 1
        };
        for saved in &mut self.saved {
            if taken(saved.id) {
                saved.id = fresh();
            }
        }
        for (_, entry) in &mut self.unread {
            if entry["id"].as_u64().is_some_and(taken) {
                entry["id"] = fresh().into();
            }
        }
        self.saved.extend(early);
    }
}

#[derive(Default)]
struct Store {
    lists: Lists,
    /// Bumped by every change: lets a caller notice one cheaply.
    revision: u64,
    writer: Option<Sender<Lists>>,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    let mut guard = STORE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    f(guard.get_or_insert_with(Store::default))
}

/// Changes the list, then hands the new list to the writer, if any.
fn change(f: impl FnOnce(&mut Store)) {
    with(|store| {
        f(store);
        store.revision += 1;
        if let Some(writer) = &store.writer {
            let _ = writer.send(store.lists.clone());
        }
    });
}

/// The account's file; None when nothing may be written over it: a file
/// that could not be read (another program holds it), or one that is no list
/// and could not be set aside.
fn read(path: &Path) -> Option<Lists> {
    match read_published(path) {
        Published::Absent => Some(Lists::default()),
        Published::Refused(error) => {
            log::warn!("Cannot read the saved smart searches: {error}; those of this session are not saved");
            None
        }
        Published::Bytes(bytes) => match Lists::parse(&bytes) {
            Ok(lists) => Some(lists),
            Err(error) => match set_aside(path) {
                Ok(aside) => {
                    log::warn!("The saved smart searches are not readable ({error}): kept as {}", aside.display());
                    Some(Lists::default())
                }
                Err(refused) => {
                    log::warn!(
                        "The saved smart searches are not readable ({error}) and cannot be set aside ({refused}); those of this session are not saved"
                    );
                    None
                }
            },
        },
    }
}

fn write(path: &Path, lists: &Lists) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = lists
        .document()
        .and_then(|document| serde_json::to_vec_pretty(&document))
        .map_err(std::io::Error::other)?;
    crate::atomic_file::write(path, &bytes)
}

/// Opens the account's file at login: the searches are read off the frame
/// thread, then every change is written back atomically. Replaces the
/// searches of a previous account.
pub fn load(path: PathBuf) {
    let (writer, writes) = mpsc::unbounded::<Lists>();
    with(|store| {
        *store = Store {
            revision: store.revision + 1,
            ..Store::default()
        };
        store.writer = Some(writer.clone());
    });
    let spawned = std::thread::Builder::new().name("aurora-smart-searches".into()).spawn(move || {
        let read = read(&path);
        let writable = read.is_some();
        with(|store| {
            // this account still, and what was saved before the read stays after
            if store.writer.as_ref().is_some_and(|w| w.same_channel(&writer)) {
                let Some(read) = read else {
                    store.writer = None;
                    return;
                };
                let early = std::mem::replace(&mut store.lists, read).saved;
                let any_early = !early.is_empty();
                store.lists.append_early(early);
                store.revision += 1;
                // supersedes the queued write of the early list alone
                if any_early {
                    let _ = writer.send(store.lists.clone());
                }
            }
        });
        drop(writer);
        if !writable {
            return;
        }
        // a refused write is tried again, and once more when the account's
        // writer is dropped (save_retry)
        crate::save_retry::write_latest("smart searches", &writes, |lists| write(&path, lists));
    });
    if let Err(error) = spawned {
        log::warn!("Cannot start the smart searches' storage: {error}");
        with(|store| store.writer = None);
    }
}

/// The saved searches, in the order they were saved.
pub fn list() -> Vec<Saved> {
    with(|store| store.lists.saved.clone())
}

pub fn get(id: u64) -> Option<Saved> {
    with(|store| store.lists.saved.iter().find(|s| s.id == id).cloned())
}

/// Saves a new search; returns its id.
pub fn add(name: &str, query: SmartQuery) -> u64 {
    let mut id = 0;
    change(|store| {
        id = store.lists.next_id();
        store.lists.saved.push(Saved {
            id,
            name: name.trim().to_owned(),
            query,
        });
    });
    id
}

pub fn rename(id: u64, name: &str) {
    change(|store| {
        if let Some(saved) = store.lists.saved.iter_mut().find(|s| s.id == id) {
            saved.name = name.trim().to_owned();
        }
    });
}

/// Replaces the rules of a saved search.
pub fn update(id: u64, query: SmartQuery) {
    change(|store| {
        if let Some(saved) = store.lists.saved.iter_mut().find(|s| s.id == id) {
            saved.query = query;
        }
    });
}

/// The tag `from` became `to`: the rules of the searches that name it follow.
/// Those this build cannot read stay as they are.
pub fn rename_tag(from: &TagPath, to: &TagPath) {
    with(|store| {
        if rename_in(&mut store.lists.saved, from, to) {
            store.revision += 1;
            if let Some(writer) = &store.writer {
                let _ = writer.send(store.lists.clone());
            }
        }
    });
}

fn rename_in(saved: &mut [Saved], from: &TagPath, to: &TagPath) -> bool {
    let mut changed = false;
    for search in saved {
        changed |= search.query.rename_tag(from, to);
    }
    changed
}

pub fn delete(id: u64) {
    change(|store| store.lists.saved.retain(|s| s.id != id));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::inventory::smart::{Field, Node, Op, Rule};
    use serde_json::json;

    fn search(id: u64, name: &str) -> Saved {
        let mut query = SmartQuery::default();
        query.root.nodes.push(Node::Rule(Rule::text(Field::Name, Op::Contains, name)));
        Saved {
            id,
            name: name.into(),
            query,
        }
    }

    /// A search with a rule on a field no build has.
    fn newer(id: u64) -> Value {
        json!({ "id": id, "name": "newer", "query": { "root": { "nodes": [{ "Rule": { "field": "FromTheFuture", "text": "x" } }] } } })
    }

    fn value(saved: &Saved) -> Value {
        serde_json::to_value(saved).unwrap()
    }

    fn bytes(entries: &[Value]) -> Vec<u8> {
        serde_json::to_vec(entries).unwrap()
    }

    #[test]
    fn a_search_this_build_cannot_read_is_written_back_untouched_in_its_place() {
        let file = [value(&search(1, "boots")), newer(7), value(&search(3, "hats"))];
        let mut lists = Lists::parse(&bytes(&file)).unwrap();
        assert_eq!(lists.saved, [search(1, "boots"), search(3, "hats")], "the others are listed");
        assert_eq!(lists.document().unwrap(), file);
        assert_eq!(lists.next_id(), 8, "the id of the unread one is taken");
        lists.saved.clear();
        assert_eq!(lists.document().unwrap(), [newer(7)], "a shorter list still keeps it");
    }

    #[test]
    fn searches_saved_before_the_read_keep_their_ids() {
        let mut lists = Lists::parse(&bytes(&[value(&search(1, "boots")), newer(2)])).unwrap();
        lists.append_early(vec![search(1, "early"), search(2, "early too")]);
        let ids: Vec<u64> = lists.saved.iter().map(|s| s.id).collect();
        assert_eq!(ids, [3, 1, 2]);
        assert_eq!(lists.unread, [(1, newer(4))], "only its id changed");
    }

    #[test]
    fn saved_searches_follow_a_renamed_tag() {
        let path = |text: &str| TagPath::parse(text).unwrap();
        let tagged = |id, name: &str, tag: &str| Saved {
            id,
            name: name.into(),
            query: SmartQuery::tagged_under(&path(tag)),
        };
        let mut saved = [search(1, "boots"), tagged(2, "shirts", "clothing.shirt")];
        assert!(rename_in(&mut saved, &path("clothing"), &path("wear")));
        assert_eq!(saved, [search(1, "boots"), tagged(2, "shirts", "wear.shirt")]);
        assert!(!rename_in(&mut saved, &path("clothing"), &path("wear")), "nothing left to write");
    }

    #[test]
    fn a_file_that_is_no_list_is_set_aside_not_written_over() {
        let dir = std::env::temp_dir().join(format!("aurora-smart-searches-{}", uuid::Uuid::new_v4()));
        let path = dir.join(FILE);
        assert_eq!(read(&path), Some(Lists::default()), "no file yet");
        let lists = Lists {
            saved: vec![search(1, "boots")],
            unread: vec![(1, newer(2))],
        };
        write(&path, &lists).unwrap();
        assert_eq!(read(&path), Some(lists));
        std::fs::write(&path, "{ damaged").unwrap();
        assert_eq!(read(&path), Some(Lists::default()));
        assert!(!path.exists());
        let kept: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read_to_string(kept[0].path()).unwrap(), "{ damaged");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
