//! Agent Link's log, on this PC only: everything an assistant asked, all
//! that was sent to it, every answer of the user (`aurora_mcp::audit`). One
//! folder for each account, readable by the user only, one JSON line for
//! each record. It is kept 30 days and 20 MB, and the user can delete it.
//! A picture that was sent is a file beside the line that names it: it counts
//! in the 20 MB, and goes with the file that holds the line.
//!
//! Beside it, what was used of the limits of the day: connecting again, or
//! starting the viewer again, gives nothing back.
//!
//! Written by a thread of its own: an answer can be large, and the disk slow.
//! What the changes did (`aurora_mcp::history`) is the one thing read back,
//! by the same thread: after all that was written before.

use aurora_json_rpc::private_files::{create_user_only, create_user_only_dir};
use aurora_mcp::Now;
use aurora_mcp::audit::{Answer, End, Event, Record};
use aurora_mcp::budget::{Daily, Limits};
use aurora_mcp::history::{Change, Earlier};
use aurora_mcp::output::Picture;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;

const DAYS: u64 = aurora_mcp::history::DAYS;
const MAX_BYTES: u64 = 20 * 1024 * 1024;
/// A new file after this: the oldest ones go whole.
const PART_BYTES: u64 = 2 * 1024 * 1024;
const DAILY: &str = "daily.json";
/// The things of the changes read back at once: past it, the oldest changes
/// are left out, and the answer says that there may be more.
const MAX_THINGS_READ: usize = 50_000;

enum Order {
    Write {
        day: u64,
        line: Value,
        pictures: Vec<Picture>,
    },
    Daily(Daily),
    Clear,
    /// The changes that ended at `since` or later.
    Read {
        since: u64,
        answer: mpsc::Sender<Earlier>,
    },
}

pub struct AuditLog {
    folder: PathBuf,
    orders: Option<mpsc::Sender<Order>>,
    writer: Option<JoinHandle<()>>,
    daily: Daily,
}

impl AuditLog {
    /// Opens the log in `folder`, with what was used today.
    pub fn open(folder: PathBuf, limits: &Limits, now: Now) -> (AuditLog, Daily) {
        let daily = read_daily(&folder.join(DAILY), limits, now);
        let (orders, todo) = mpsc::channel();
        let files = Files {
            folder: folder.clone(),
            current: None,
        };
        let day = now.day();
        let writer = std::thread::Builder::new()
            .name("agent-link-log".into())
            .spawn(move || files.run(&todo, day))
            .map_err(|e| log::error!("agent link: no log: {e}"))
            .ok();
        let log = AuditLog {
            folder,
            orders: Some(orders),
            writer,
            daily,
        };
        (log, daily)
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    fn order(&self, order: Order) {
        if let Some(orders) = &self.orders {
            let _ = orders.send(order);
        }
    }

    pub fn write(&self, record: &Record) {
        self.order(Order::Write {
            day: record.unix / 86_400,
            line: line(record),
            pictures: match &record.event {
                Event::Sent { pictures, .. } => pictures.clone(),
                _ => Vec::new(),
            },
        });
    }

    pub fn write_change(&self, change: &Change) {
        self.order(Order::Write {
            day: change.unix / 86_400,
            line: change.to_json(),
            pictures: Vec::new(),
        });
    }

    /// Asks for the changes that ended at `since` or later. None: there is no
    /// one to read them.
    pub fn changes_since(&self, since: u64) -> Option<mpsc::Receiver<Earlier>> {
        let (answer, earlier) = mpsc::channel();
        self.orders.as_ref()?.send(Order::Read { since, answer }).ok()?;
        Some(earlier)
    }

    pub fn keep_daily(&mut self, daily: Daily) {
        if daily != self.daily {
            self.daily = daily;
            self.order(Order::Daily(daily));
        }
    }

    /// Deletes every record, with its pictures. What was used of the day stays.
    pub fn clear(&self) {
        self.order(Order::Clear);
    }
}

impl Drop for AuditLog {
    /// Waits for what is left to write: a few lines.
    fn drop(&mut self) {
        self.orders = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

/// A record as the file has it; the names of its pictures are added once
/// they are written ([`Files::write`]).
fn line(record: &Record) -> Value {
    // a body is JSON already: kept readable, not quoted inside a text
    let tree = |text: &str| serde_json::from_str::<Value>(text).unwrap_or_else(|_| json!(text));
    let mut line = match &record.event {
        Event::Connected { client } => json!({ "event": "connected", "client": client }),
        Event::Accepted => json!({ "event": "accepted" }),
        Event::Waits { client } => json!({ "event": "waits", "client": client }),
        Event::Choice { name, on } => json!({ "event": "choice", "name": name, "on": on }),
        Event::Called { tool, arguments } => json!({ "event": "called", "tool": tool, "arguments": tree(arguments) }),
        Event::Sent { tool, body, .. } => json!({ "event": "sent", "tool": tool, "body": tree(body) }),
        Event::Refused { tool, why } => json!({ "event": "refused", "tool": tool, "why": why.code(), "message": why.message() }),
        Event::Queued { job, tool } => json!({ "event": "queued", "job": job.to_string(), "tool": tool }),
        Event::Asked { job, tool, count } => json!({ "event": "asked", "job": job.to_string(), "tool": tool, "count": count }),
        // (the names are in the arguments of the call, above)
        Event::Unasked { job, tool, cost, .. } => json!({ "event": "unasked", "job": job.to_string(), "tool": tool, "count": cost }),
        Event::Answered { job, answer } => {
            let answer = match answer {
                Answer::Approved => "approved",
                Answer::Declined => "declined",
                Answer::Expired => "expired",
            };
            json!({ "event": "answered", "job": job.to_string(), "answer": answer })
        }
        Event::JobEnded { job, state, why } => {
            let mut line = json!({ "event": "job_ended", "job": job.to_string(), "state": state });
            if let Some(why) = why {
                line["why"] = json!(why.code());
                line["message"] = json!(why.message());
            }
            line
        }
        Event::Undone { job, left } => json!({ "event": "undone", "job": job.to_string(), "left": left }),
        Event::Ended(why) => {
            let why = match why {
                End::Disconnected => "disconnected",
                End::Stopped => "stopped",
                End::Refused => "refused",
                End::Off => "off",
                End::Expired => "expired",
                End::Replaced => "replaced",
            };
            json!({ "event": "ended", "why": why })
        }
    };
    line["unix"] = json!(record.unix);
    line
}

/// What was used today. A file that is there and cannot be read counts as a
/// day used up: damaging it gives nothing back.
fn read_daily(path: &Path, limits: &Limits, now: Now) -> Daily {
    let used_up = Daily {
        day: now.day(),
        actions: limits.actions_per_day,
        lookups: limits.lookups_per_day,
    };
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Daily {
                day: now.day(),
                ..Daily::default()
            };
        }
        Err(_) => return used_up,
    };
    let number = |value: &Value, name: &str| value.get(name).and_then(Value::as_u64);
    let read = |value: Value| {
        Some(Daily {
            day: number(&value, "day")?,
            actions: u32::try_from(number(&value, "actions")?).ok()?,
            lookups: u32::try_from(number(&value, "lookups")?).ok()?,
        })
    };
    serde_json::from_slice(&bytes).ok().and_then(read).unwrap_or(used_up)
}

/// The files of the folder, for the thread that writes them.
struct Files {
    folder: PathBuf,
    current: Option<Part>,
}

struct Part {
    day: u64,
    number: u32,
    file: fs::File,
    /// With those of its pictures.
    bytes: u64,
    pictures: u32,
}

fn part_name(day: u64, part: u32) -> String {
    format!("{day:06}-{part:03}.jsonl")
}

/// The file of a picture named by a line of the part.
fn picture_name(day: u64, part: u32, picture: u32) -> String {
    format!("{day:06}-{part:03}-{picture:03}.jpg")
}

/// The day and the number of the part a file belongs to, the lines or a
/// picture; None for another file.
fn part_of(name: &str) -> Option<(u64, u32)> {
    let name = match name.strip_suffix(".jpg") {
        Some(picture) => {
            let (part, number) = picture.rsplit_once('-')?;
            number.parse::<u32>().ok()?;
            part
        }
        None => name.strip_suffix(".jsonl")?,
    };
    let (day, part) = name.split_once('-')?;
    Some((day.parse().ok()?, part.parse().ok()?))
}

/// Which parts go, the oldest first: those past their days, then as many as
/// it takes to leave `room` bytes for one more.
fn too_much(mut parts: Vec<((u64, u32), u64)>, today: u64, room: u64) -> Vec<(u64, u32)> {
    parts.sort_unstable();
    let mut total: u64 = parts.iter().map(|(_, bytes)| bytes).sum();
    let mut gone = Vec::new();
    for (part, bytes) in parts {
        if part.0 + DAYS <= today || total + room > MAX_BYTES {
            total -= bytes;
            gone.push(part);
        }
    }
    gone
}

impl Files {
    fn run(mut self, todo: &mpsc::Receiver<Order>, today: u64) {
        self.tidy(today, PART_BYTES);
        while let Ok(order) = todo.recv() {
            let done = match order {
                Order::Write { day, line, pictures } => self.write(day, line, &pictures),
                Order::Daily(daily) => self.write_daily(daily),
                Order::Clear => {
                    self.current = None;
                    self.parts().into_iter().try_for_each(|(part, _)| self.remove(part))
                }
                Order::Read { since, answer } => {
                    // (one that nobody waits for any more)
                    let _ = answer.send(self.read_changes(since));
                    Ok(())
                }
            };
            if let Err(e) = done {
                log::warn!("agent link: the log could not be written: {e}");
            }
        }
    }

    /// The files of the log, each with the part it belongs to.
    fn files(&self) -> impl Iterator<Item = ((u64, u32), fs::DirEntry)> {
        let files = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        files.filter_map(|file| Some((part_of(file.file_name().to_str()?)?, file)))
    }

    /// The parts, with the bytes of their lines and pictures.
    fn parts(&self) -> Vec<((u64, u32), u64)> {
        let mut parts = BTreeMap::new();
        for (part, file) in self.files() {
            *parts.entry(part).or_default() += file.metadata().map_or(0, |data| data.len());
        }
        parts.into_iter().collect()
    }

    /// The changes that ended at `since` or later, the newest parts first.
    /// The other lines, and those of an older version, are passed over.
    fn read_changes(&self, since: u64) -> Earlier {
        let mut earlier = Earlier::default();
        let mut things = 0;
        for ((day, number), _) in self.parts().into_iter().rev().filter(|((day, _), _)| *day >= since / 86_400) {
            let bytes = match fs::read(self.folder.join(part_name(day, number))) {
                Ok(bytes) => bytes,
                Err(e) => {
                    log::warn!("agent link: a part of the log could not be read: {e}");
                    earlier.incomplete = true;
                    continue;
                }
            };
            for line in String::from_utf8_lossy(&bytes)
                .lines()
                .rev()
                .filter(|line| line.contains(Change::EVENT))
            {
                let change = serde_json::from_str(line).ok().and_then(|line| Change::from_json(&line));
                let Some(change) = change.filter(|change| change.unix >= since) else {
                    continue;
                };
                things += change.parts.iter().map(|part| part.things.len()).sum::<usize>();
                if things > MAX_THINGS_READ {
                    earlier.incomplete = true;
                    return earlier;
                }
                earlier.changes.push(change);
            }
        }
        earlier
    }

    /// Deletes a part whole: its lines, its pictures.
    fn remove(&self, part: (u64, u32)) -> io::Result<()> {
        let mut done = Ok(());
        for (_, file) in self.files().filter(|(of, _)| *of == part) {
            // (one that cannot go does not keep the others)
            done = fs::remove_file(file.path()).and(done);
        }
        done
    }

    fn tidy(&self, today: u64, room: u64) {
        for part in too_much(self.parts(), today, room) {
            if let Err(e) = self.remove(part) {
                log::warn!("agent link: an old log could not be deleted: {e}");
            }
        }
    }

    fn make_folder(&self) -> io::Result<()> {
        for folder in self.folder.ancestors().collect::<Vec<_>>().into_iter().rev() {
            if !folder.as_os_str().is_empty() && !folder.is_dir() {
                create_user_only_dir(folder).or_else(|e| if folder.is_dir() { Ok(()) } else { Err(e) })?;
            }
        }
        Ok(())
    }

    fn write(&mut self, day: u64, mut line: Value, pictures: &[Picture]) -> io::Result<()> {
        let files: u64 = pictures.iter().map(|p| p.jpeg().len() as u64).sum();
        let length = line.to_string().len() as u64 + 1 + files;
        let full = |part: &Part| part.day != day || part.bytes + length > PART_BYTES;
        if self.current.as_ref().is_none_or(full) {
            self.current = None;
            self.make_folder()?;
            self.tidy(day, length.max(PART_BYTES));
            let next = self
                .parts()
                .iter()
                .filter(|((d, _), _)| *d == day)
                .map(|((_, part), _)| part + 1)
                .max();
            let number = next.unwrap_or(0);
            let path = self.folder.join(part_name(day, number));
            // opened again: on Windows the file just made is closed to all
            // others until it is let go, and this one is read while it is
            // written (`read_changes`, and the user who opens the log)
            drop(create_user_only(&path)?);
            let file = fs::OpenOptions::new().append(true).open(&path)?;
            self.current = Some(Part {
                day,
                number,
                file,
                bytes: 0,
                pictures: 0,
            });
        }
        if let Some(part) = &mut self.current {
            if !pictures.is_empty() {
                let mut names = Vec::new();
                for picture in pictures {
                    let name = picture_name(day, part.number, part.pictures);
                    part.pictures += 1;
                    let written = create_user_only(&self.folder.join(&name)).and_then(|mut file| file.write_all(picture.jpeg()));
                    names.push(match written {
                        Ok(()) => json!(name),
                        // the line is still written: it says one was sent
                        Err(e) => {
                            log::warn!("agent link: a picture sent could not be kept: {e}");
                            Value::Null
                        }
                    });
                }
                line["pictures"] = Value::Array(names);
            }
            let line = format!("{line}\n");
            part.file.write_all(line.as_bytes())?;
            part.bytes += line.len() as u64 + files;
        }
        Ok(())
    }

    fn write_daily(&self, daily: Daily) -> io::Result<()> {
        self.make_folder()?;
        let text = json!({ "day": daily.day, "actions": daily.actions, "lookups": daily.lookups });
        crate::atomic_file::write(&self.folder.join(DAILY), text.to_string().as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn at(unix: u64) -> Now {
        Now {
            instant: Instant::now(),
            unix,
        }
    }

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Temp {
            Temp(std::env::temp_dir().join(format!("aurora-agent-log-{}", uuid::Uuid::new_v4())))
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sent(unix: u64) -> Record {
        Record {
            unix,
            event: Event::Sent {
                tool: "a_tool".into(),
                body: json!({ "result": { "name": "one\ntwo" } }).to_string(),
                pictures: Vec::new(),
            },
        }
    }

    fn with_pictures(unix: u64, count: usize, bytes: usize) -> Record {
        let thumbnail = aurora_mcp::output::Thumbnail {
            width: 1,
            height: 1,
            rgba: vec![0; 4].into(),
        };
        let one = || Picture::new("front", (8, 8), vec![9; bytes], thumbnail.clone()).expect("fits");
        Record {
            unix,
            event: Event::Sent {
                tool: "a_tool".into(),
                body: "{}".into(),
                pictures: (0..count).map(|_| one()).collect(),
            },
        }
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .expect("the folder")
            .flatten()
            .map(|file| file.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_picture_is_a_file_the_line_names() {
        let temp = Temp::new();
        let (log, _) = AuditLog::open(temp.0.clone(), &Limits::default(), at(0));
        log.write(&with_pictures(1, 2, 10));
        log.write(&with_pictures(2, 1, 10));
        drop(log);
        assert_eq!(
            names(&temp.0),
            ["000000-000-000.jpg", "000000-000-001.jpg", "000000-000-002.jpg", "000000-000.jsonl"]
        );
        let text = fs::read_to_string(temp.0.join(part_name(0, 0))).expect("the log");
        let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).expect("JSON")).collect();
        assert_eq!(lines[0]["pictures"], json!(["000000-000-000.jpg", "000000-000-001.jpg"]));
        assert_eq!(lines[1]["pictures"], json!(["000000-000-002.jpg"]));
        assert_eq!(fs::read(temp.0.join("000000-000-002.jpg")).expect("the picture"), [9; 10]);
        // deleting the log deletes them, and nothing else of the folder
        fs::write(temp.0.join("other.jpg"), "x").expect("file");
        let (log, _) = AuditLog::open(temp.0.clone(), &Limits::default(), at(0));
        log.clear();
        drop(log);
        assert_eq!(names(&temp.0), ["other.jpg"]);
    }

    #[test]
    fn pictures_count_in_the_size_of_the_log() {
        let temp = Temp::new();
        let (log, _) = AuditLog::open(temp.0.clone(), &Limits::default(), at(0));
        // 3 MB each: a part of its own
        for n in 0..12 {
            log.write(&with_pictures(n, 5, 600 * 1024));
        }
        drop(log);
        let files = Files {
            folder: temp.0.clone(),
            current: None,
        };
        let parts = files.parts();
        let total: u64 = parts.iter().map(|(_, bytes)| bytes).sum();
        assert!((MAX_BYTES / 2..=MAX_BYTES).contains(&total), "{total}");
        assert_eq!(parts.last().map(|(part, _)| *part), Some((0, 11)), "the newest stay");
        assert!(parts.iter().all(|(_, bytes)| *bytes > 5 * 600 * 1024), "each whole");
        // and go whole, once old
        files.tidy(DAYS, PART_BYTES);
        assert!(names(&temp.0).is_empty());
    }

    #[test]
    fn a_record_is_one_line_with_what_was_sent_whole() {
        let temp = Temp::new();
        let (log, _) = AuditLog::open(temp.0.join("account"), &Limits::default(), at(86_400 * 100));
        log.write(&sent(86_400 * 100 + 5));
        log.write(&sent(86_400 * 101));
        drop(log);
        let first = fs::read_to_string(temp.0.join("account").join(part_name(100, 0))).expect("the log");
        assert_eq!(first.lines().count(), 1);
        let value: Value = serde_json::from_str(&first).expect("JSON");
        assert_eq!(value["body"]["result"]["name"], "one\ntwo");
        assert_eq!(value["unix"], 86_400 * 100 + 5);
        assert!(temp.0.join("account").join(part_name(101, 0)).is_file(), "a file for each day");
    }

    #[test]
    fn the_user_can_delete_it_and_it_goes_on() {
        let temp = Temp::new();
        let (mut log, _) = AuditLog::open(temp.0.clone(), &Limits::default(), at(0));
        log.write(&sent(1));
        log.keep_daily(Daily {
            day: 0,
            actions: 7,
            lookups: 0,
        });
        log.clear();
        log.write(&sent(2));
        drop(log);
        let text = fs::read_to_string(temp.0.join(part_name(0, 0))).expect("the log");
        assert!(text.contains("\"unix\":2") && !text.contains("\"unix\":1}"));
        // deleting the log gives no action back
        let (_log, daily) = AuditLog::open(temp.0.clone(), &Limits::default(), at(3));
        assert_eq!(daily.actions, 7);
    }

    fn change(login: u64, job: u64, unix: u64, things: usize) -> Change {
        let id = uuid::Uuid::from_u128(7);
        Change {
            login,
            job: aurora_mcp::job::JobId(job),
            tool: "a_tool".into(),
            of: "a_tool".into(),
            by: aurora_mcp::history::By::Approved,
            outcome: aurora_mcp::history::Outcome::Done,
            why: None,
            count: things,
            unix,
            parts: vec![aurora_mcp::history::Part {
                tool: "a_tool".into(),
                undoes: None,
                things: vec![json!({ "did": "moved", "id": id }); things],
            }],
        }
    }

    fn read(log: &AuditLog, since: u64) -> Earlier {
        let answer = log.changes_since(since).expect("a reader");
        answer.recv_timeout(std::time::Duration::from_secs(30)).expect("read")
    }

    #[test]
    fn the_changes_are_read_back_those_of_earlier_logins_too() {
        let temp = Temp::new();
        let day = 86_400;
        let (log, _) = AuditLog::open(temp.0.clone(), &Limits::default(), at(day));
        assert_eq!(read(&log, 0), Earlier::default(), "no log yet");
        log.write_change(&change(1, 1, day, 2));
        log.write(&sent(day + 1));
        log.write_change(&change(1, 2, day + 5, 1));
        drop(log);
        // a line that was cut, one of a later version, and an answer that
        // looks like a change
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(temp.0.join(part_name(1, 0)))
            .expect("the log");
        let line = change(1, 9, day + 6, 1).to_json().to_string();
        let sent = json!({ "event": "sent", "unix": day, "body": change(1, 8, day, 1).to_json() });
        writeln!(
            file,
            "{}\n{sent}\n{}",
            &line[..line.len() - 9],
            line.replace("asked_and_approved", "by_magic")
        )
        .expect("written");
        drop(file);
        // the next login, and what it wrote a moment ago
        let (log, _) = AuditLog::open(temp.0.clone(), &Limits::default(), at(2 * day));
        log.write_change(&change(2, 1, 2 * day, 1));
        let all = [change(2, 1, 2 * day, 1), change(1, 2, day + 5, 1), change(1, 1, day, 2)];
        assert_eq!(read(&log, 0).changes, all);
        assert_eq!(read(&log, day + 1).changes, all[..2], "from the second asked on");
        assert_eq!(read(&log, 2 * day).changes, all[..1]);
        assert!(!read(&log, 0).incomplete);
        // deleted, there is nothing to read, and it goes on
        log.clear();
        assert_eq!(read(&log, 0), Earlier::default());
        log.write_change(&change(2, 2, 2 * day, 1));
        assert_eq!(read(&log, 0).changes, [change(2, 2, 2 * day, 1)]);
    }

    #[test]
    fn the_changes_count_in_the_size_of_the_log() {
        let temp = Temp::new();
        let (log, _) = AuditLog::open(temp.0.clone(), &Limits::default(), at(0));
        // about 0.6 MB each
        for n in 0..50 {
            log.write_change(&change(1, n, n, 10_000));
        }
        let kept = read(&log, 0);
        drop(log);
        let files = Files {
            folder: temp.0.clone(),
            current: None,
        };
        let total: u64 = files.parts().iter().map(|(_, bytes)| bytes).sum();
        assert!((MAX_BYTES / 2..=MAX_BYTES).contains(&total), "{total}");
        // read back up to a size too, the newest first
        assert_eq!((kept.changes.len(), kept.incomplete), (5, true));
        assert_eq!(kept.changes[0].unix, 49);
    }

    #[test]
    fn old_files_and_too_many_bytes_go() {
        let mb = 1024 * 1024;
        assert_eq!(too_much(vec![((10, 0), 5), ((11, 0), 5)], 40, PART_BYTES), [(10, 0)]);
        let parts = (0..12).map(|n| ((50, n), 2 * mb)).collect();
        assert_eq!(
            too_much(parts, 50, PART_BYTES),
            [(50, 0), (50, 1), (50, 2)],
            "room for one more part"
        );
        assert!(too_much(Vec::new(), 50, PART_BYTES).is_empty());
        assert_eq!(part_of(&part_name(20_000, 12)), Some((20_000, 12)));
        assert_eq!(part_of(&picture_name(20_000, 12, 3)), Some((20_000, 12)));
        for other in ["daily.json", "x.jpg", "000001-000.jpg", "a-b-c.jpg"] {
            assert_eq!(part_of(other), None, "{other}");
        }
    }

    #[test]
    fn a_damaged_count_of_the_day_is_a_day_used_up() {
        let temp = Temp::new();
        fs::create_dir(&temp.0).expect("folder");
        let limits = Limits::default();
        let path = temp.0.join(DAILY);
        assert_eq!(read_daily(&path, &limits, at(0)), Daily::default());
        fs::write(&path, "{ \"day\": 0 }").expect("file");
        assert_eq!(read_daily(&path, &limits, at(0)).actions, limits.actions_per_day);
    }
}
