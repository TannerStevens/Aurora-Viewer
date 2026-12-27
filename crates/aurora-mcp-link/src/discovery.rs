//! Where a running viewer says how to reach it: one file per viewer in a
//! folder only the user can enter, named after its process. It holds the
//! port and the secret of this run, and goes away with the server. A file
//! left by a viewer that crashed is harmless (nobody proves its secret) and
//! is removed by the next server ([`sweep`]).

use crate::auth::Secret;
use aurora_json_rpc::private_files::{create_user_only, create_user_only_dir};
use serde_json::{Value, json};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// The largest file read.
const MAX_FILE: u64 = 4096;
/// More files than viewers that can run: the rest is not read.
const MAX_FILES: usize = 64;

#[derive(Debug, Clone)]
pub struct Entry {
    pub port: u16,
    pub pid: u32,
    /// The account's name, to choose between several viewers. It stays on
    /// this computer: the shim never sends it.
    pub account: String,
    pub secret: Secret,
}

impl Entry {
    fn to_json(&self) -> Value {
        json!({ "v": 1, "port": self.port, "pid": self.pid, "account": self.account, "secret": self.secret.to_hex() })
    }

    fn read(path: &Path) -> Option<Entry> {
        let mut text = String::new();
        fs::File::open(path).ok()?.take(MAX_FILE).read_to_string(&mut text).ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        if value.get("v")?.as_u64()? != 1 {
            return None;
        }
        Some(Entry {
            port: u16::try_from(value.get("port")?.as_u64()?).ok().filter(|port| *port != 0)?,
            pid: u32::try_from(value.get("pid")?.as_u64()?).ok()?,
            account: value.get("account")?.as_str()?.to_owned(),
            secret: Secret::from_hex(value.get("secret")?.as_str()?)?,
        })
    }
}

/// The folder of the files, in the viewer's local data. A demo has its own:
/// an assistant set up for the user's viewer never lands in a demo, nor the
/// other way round.
pub fn folder(data_local: &Path, demo: bool) -> PathBuf {
    let folder = data_local.join("agent-link");
    if demo { folder.join("demo") } else { folder }
}

/// The file of a server that runs; dropped, it is removed.
#[derive(Debug)]
pub struct Published {
    path: PathBuf,
}

impl Published {
    /// Written whole under another name first: a reader never sees half of it.
    pub fn new(folder: &Path, entry: &Entry) -> io::Result<Published> {
        make_folder(folder)?;
        let path = folder.join(format!("{}.json", entry.pid));
        let partial = folder.join(format!("{}.new", entry.pid));
        // of an earlier process that had this number
        remove(&partial)?;
        let mut file = create_user_only(&partial)?;
        let written = file.write_all(entry.to_json().to_string().as_bytes());
        drop(file);
        if let Err(e) = written.and_then(|()| fs::rename(&partial, &path)) {
            let _ = fs::remove_file(&partial);
            return Err(e);
        }
        Ok(Published { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Published {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Each folder that is missing is made for the user only. One that exists is
/// kept as it is: the files protect themselves.
fn make_folder(folder: &Path) -> io::Result<()> {
    if folder.is_dir() {
        return Ok(());
    }
    if let Some(parent) = folder.parent() {
        make_folder(parent)?;
    }
    match create_user_only_dir(folder) {
        // another viewer made it meanwhile
        Err(_) if folder.is_dir() => Ok(()),
        made => made,
    }
}

/// The files of the folder, the viewers that are gone included.
pub fn list(folder: &Path) -> Vec<(PathBuf, Entry)> {
    let Ok(files) = fs::read_dir(folder) else { return Vec::new() };
    let mut entries: Vec<(PathBuf, Entry)> = files
        .flatten()
        .map(|file| file.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .take(MAX_FILES)
        .filter_map(|path| Entry::read(&path).map(|entry| (path, entry)))
        .collect();
    entries.sort_by_key(|(_, entry)| entry.pid);
    entries
}

/// Removes the files whose port nobody listens on. Each check may take a
/// couple of seconds: never on the main thread.
pub fn sweep(folder: &Path, own_pid: u32) {
    for (path, entry) in list(folder) {
        if entry.pid != own_pid && crate::client::nobody_listens(entry.port) {
            log::info!("agent link: removed the file of a viewer that is gone");
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A folder of its own, removed at the end.
    pub(crate) struct Temp(pub PathBuf);
    impl Temp {
        pub(crate) fn new() -> Temp {
            let path = std::env::temp_dir().join(format!("aurora-agent-link-test-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).expect("test folder");
            Temp(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn entry(pid: u32, port: u16) -> Entry {
        Entry {
            port,
            pid,
            account: "Demo Resident".into(),
            secret: Secret::new().expect("secret"),
        }
    }

    #[test]
    fn a_file_is_read_back_and_goes_away_with_its_server() {
        let temp = Temp::new();
        let folder = folder(&temp.0, true);
        let written = entry(7, 4242);
        let published = Published::new(&folder, &written).expect("published");
        let found = list(&folder);
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].1.port, found[0].1.pid, found[0].1.account.as_str()),
            (4242, 7, "Demo Resident")
        );
        assert_eq!(found[0].1.secret.to_hex(), written.secret.to_hex());
        // a second start of the same process replaces it
        let again = Published::new(&folder, &entry(7, 4243)).expect("again");
        assert_eq!(list(&folder)[0].1.port, 4243);
        drop(again);
        assert!(list(&folder).is_empty());
        drop(published);
    }

    #[test]
    fn the_demo_has_its_own_folder() {
        let temp = Temp::new();
        let _demo = Published::new(&folder(&temp.0, true), &entry(7, 4242)).expect("published");
        assert!(list(&folder(&temp.0, false)).is_empty());
    }

    #[test]
    fn files_that_say_nothing_useful_are_passed_over() {
        let temp = Temp::new();
        for (name, text) in [
            ("a.json", ""),
            ("b.json", "[]"),
            ("c.json", r#"{"v":1,"port":0,"pid":1,"account":"","secret":""}"#),
            ("d.json", r#"{"v":1,"port":70000,"pid":1,"account":"","secret":""}"#),
            ("e.txt", "x"),
        ] {
            fs::write(temp.0.join(name), text).expect("file");
        }
        assert!(list(&temp.0).is_empty());
        assert!(list(&temp.0.join("missing")).is_empty());
    }

    #[test]
    fn a_sweep_removes_the_files_nobody_answers_for() {
        let temp = Temp::new();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("listener");
        let alive = listener.local_addr().expect("address").port();
        let gone = {
            let closed = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("listener");
            closed.local_addr().expect("address").port()
        };
        let _a = Published::new(&temp.0, &entry(1, alive)).expect("alive");
        let _b = Published::new(&temp.0, &entry(2, gone)).expect("gone");
        let _c = Published::new(&temp.0, &entry(3, gone)).expect("own");
        sweep(&temp.0, 3);
        let left: Vec<u32> = list(&temp.0).iter().map(|(_, e)| e.pid).collect();
        assert_eq!(left, [1, 3]);
    }
}
