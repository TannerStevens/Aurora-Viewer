//! Agent Link's log, on this PC only: everything an assistant asked, all
//! that was sent to it, every answer of the user (`aurora_mcp::audit`). One
//! folder for each account, readable by the user only, one JSON line for
//! each record. It is kept 30 days and 20 MB, and the user can delete it.
//!
//! Beside it, what was used of the limits of the day: connecting again, or
//! starting the viewer again, gives nothing back.
//!
//! Written by a thread of its own: an answer can be large, and the disk slow.

use aurora_json_rpc::private_files::{create_user_only, create_user_only_dir};
use aurora_mcp::Now;
use aurora_mcp::audit::{Answer, End, Event, Record};
use aurora_mcp::budget::{Daily, Limits};
use serde_json::{Value, json};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;

const DAYS: u64 = 30;
const MAX_BYTES: u64 = 20 * 1024 * 1024;
/// A new file after this: the oldest ones go whole.
const PART_BYTES: u64 = 2 * 1024 * 1024;
const DAILY: &str = "daily.json";

enum Order {
    Write { day: u64, line: String },
    Daily(Daily),
    Clear,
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
            line: line(record).to_string(),
        });
    }

    pub fn keep_daily(&mut self, daily: Daily) {
        if daily != self.daily {
            self.daily = daily;
            self.order(Order::Daily(daily));
        }
    }

    /// Deletes every record. What was used of the day stays.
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

/// A record as the file has it.
fn line(record: &Record) -> Value {
    // a body is JSON already: kept readable, not quoted inside a text
    let tree = |text: &str| serde_json::from_str::<Value>(text).unwrap_or_else(|_| json!(text));
    let mut line = match &record.event {
        Event::Connected { client } => json!({ "event": "connected", "client": client }),
        Event::Accepted => json!({ "event": "accepted" }),
        Event::Choice { name, on } => json!({ "event": "choice", "name": name, "on": on }),
        Event::Called { tool, arguments } => json!({ "event": "called", "tool": tool, "arguments": tree(arguments) }),
        Event::Sent { tool, body } => json!({ "event": "sent", "tool": tool, "body": tree(body) }),
        Event::Refused { tool, why } => json!({ "event": "refused", "tool": tool, "why": why.code() }),
        Event::Asked { job, tool, count } => json!({ "event": "asked", "job": job.to_string(), "tool": tool, "count": count }),
        Event::Unasked { job, tool, count } => json!({ "event": "unasked", "job": job.to_string(), "tool": tool, "count": count }),
        Event::Answered { job, answer } => {
            let answer = match answer {
                Answer::Approved => "approved",
                Answer::Declined => "declined",
                Answer::Expired => "expired",
            };
            json!({ "event": "answered", "job": job.to_string(), "answer": answer })
        }
        Event::JobEnded { job, state } => json!({ "event": "job_ended", "job": job.to_string(), "state": state }),
        Event::Undone { job, left } => json!({ "event": "undone", "job": job.to_string(), "left": left }),
        Event::Ended(why) => {
            let why = match why {
                End::Disconnected => "disconnected",
                End::Stopped => "stopped",
                End::Refused => "refused",
                End::Off => "off",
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
    file: fs::File,
    bytes: u64,
}

fn part_name(day: u64, part: u32) -> String {
    format!("{day:06}-{part:03}.jsonl")
}

/// The day and the number of a file of the log; None for another file.
fn part_of(name: &str) -> Option<(u64, u32)> {
    let (day, part) = name.strip_suffix(".jsonl")?.split_once('-')?;
    Some((day.parse().ok()?, part.parse().ok()?))
}

/// Which files go, the oldest first: those past their days, then as many as
/// it takes to leave room for one more part.
fn too_much(mut parts: Vec<((u64, u32), u64)>, today: u64) -> Vec<(u64, u32)> {
    parts.sort_unstable();
    let mut total: u64 = parts.iter().map(|(_, bytes)| bytes).sum();
    let mut gone = Vec::new();
    for (part, bytes) in parts {
        if part.0 + DAYS <= today || total + PART_BYTES > MAX_BYTES {
            total -= bytes;
            gone.push(part);
        }
    }
    gone
}

impl Files {
    fn run(mut self, todo: &mpsc::Receiver<Order>, today: u64) {
        self.tidy(today);
        while let Ok(order) = todo.recv() {
            let done = match order {
                Order::Write { day, line } => self.write(day, &line),
                Order::Daily(daily) => self.write_daily(daily),
                Order::Clear => {
                    self.current = None;
                    self.parts().into_iter().try_for_each(|(part, _)| self.remove(part))
                }
            };
            if let Err(e) = done {
                log::warn!("agent link: the log could not be written: {e}");
            }
        }
    }

    fn parts(&self) -> Vec<((u64, u32), u64)> {
        let Ok(files) = fs::read_dir(&self.folder) else { return Vec::new() };
        files
            .flatten()
            .filter_map(|file| Some((part_of(file.file_name().to_str()?)?, file.metadata().ok()?.len())))
            .collect()
    }

    fn remove(&self, (day, part): (u64, u32)) -> io::Result<()> {
        fs::remove_file(self.folder.join(part_name(day, part)))
    }

    fn tidy(&self, today: u64) {
        for part in too_much(self.parts(), today) {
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

    fn write(&mut self, day: u64, line: &str) -> io::Result<()> {
        let length = line.len() as u64 + 1;
        let full = |part: &Part| part.day != day || part.bytes + length > PART_BYTES;
        if self.current.as_ref().is_none_or(full) {
            self.current = None;
            self.make_folder()?;
            self.tidy(day);
            let next = self
                .parts()
                .iter()
                .filter(|((d, _), _)| *d == day)
                .map(|((_, part), _)| part + 1)
                .max();
            let file = create_user_only(&self.folder.join(part_name(day, next.unwrap_or(0))))?;
            self.current = Some(Part { day, file, bytes: 0 });
        }
        if let Some(part) = &mut self.current {
            part.file.write_all(format!("{line}\n").as_bytes())?;
            part.bytes += length;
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
            },
        }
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

    #[test]
    fn old_files_and_too_many_bytes_go() {
        let mb = 1024 * 1024;
        assert_eq!(too_much(vec![((10, 0), 5), ((11, 0), 5)], 40), [(10, 0)]);
        let parts = (0..12).map(|n| ((50, n), 2 * mb)).collect();
        assert_eq!(too_much(parts, 50), [(50, 0), (50, 1), (50, 2)], "room for one more part");
        assert!(too_much(Vec::new(), 50).is_empty());
        assert_eq!(part_of(&part_name(20_000, 12)), Some((20_000, 12)));
        assert_eq!(part_of("daily.json"), None);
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
