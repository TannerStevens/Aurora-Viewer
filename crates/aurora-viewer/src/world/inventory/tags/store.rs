//! The account's tags on the disk (`inventory-tags.json`): a whole-file JSON
//! snapshot, read and written by a thread of its own. The thread keeps its
//! own copy of the index and applies the changes the frame sends it, so the
//! frame never copies nor encodes the whole.
//!
//! These tags exist nowhere else, so a doubt never costs the file:
//! - held by another program (an antivirus), it is read again until it
//!   opens. It is most likely whole: it is neither replaced nor moved;
//! - not understood, it is set aside under another name, and if that fails
//!   nothing is written over it this session;
//! - from a newer build, it is only read;
//! - before the first write of a session, the file as it was at the login is
//!   kept as `inventory-tags.bak.json`.

use super::index::Index;
use super::path::TagPath;
use super::{Change, MAX_DESCRIPTION, Snapshot, described};
use crate::atomic_file::{self, Published};
use crate::save_retry::Backoff;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// The newest file format this build reads and writes. A file without notes
/// is still written as version 1, for the builds that know no others; they
/// only read one with notes, which they would lose at their next write.
pub const VERSION: u64 = 2;

/// The waits of the thread, shorter in the tests.
#[derive(Clone, Copy)]
pub struct Timing {
    /// From the first change owed to its write: the changes of a few clicks
    /// go together, and steady ones cannot put it off.
    pub debounce: Duration,
    pub read_again: Backoff,
    pub write_again: Backoff,
    /// The longest the frame waits for the last write (a relog, the exit):
    /// a flush and the 2 s a file held by another program may take on
    /// Windows (atomic_file.rs), as the settings' last write.
    pub last_write: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            debounce: Duration::from_secs(1),
            read_again: Backoff::new(Duration::from_secs(1), Duration::from_secs(60)),
            write_again: Backoff::default(),
            last_write: Duration::from_secs(3),
        }
    }
}

/// What the file gave.
pub struct Loaded {
    pub index: Index,
    /// Nothing will be written this session.
    pub read_only: bool,
}

pub struct Store {
    pub loaded: Receiver<Loaded>,
    /// A step whole in each message, so that no write falls inside one.
    changes: Option<Sender<Vec<Change>>>,
    worker: Option<JoinHandle<()>>,
    /// Closed when the thread ends.
    ended: Receiver<()>,
    last_write: Duration,
}

impl Store {
    /// None when the system gives no thread.
    pub fn open(path: PathBuf) -> Option<Store> {
        Self::open_with(path, Timing::default(), atomic_file::read_published)
    }

    pub fn open_with(path: PathBuf, timing: Timing, read: impl FnMut(&Path) -> Published + Send + 'static) -> Option<Store> {
        let (loaded_tx, loaded) = crossbeam_channel::bounded(1);
        let (changes, received) = crossbeam_channel::unbounded();
        let (running, ended) = crossbeam_channel::bounded::<()>(0);
        let worker = std::thread::Builder::new().name("aurora-inventory-tags".into()).spawn(move || {
            // dropped last, when the thread returns or unwinds: `ended` closes
            let _running = running;
            work(&path, timing, read, &loaded_tx, &received);
        });
        match worker {
            Ok(worker) => Some(Store {
                loaded,
                changes: Some(changes),
                worker: Some(worker),
                ended,
                last_write: timing.last_write,
            }),
            Err(error) => {
                log::warn!("Cannot start the inventory tags' storage: {error}");
                None
            }
        }
    }

    /// Hands a step to the writer; false when its thread is gone.
    pub fn send(&self, step: Vec<Change>) -> bool {
        self.changes.as_ref().is_some_and(|changes| changes.send(step).is_ok())
    }
}

/// The owner goes: what is owed is written at once, waited for
/// [`Timing::last_write`] at most. Past it the thread ends on its own, and a
/// write the process ends in the middle of leaves the file as it was.
impl Drop for Store {
    fn drop(&mut self) {
        self.changes.take();
        let Some(worker) = self.worker.take() else { return };
        // (nothing is ever sent: closed, the thread has returned)
        if self.ended.recv_timeout(self.last_write) == Err(RecvTimeoutError::Timeout) {
            log::warn!(
                "the inventory tags' last write still runs after {:?}: not waited for",
                self.last_write
            );
            return;
        }
        let _ = worker.join();
    }
}

/// One thread at a time per file, from its read to its last write: after a
/// quick relog, a writer left behind by the bound above would otherwise
/// write over a file the next one has already read.
fn turn(path: &Path) -> Arc<parking_lot::Mutex<()>> {
    static TURNS: LazyLock<parking_lot::Mutex<HashMap<PathBuf, Arc<parking_lot::Mutex<()>>>>> = LazyLock::new(Default::default);
    TURNS.lock().entry(path.to_owned()).or_default().clone()
}

fn work(
    path: &Path,
    mut timing: Timing,
    mut read: impl FnMut(&Path) -> Published,
    loaded: &Sender<Loaded>,
    changes: &Receiver<Vec<Change>>,
) {
    let turn = turn(path);
    let _turn = turn.lock();
    let previous = loop {
        match read(path) {
            Published::Bytes(bytes) => break Some(bytes),
            Published::Absent => break None,
            Published::Refused(error) => {
                let wait = timing.read_again.failed(Instant::now());
                log::warn!("Cannot read the inventory tags ({error}); read again in {} s", wait.as_secs());
                // (no change comes before the index is handed over: only
                // the owner going ends the wait early)
                if changes.recv_timeout(wait) == Err(RecvTimeoutError::Disconnected) {
                    return;
                }
            }
        }
    };
    let (mut index, read_only, mut previous) = open(path, previous);
    let _ = loaded.send(Loaded {
        index: index.clone(),
        read_only,
    });
    if read_only {
        return;
    }
    // when what is owed is written
    let mut due: Option<Instant> = None;
    loop {
        let got = match due {
            None => changes.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(at) => changes.recv_timeout(at.saturating_duration_since(Instant::now())),
        };
        match got {
            Ok(step) => {
                for change in &step {
                    if index.apply(change).is_err() {
                        log::warn!("inventory tags: the writer refused a change the viewer made");
                    }
                }
                let now = Instant::now();
                if now < *due.get_or_insert(now + timing.debounce) {
                    continue;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                if due.is_some()
                    && let Err(error) = save(path, &index, &mut previous)
                {
                    log::warn!("inventory tags not saved at exit: {error}");
                }
                return;
            }
        }
        match save(path, &index, &mut previous) {
            Ok(()) => {
                due = None;
                timing.write_again.succeeded();
            }
            Err(error) => {
                let now = Instant::now();
                let wait = timing.write_again.failed(now);
                log::warn!("inventory tags not saved ({error}); tried again in {} s", wait.as_secs());
                due = Some(now + wait);
            }
        }
    }
}

/// The index of the file's `bytes`, whether it is only read, and the bytes
/// the session's `.bak` keeps.
fn open(path: &Path, bytes: Option<Vec<u8>>) -> (Index, bool, Option<Vec<u8>>) {
    let Some(bytes) = bytes else {
        return (Index::default(), false, None);
    };
    match parse(&bytes) {
        Ok(Read { index, newer: true, .. }) => {
            log::warn!("The inventory tags were written by a newer version: only read");
            (index, true, None)
        }
        Ok(Read { index, damaged: false, .. }) => (index, false, Some(bytes)),
        // the rest of the file is good: used, with a copy of the whole kept
        // before the next write leaves the bad entries out
        Ok(Read { index, .. }) => {
            let aside = atomic_file::aside_path(path);
            match atomic_file::write(&aside, &bytes) {
                Ok(()) => {
                    log::warn!("Some inventory tags are not readable: the file is kept as {}", aside.display());
                    (index, false, Some(bytes))
                }
                Err(error) => {
                    log::warn!("Some inventory tags are not readable and the file cannot be copied ({error}): nothing is saved");
                    (index, true, None)
                }
            }
        }
        Err(why) => match atomic_file::set_aside(path) {
            Ok(aside) => {
                log::warn!("The inventory tags are not readable ({why}): kept as {}", aside.display());
                (Index::default(), false, None)
            }
            Err(error) => {
                log::warn!("The inventory tags are not readable ({why}) and cannot be set aside ({error}): nothing is saved");
                (Index::default(), true, None)
            }
        },
    }
}

/// Writes the index, after the copy of what the login found, made once.
fn save(path: &Path, index: &Index, previous: &mut Option<Vec<u8>>) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    if let Some(bytes) = previous.take()
        && let Err(error) = atomic_file::write(&path.with_extension("bak.json"), &bytes)
    {
        log::warn!("Cannot keep a copy of the inventory tags: {error}");
    }
    atomic_file::write(path, &encode(index).map_err(std::io::Error::other)?)
}

/// Sorted, so that the same tags always give the same file.
#[derive(Serialize)]
struct Document<'a> {
    version: u64,
    tags: BTreeMap<&'a str, Vec<Uuid>>,
    items: BTreeMap<Uuid, &'a Snapshot>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    notes: BTreeMap<&'a str, Note<'a>>,
}

/// What a tag says of itself.
#[derive(Serialize)]
pub struct Note<'a> {
    #[serde(skip_serializing_if = "str::is_empty")]
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    notecard: Option<Uuid>,
}

/// The tags that have a description or a notecard, and the version of the
/// file that holds them.
pub fn notes(index: &Index) -> (u64, BTreeMap<&str, Note<'_>>) {
    let notes: BTreeMap<_, _> = index
        .all()
        .into_iter()
        .map(|tag| {
            let (text, notecard) = (index.description(tag), index.notecard(tag));
            (index.path(tag).as_str(), Note { text, notecard })
        })
        .filter(|(_, note)| !note.text.is_empty() || note.notecard.is_some())
        .collect();
    (if notes.is_empty() { 1 } else { VERSION }, notes)
}

/// Every tag with its items, both sorted.
pub fn by_path(index: &Index) -> BTreeMap<&str, Vec<Uuid>> {
    index
        .all()
        .into_iter()
        .map(|tag| {
            let mut items: Vec<Uuid> = index.items(tag).iter().copied().collect();
            items.sort_unstable();
            (index.path(tag).as_str(), items)
        })
        .collect()
}

pub fn encode(index: &Index) -> serde_json::Result<Vec<u8>> {
    let (version, notes) = notes(index);
    serde_json::to_vec(&Document {
        version,
        tags: by_path(index),
        items: index.snapshots().iter().map(|(id, snapshot)| (*id, snapshot)).collect(),
        notes,
    })
}

/// A file read.
pub struct Read {
    pub index: Index,
    pub newer: bool,
    /// An entry was left out.
    pub damaged: bool,
}

/// Reads what it can of the file, entry by entry; an error when it is no
/// tags file. Paths that normalize to the same tag are one tag, and
/// ancestors missing from the list are made.
pub fn parse(bytes: &[u8]) -> Result<Read, String> {
    parse_value(&serde_json::from_slice(bytes).map_err(|error| error.to_string())?)
}

pub fn parse_value(root: &Value) -> Result<Read, String> {
    let version = root["version"].as_u64().ok_or("no version")?;
    let newer = version > VERSION;
    let mut read = Read {
        index: Index::default(),
        newer,
        damaged: false,
    };
    let Some(tags) = root["tags"].as_object() else {
        return if newer { Ok(read) } else { Err("no tags".into()) };
    };
    for (path, items) in tags {
        let (Ok(path), Some(items)) = (TagPath::parse(path), items.as_array()) else {
            read.damaged = true;
            continue;
        };
        let (tag, _) = read.index.ensure(&path);
        for item in items {
            match item.as_str().and_then(|id| Uuid::parse_str(id).ok()) {
                Some(id) => {
                    read.index.attach(id, tag);
                }
                None => read.damaged = true,
            }
        }
    }
    match &root["items"] {
        Value::Object(items) => {
            for (id, snapshot) in items {
                match (Uuid::parse_str(id), Snapshot::deserialize(snapshot)) {
                    (Ok(id), Ok(snapshot)) => read.index.remember(id, &snapshot),
                    _ => read.damaged = true,
                }
            }
        }
        Value::Null => {}
        _ => read.damaged = true,
    }
    match &root["notes"] {
        Value::Object(notes) => {
            for (path, note) in notes {
                read.damaged |= !read_note(&mut read.index, path, note);
            }
        }
        Value::Null => {}
        _ => read.damaged = true,
    }
    Ok(read)
}

/// Gives the tag at `path` its note; whether all of it was understood. Of two
/// spellings of a tag, the first one counts.
fn read_note(index: &mut Index, path: &str, note: &Value) -> bool {
    let (Ok(tag), Some(note)) = (TagPath::parse(path), note.as_object()) else {
        return false;
    };
    let Some(id) = index.find(&tag) else { return false };
    let mut whole = true;
    let mut changes = Vec::new();
    match note.get("text") {
        Some(Value::String(text)) if index.description(id).is_empty() => {
            // (one too long, written by hand, is cut)
            let text = described(text).chars().take(MAX_DESCRIPTION).collect();
            changes.push(Change::Describe { tag: tag.clone(), text });
        }
        None | Some(Value::String(_)) => {}
        Some(_) => whole = false,
    }
    if let Some(notecard) = note.get("notecard") {
        match notecard.as_str().and_then(|id| Uuid::parse_str(id).ok()) {
            Some(notecard) if index.notecard(id).is_none() => changes.push(Change::Link {
                tag,
                notecard: Some(notecard),
            }),
            Some(_) => {}
            None => whole = false,
        }
    }
    for change in changes {
        whole &= index.apply(&change).is_ok();
    }
    whole
}
