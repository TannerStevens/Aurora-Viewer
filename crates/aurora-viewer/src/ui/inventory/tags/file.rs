//! "Export…" and "Import…" of the Tags window. The dialogs, the reads and the
//! writes run on a thread, like the outfits' (`appearance::json`); the
//! state is the application's, so that closing the window stops nothing.

use crate::world::World;
use crate::world::inventory::tags::file::{Copy, Unusable};
use crate::world::inventory::tags::lost::whole;
use crate::world::notifications::{Data, Kind};
use std::io::Read;
use std::sync::mpsc::{Receiver, TryRecvError};
use uuid::Uuid;

/// More than any inventory's tags: a file past it is another one.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

enum Outcome {
    Saved,
    Read(Copy),
    Unusable(Unusable),
    Failed,
    Cancelled,
}

struct Job {
    scope: (Uuid, Uuid),
    receiver: Receiver<Outcome>,
}

#[derive(Default)]
pub struct TagsFile {
    job: Option<Job>,
}

/// Whose tags these are: a file chosen before a relog is not for the next
/// account.
fn scope(world: &World) -> (Uuid, Uuid) {
    (world.agent_id, world.inventory.root)
}

impl TagsFile {
    pub fn export(&mut self, ctx: &egui::Context, world: &World) {
        if self.job.is_some() || !world.inventory.tags.ready() {
            return;
        }
        let copy = Copy::of(&world.inventory.tags);
        let name = format!("aurora-inventory-tags-{}.json", chrono::Local::now().format("%Y-%m-%d"));
        self.spawn(ctx, world, move || {
            let Some(path) = dialog(aurora_i18n::tr!("inventory-tags-export")).set_file_name(name).save_file() else {
                return Outcome::Cancelled;
            };
            let bytes = copy.bytes().map_err(std::io::Error::other);
            match bytes.and_then(|bytes| crate::atomic_file::write(&path, &bytes)) {
                Ok(()) => Outcome::Saved,
                Err(error) => {
                    log::warn!("inventory tags: export failed: {error}");
                    Outcome::Failed
                }
            }
        });
    }

    pub fn import(&mut self, ctx: &egui::Context, world: &mut World) {
        if self.job.is_some() {
            return;
        }
        // (an item not read yet would be taken for one of another inventory)
        if !whole(&world.inventory) {
            say(world, Kind::Alert, aurora_i18n::tr!("inventory-tags-import-wait").to_owned());
            return;
        }
        self.spawn(ctx, world, || {
            let Some(path) = dialog(aurora_i18n::tr!("inventory-tags-import")).pick_file() else {
                return Outcome::Cancelled;
            };
            match read(&path, MAX_BYTES) {
                Ok(Some(bytes)) => Copy::parse(&bytes).map_or_else(Outcome::Unusable, Outcome::Read),
                Ok(None) => Outcome::Unusable(Unusable::Invalid),
                Err(error) => {
                    log::warn!("inventory tags: import failed: {error}");
                    Outcome::Failed
                }
            }
        });
    }

    fn spawn(&mut self, ctx: &egui::Context, world: &World, work: impl FnOnce() -> Outcome + Send + 'static) {
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        self.job = Some(Job {
            scope: scope(world),
            receiver,
        });
        // (without a thread the sender goes, and `poll` says it failed)
        if let Err(error) = std::thread::Builder::new().name("aurora-tags-file".into()).spawn(move || {
            let _ = sender.send(work());
            ctx.request_repaint();
        }) {
            log::warn!("cannot start the inventory tags' file worker: {error}");
        }
    }

    /// Takes what the thread gives, once a frame.
    pub fn poll(&mut self, world: &mut World) {
        let Some(job) = &self.job else { return };
        if job.scope != scope(world) {
            self.job = None;
            return;
        }
        let outcome = match job.receiver.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Outcome::Failed,
        };
        self.job = None;
        let (kind, text) = match outcome {
            Outcome::Cancelled => return,
            Outcome::Saved => (Kind::Info, aurora_i18n::tr!("inventory-tags-exported").to_owned()),
            Outcome::Failed => (Kind::Alert, aurora_i18n::tr!("inventory-tags-file-failed").to_owned()),
            Outcome::Unusable(Unusable::Invalid) => (Kind::Alert, aurora_i18n::tr!("inventory-tags-import-invalid").to_owned()),
            Outcome::Unusable(Unusable::Newer) => (Kind::Alert, aurora_i18n::tr!("inventory-tags-import-newer").to_owned()),
            Outcome::Read(copy) => add(world, &copy),
        };
        say(world, kind, text);
    }
}

/// Adds the tags of a file, as one step to undo; what to say of it.
fn add(world: &mut World, copy: &Copy) -> (Kind, String) {
    let inv = &mut world.inventory;
    // (the dialog can stay open for long)
    if !whole(inv) {
        return (Kind::Alert, aurora_i18n::tr!("inventory-tags-import-wait").to_owned());
    }
    let import = copy.import(inv);
    if let Err(refused) = inv.tags.step(import.changes, true) {
        log::warn!("inventory tags: import refused ({refused:?})");
        return (Kind::Alert, aurora_i18n::tr!("inventory-tags-file-failed").to_owned());
    }
    let text = aurora_i18n::tr!("inventory-tags-imported", count = import.tagged, skipped = import.skipped);
    (Kind::Info, text)
}

fn say(world: &mut World, kind: Kind, text: String) {
    world.notifications.push(kind, aurora_i18n::tr!("inventory-tags"), text, Data::None);
}

fn dialog(title: &str) -> rfd::FileDialog {
    rfd::FileDialog::new()
        .set_title(title)
        .add_filter(aurora_i18n::tr!("inventory-tags-file-type"), &["json"])
}

/// The file, or None past `max` bytes.
fn read(path: &std::path::Path, max: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(max + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= max).then_some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::inventory::tags::{Change, TagPath, Tags, snapshot};
    use crate::world::inventory::{FetchState, Inventory};

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    /// The demo's tagged inventory, all of it read.
    fn world() -> World {
        let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        world.agent_id = id(2);
        world.inventory.root = id(1);
        crate::world::inventory::demo::seed(&mut world.inventory, id(2));
        crate::world::inventory::demo::seed_tags(&mut world.inventory);
        for folder in world.inventory.folders.values_mut() {
            folder.state = FetchState::Fetched;
        }
        world.inventory.set_background_idle(true);
        world
    }

    fn tags_of(world: &World, item: u128) -> Vec<String> {
        let tags = &world.inventory.tags;
        tags.of(id(item)).iter().map(|tag| tags.path(*tag).to_string()).collect()
    }

    fn arrives(world: &World, outcome: Outcome) -> TagsFile {
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(outcome).ok();
        let scope = scope(world);
        TagsFile {
            job: Some(Job { scope, receiver }),
        }
    }

    #[test]
    fn an_exported_file_gives_the_tags_back_in_one_step() {
        let mut world = world();
        let bytes = Copy::of(&world.inventory.tags).bytes().unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.contains("wishlist") && !text.contains("creator"), "{text}");
        let was = tags_of(&world, 8100);
        // another computer: other tags, and an item that is not there
        world.inventory.tags = Tags::memory();
        let items = vec![snapshot(&world.inventory, id(8100)).unwrap()];
        let tag = TagPath::parse("here").unwrap();
        world.inventory.tags.apply(Change::Assign { items, tag }).unwrap();
        world.inventory.remove(&[id(8102)]);
        let copy = Copy::parse(&bytes).unwrap();
        let import = copy.import(&world.inventory);
        assert_eq!(import.skipped, 1);
        let mut file = arrives(&world, Outcome::Read(copy));
        file.poll(&mut world);
        assert!(file.job.is_none());
        let mut now = tags_of(&world, 8100);
        assert!(now.contains(&"here".to_owned()), "nothing is taken off");
        now.retain(|tag| tag != "here");
        assert_eq!(now, was);
        assert!(tags_of(&world, 8102).is_empty());
        let find = |world: &World, tag: &str| world.inventory.tags.find(&TagPath::parse(tag).unwrap());
        assert!(find(&world, "wishlist").is_some() && find(&world, "build.script").is_some());
        // again: nothing more, and no step
        let revision = world.inventory.tags.revision();
        arrives(&world, Outcome::Read(Copy::parse(&bytes).unwrap())).poll(&mut world);
        assert_eq!(world.inventory.tags.revision(), revision);
        assert!(world.inventory.tags.undo());
        assert_eq!(tags_of(&world, 8100), ["here"]);
        assert!(find(&world, "wishlist").is_none());
    }

    #[test]
    fn an_import_gives_notes_only_where_there_are_none() {
        let mut world = world();
        let tag = |tag: &str| TagPath::parse(tag).unwrap();
        let notes = |text: [&str; 3], cards: [(&str, u128); 4]| {
            let texts = ["demo", "build.script", "wishlist"].into_iter().zip(text);
            let texts = texts.map(|(at, text)| Change::Describe {
                tag: tag(at),
                text: text.into(),
            });
            let cards = cards.into_iter().map(|(at, card)| Change::Link {
                tag: tag(at),
                notecard: Some(id(card)),
            });
            texts.chain(cards).collect::<Vec<_>>()
        };
        // (8100 is an object, 9999 nothing here)
        let cards = [("demo", 8103), ("build.script", 8103), ("wishlist", 8100), ("animation", 9999)];
        let tags = &mut world.inventory.tags;
        tags.step(notes(["theirs", "theirs", "theirs"], cards), true).unwrap();
        let bytes = Copy::of(tags).bytes().unwrap();
        assert!(String::from_utf8(bytes.clone()).unwrap().contains("\"version\": 2"));
        tags.undo();
        let cards = [("demo", 8199), ("build.script", 0), ("wishlist", 0), ("animation", 0)];
        tags.step(notes(["mine", "", ""], cards), true).unwrap();
        tags.apply(Change::Delete { tag: tag("wishlist") }).unwrap();
        let said = |world: &World, at: &str| {
            let tags = &world.inventory.tags;
            let found = tags.find(&tag(at)).expect("the tag");
            (tags.description(found).to_owned(), tags.notecard(found).map(|id| id.as_u128()))
        };
        arrives(&world, Outcome::Read(Copy::parse(&bytes).unwrap())).poll(&mut world);
        assert_eq!(said(&world, "demo"), ("mine".into(), Some(8199)));
        assert_eq!(said(&world, "build.script"), ("theirs".into(), Some(8103)));
        assert_eq!(said(&world, "wishlist"), ("theirs".into(), None));
        assert_eq!(said(&world, "animation"), (String::new(), None));
        assert!(world.inventory.tags.undo());
        assert_eq!(said(&world, "build.script"), (String::new(), None), "one step");
    }

    #[test]
    fn a_file_is_added_only_to_the_account_that_asked_and_once_it_is_loaded() {
        let mut world = world();
        let copy = Copy::of(&world.inventory.tags);
        world.inventory.tags = Tags::memory();
        world.inventory.set_background_idle(false);
        arrives(&world, Outcome::Read(copy)).poll(&mut world);
        assert!(world.inventory.tags.roots().is_empty(), "still loading");
        world.inventory.set_background_idle(true);
        let mut file = arrives(
            &world,
            Outcome::Read(Copy::parse(br#"{"format":"aurora-inventory-tags","version":1,"tags":{"a":[]}}"#).unwrap()),
        );
        world.agent_id = id(3);
        file.poll(&mut world);
        assert!(file.job.is_none() && world.inventory.tags.roots().is_empty());
    }

    #[test]
    fn other_files_and_newer_ones_are_refused() {
        let refused = |text: &str| Copy::parse(text.as_bytes()).err();
        // the account's own file is not one either
        for text in [
            "",
            "[]",
            r#"{"version":1,"tags":{}}"#,
            r#"{"format":"other","version":1,"tags":{}}"#,
            r#"{"format":"aurora-inventory-tags","version":1}"#,
        ] {
            assert_eq!(refused(text), Some(Unusable::Invalid), "{text}");
        }
        let newer = r#"{"format":"aurora-inventory-tags","version":3,"tags":{"a":[]}}"#;
        assert_eq!(refused(newer), Some(Unusable::Newer));
        // a bad entry costs itself only
        let damaged = r#"{"format":"aurora-inventory-tags","version":1,"tags":{"a":["x"],"..":[],"b":[]}}"#;
        assert_eq!(
            Copy::parse(damaged.as_bytes()).unwrap().import(&Inventory::default()).changes.len(),
            2
        );
    }

    #[test]
    fn a_file_too_large_is_not_read_whole() {
        let path = std::env::temp_dir().join(format!("aurora-tags-import-{}.json", Uuid::new_v4()));
        std::fs::write(&path, [b'x'; 10]).unwrap();
        assert_eq!(read(&path, 10).unwrap().map(|bytes| bytes.len()), Some(10));
        assert!(read(&path, 9).unwrap().is_none());
        std::fs::remove_file(&path).unwrap();
        assert!(read(&path, 9).is_err());
    }
}
