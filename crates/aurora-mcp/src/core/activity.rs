//! The core's tool `activity_log`: what the assistant's own changes did, so
//! that it can put things back itself where the one undo does not do.
//!
//! The changes of this login are in memory; those before it, in the files of
//! the log, which the viewer reads on a thread of its own: such a call waits
//! as one that needs the land does (`Parked`), and is answered under the
//! rules of the moment it leaves. It is no job: a job would keep the answer,
//! and give it later whatever the user has turned off, or deleted, since.

use super::{ApprovedCall, Core, Host, Job, Parked, Reply, builtin::Builtin};
use crate::history::{By, Change, Described, Earlier, MAX_THINGS, Outcome, Part, PutBack, count, did, job_id, page};
use crate::job::{JobId, State};
use crate::output::Output;
use crate::spec::ToolSpec;
use crate::{Now, Refusal};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

const MAX_MINUTES: u64 = crate::history::DAYS * 24 * 60;
const DEFAULT_MINUTES: u64 = 60;
/// The changes of one answer.
const MAX_CHANGES: usize = 50;
const DEFAULT_CHANGES: usize = 10;
/// The things shown with each of them: `job` gives them all.
const SHOWN_THINGS: usize = 10;
/// The things of one answer about one job.
const MAX_ROWS: usize = 200;
const DEFAULT_ROWS: usize = 50;
/// How long a call waits for the files.
const READ_WAIT: Duration = Duration::from_secs(10);
/// What is kept in memory of this login. What goes is still in the files.
const KEPT_CHANGES: usize = 500;
const KEPT_THINGS: usize = 20_000;

const NOT_THERE: Refusal = Refusal::Tool(
    "The log has no such change: that job is not over (see job_status), changed nothing by its nature, or is no longer in the log.",
);

pub(super) fn schema() -> Value {
    json!({ "type": "object", "properties": {
        "minutes": { "type": "integer", "minimum": 1, "maximum": MAX_MINUTES, "description": "Only the changes that ended in the last minutes given. Default: 60, or all that is kept when `job` is given." },
        "job": { "type": "string", "description": "One change, by its job id as this tool or the call gave it: then `offset` and `limit` go through the things it changed." },
        "offset": { "type": "integer", "minimum": 0 },
        "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ROWS, "description": "Changes in the answer, 50 at most; default: 10. With `job`, things of it, 200 at most; default: 50." },
    } })
}

/// What a tool changes, as `kind` names it.
#[derive(Debug, Clone, Copy)]
pub(super) struct ChangeKind {
    pub tool: ToolSpec,
    pub name: &'static str,
}

/// What a call asks, as it was understood.
#[derive(Debug, Clone, PartialEq)]
struct Query {
    kind: Option<&'static str>,
    /// Seconds since 1970, UTC.
    since: u64,
    /// A job, and its login when it is not this one.
    job: Option<(JobId, Option<u64>)>,
    offset: usize,
    limit: usize,
}

impl Query {
    fn read(arguments: &Value, kinds: &[ChangeKind], asked: Now) -> Result<Query, Refusal> {
        let given = |name: &str| arguments.get(name).filter(|value| !value.is_null());
        let whole = |name: &str, range: std::ops::RangeInclusive<u64>| match given(name) {
            None => Ok(None),
            Some(value) => value
                .as_u64()
                .filter(|n| range.contains(n))
                .map(Some)
                .ok_or(Refusal::BadArguments("A number is not a whole number in the range of the schema.")),
        };
        let kind = match given("kind") {
            None => None,
            Some(value) => {
                let known = kinds.iter().find(|kind| value.as_str() == Some(kind.name));
                Some(
                    known
                        .ok_or(Refusal::BadArguments("`kind` is not one of those of the schema."))?
                        .name,
                )
            }
        };
        let job = match given("job") {
            None => None,
            Some(value) => Some(value.as_str().and_then(read_reference).ok_or(Refusal::UnknownJob)?),
        };
        let minutes = whole("minutes", 1..=MAX_MINUTES)?.unwrap_or(if job.is_some() { MAX_MINUTES } else { DEFAULT_MINUTES });
        let limit = whole("limit", 1..=MAX_ROWS as u64)?.map(|limit| limit as usize);
        let limit = if job.is_some() {
            limit.unwrap_or(DEFAULT_ROWS)
        } else {
            limit.unwrap_or(DEFAULT_CHANGES).min(MAX_CHANGES)
        };
        Ok(Query {
            kind,
            since: asked.unix.saturating_sub(minutes * 60),
            job,
            offset: whole("offset", 0..=u64::from(u32::MAX))?.unwrap_or(0) as usize,
            limit,
        })
    }
}

/// A job of an earlier login has the login beside its number, as in
/// "j3@1766900000": the numbers start again at each one.
fn read_reference(text: &str) -> Option<(JobId, Option<u64>)> {
    match text.split_once('@') {
        None => Some((job_id(text)?, None)),
        Some((job, login)) => Some((job_id(job)?, Some(login.parse().ok()?))),
    }
}

/// What the files hold, for one call.
#[derive(Debug, Default)]
pub(super) enum Reading {
    #[default]
    NotAsked,
    Waits(Receiver<Earlier>),
    /// Nothing to read.
    Nothing,
}

/// The changes of this login, the newest last.
#[derive(Debug)]
pub(super) struct Changes {
    login: u64,
    kept: Vec<Change>,
    /// What ended until then may be in the files alone; None: nothing is.
    in_files: Option<u64>,
    /// Those the viewer has not written yet.
    unsaved: Vec<Change>,
}

impl Changes {
    pub fn new(now: Now) -> Changes {
        Changes {
            login: now.unix,
            kept: Vec::new(),
            in_files: Some(now.unix),
            unsaved: Vec::new(),
        }
    }

    fn keep(&mut self, change: Change) {
        self.unsaved.push(change.clone());
        self.kept.push(change);
        let mut things: usize = self.kept.iter().map(Change::weight).sum();
        while self.kept.len() > KEPT_CHANGES || (things > KEPT_THINGS && self.kept.len() > 1) {
            let gone = self.kept.remove(0);
            things -= gone.weight();
            self.in_files = Some(gone.unix);
        }
    }

    fn reference(&self, login: u64, job: JobId) -> String {
        if login == self.login {
            job.to_string()
        } else {
            format!("{job}@{login}")
        }
    }
}

/// An undo of a change: by which job, and what it left.
struct Undone<'a> {
    by: &'a Change,
    left: Option<u32>,
}

impl Core {
    /// The changes that ended since the last call, for the log.
    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes.unsaved)
    }

    /// The user deleted the log: nothing of it is told any more, not even
    /// to a call that waits for the files.
    pub fn forget_changes(&mut self) {
        self.changes.kept.clear();
        self.changes.unsaved.clear();
        self.changes.in_files = None;
        for parked in &mut self.parked {
            parked.reading = Reading::Nothing;
        }
    }

    /// The names of `kind`, each once.
    pub(super) fn change_kinds(&self) -> Vec<&'static str> {
        let mut names: Vec<&'static str> = Vec::new();
        for kind in &self.kinds {
            if !names.contains(&kind.name) {
                names.push(kind.name);
            }
        }
        names
    }

    /// A change is over, whatever became of it: what it did is kept.
    pub(super) fn keep_change(&mut self, host: &mut dyn Host, job: &mut Job, now: Now) {
        let Some(outcome) = Outcome::of(&job.state) else { return };
        let undo = job.ready.builtin == Some(Builtin::Undo);
        let things = host.changes(job.id);
        // the change an undo stopped on; one it did nothing for is as it was
        let target = job.undoes.last().copied().filter(|_| undo);
        let tool_of = |target| self.undos.iter().find(|step| step.job == target).map(|step| step.tool);
        if !things.is_empty() {
            job.parts.push(part(
                target.and_then(tool_of).unwrap_or(job.ready.spec.name),
                target.map(|job| PutBack { job, left: None }),
                things,
            ));
        }
        let by = match () {
            () if job.by_user => By::User,
            () if job.ready.unasked => By::Unasked,
            () if job.approved => By::Approved,
            () => By::Asked,
        };
        self.changes.keep(Change {
            login: self.changes.login,
            job: job.id,
            tool: job.ready.spec.name.to_owned(),
            of: job.of.to_owned(),
            by,
            outcome,
            why: match &job.state {
                State::Failed(why) => Some(why.code().to_owned()),
                _ => None,
            },
            count: job.count,
            unix: now.unix,
            parts: std::mem::take(&mut job.parts),
        });
    }

    /// Goes on with a call of `activity_log`. None: it waits for the files.
    pub(super) fn advance_activity(&mut self, host: &mut dyn Host, parked: &mut Parked, now: Now) -> Option<Reply> {
        let query = match Query::read(&parked.ready.call.arguments, &self.kinds, parked.since) {
            Ok(query) => query,
            Err(why) => return Some(Reply::Refused(why)),
        };
        if let Reading::NotAsked = parked.reading {
            let in_files = self.changes.in_files.is_some_and(|until| query.since <= until);
            let read = if in_files { host.earlier(query.since) } else { None };
            parked.reading = read.map_or(Reading::Nothing, Reading::Waits);
        }
        let missing = Earlier {
            incomplete: true,
            ..Earlier::default()
        };
        let earlier = match &parked.reading {
            Reading::Waits(files) => match files.try_recv() {
                Ok(earlier) => earlier,
                Err(TryRecvError::Empty) if now.instant.saturating_duration_since(parked.since.instant) < READ_WAIT => return None,
                // this login's are told all the same
                Err(_) => missing,
            },
            Reading::NotAsked | Reading::Nothing => Earlier::default(),
        };
        // time may have passed: the rules again, for what is told now
        let mut ready = parked.ready.clone();
        let answer = self
            .recheck(host, &mut ready)
            .and_then(|()| self.activity(host, &ready.call, &query, &earlier, now));
        Some(answer.map_or_else(Reply::Refused, Reply::Done))
    }

    fn activity(&self, host: &mut dyn Host, call: &ApprovedCall, query: &Query, earlier: &Earlier, now: Now) -> Result<Value, Refusal> {
        let session = self.session.as_ref().ok_or(Refusal::NoSession)?;
        let mine: HashSet<JobId> = self.changes.kept.iter().map(|change| change.job).collect();
        // (the files have those of this login too)
        let before = earlier.changes.iter();
        let before = before.filter(|change| change.login != self.changes.login || !mine.contains(&change.job));
        let mut all: Vec<&Change> = before.chain(&self.changes.kept).collect();
        all.sort_by_key(|change| (change.unix, change.login, change.job));
        let mut undone = HashMap::new();
        for by in &all {
            for PutBack { job, left } in by.parts.iter().filter_map(|part| part.undoes) {
                undone.insert((by.login, job), Undone { by, left });
            }
        }
        // a group of tools the user does not grant now is not told either
        let (mut not_granted, mut unreadable) = (0, 0);
        let kind_of = |tool: &str| self.kinds.iter().find(|kind| kind.tool.name == tool);
        let mut chosen: Vec<(&Change, &'static str)> = Vec::new();
        for change in all.into_iter().rev().filter(|change| change.unix >= query.since) {
            let wanted = |(job, login): (JobId, Option<u64>)| job == change.job && login.unwrap_or(self.changes.login) == change.login;
            if !query.job.is_none_or(wanted) {
                continue;
            }
            let tools = std::iter::once(&change.of).chain(change.parts.iter().map(|part| &part.tool));
            let kinds: Option<Vec<&ChangeKind>> = tools.map(|tool| kind_of(tool)).collect();
            let Some(kinds) = kinds else {
                unreadable += 1;
                continue;
            };
            if !query.kind.is_none_or(|name| kinds.iter().any(|kind| kind.name == name)) {
                continue;
            }
            if !kinds.iter().all(|kind| session.grants.has(kind.tool.scope)) {
                not_granted += 1;
                continue;
            }
            chosen.extend(kinds.first().map(|kind| (change, kind.name)));
        }
        let mut teller = Teller {
            resolver: host.resolver(),
            host,
            friends_and_places: call.friends_and_places(),
        };
        let mut result = json!({ "now_unix": now.unix });
        let (next, total) = if query.job.is_some() {
            let (change, kind) = chosen.first().copied().ok_or(NOT_THERE)?;
            let mut told = self.told(change, kind, undone.get(&(change.login, change.job)));
            teller.things(&mut told, change, query.offset, query.limit);
            result["change"] = Value::Object(told);
            (query.offset + query.limit, change.things())
        } else {
            let page = chosen.iter().skip(query.offset).take(query.limit);
            let rows = page.map(|(change, kind)| {
                let mut told = self.told(change, kind, undone.get(&(change.login, change.job)));
                teller.things(&mut told, change, 0, SHOWN_THINGS);
                Value::Object(told)
            });
            result["changes"] = rows.collect();
            result["total"] = json!(chosen.len());
            (query.offset + query.limit, chosen.len())
        };
        if next < total {
            result["next_offset"] = json!(next);
        }
        for (name, count) in [("not_granted_left_out", not_granted), ("not_readable_left_out", unreadable)] {
            if count > 0 {
                result[name] = json!(count);
            }
        }
        let mut body = json!({ "result": result });
        if earlier.incomplete {
            body["incomplete"] = json!(true);
        }
        Ok(body)
    }

    /// A change without its things: the viewer's own words, and numbers.
    fn told(&self, change: &Change, kind: &'static str, undone: Option<&Undone<'_>>) -> Map<String, Value> {
        let mut told = Map::new();
        let mut tell = |name: &str, value: Value| told.insert(name.to_owned(), value);
        tell("job", json!(self.changes.reference(change.login, change.job)));
        tell("tool", json!(change.tool));
        tell("kind", json!(kind));
        tell("started_by", json!(change.by.name()));
        tell("ended_unix", json!(change.unix));
        tell(
            "outcome",
            json!(match undone {
                Some(Undone { left: Some(0), .. }) => "undone",
                Some(_) => "partly_undone",
                None => change.outcome.name(),
            }),
        );
        if let Some(why) = &change.why {
            tell("reason", json!(why));
        }
        if let Some(undone) = undone {
            tell("undone_by", json!(self.changes.reference(undone.by.login, undone.by.job)));
            if let Some(left) = undone.left {
                tell("left_as_they_are", json!(left));
            }
        }
        let undoes: Vec<String> = change
            .parts
            .iter()
            .filter_map(|part| Some(self.changes.reference(change.login, part.undoes?.job)))
            .collect();
        if !undoes.is_empty() {
            tell("undoes", json!(undoes));
        }
        tell("asked_for", json!(change.count));
        let mut counts: BTreeMap<String, u64> = BTreeMap::new();
        for thing in change.parts.iter().flat_map(|part| &part.things) {
            if let Some(did) = did(thing) {
                *counts.entry(did).or_default() += count(thing) as u64;
            }
        }
        tell("did", json!(counts));
        told
    }
}

pub(super) fn part(tool: &'static str, undoes: Option<PutBack>, mut things: Vec<Value>) -> Part {
    things.truncate(MAX_THINGS);
    Part {
        tool: tool.to_owned(),
        undoes,
        things,
    }
}

/// Writes the things of a change, as they may be told now.
struct Teller<'a> {
    resolver: Box<dyn crate::output::Resolver>,
    host: &'a mut dyn Host,
    friends_and_places: bool,
}

impl Teller<'_> {
    fn things(&mut self, told: &mut Map<String, Value>, change: &Change, offset: usize, limit: usize) {
        let mut rows = Vec::new();
        let (mut friends, mut unknown, mut unreadable) = (0, 0, 0);
        let (mut skip, mut left) = (offset, limit);
        for part in &change.parts {
            let page = page(&part.things, skip, left);
            skip = skip.saturating_sub(part.things.iter().map(count).sum());
            left -= page.len();
            if page.is_empty() {
                continue;
            }
            for thing in self.host.describe(&part.tool, &page, self.friends_and_places) {
                match thing {
                    // (the texts of others are never in a change of the
                    // user's own things)
                    Described::Shown(output) => rows.push(Output::render(&output, &*self.resolver, false)),
                    Described::FriendOrPlace => friends += 1,
                    Described::KindUnknown => unknown += 1,
                    Described::Unreadable => unreadable += 1,
                }
            }
        }
        let total = change.things();
        told.insert("things".into(), Value::Array(rows));
        told.insert("things_total".into(), json!(total));
        if offset + limit < total {
            told.insert("more_things".into(), json!(true));
        }
        for (name, count) in [
            ("friends_and_places_left_out", friends),
            ("kind_unknown_left_out", unknown),
            ("not_readable_left_out", unreadable),
        ] {
            if count > 0 {
                told.insert(name.into(), json!(count));
            }
        }
    }
}
