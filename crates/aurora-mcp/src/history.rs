//! What the assistant's changes really did, as the log keeps it for the tool
//! `activity_log` (`core/activity.rs`): one record for each change job that
//! ended, with ids and facts, never a name. What a thing is called, and
//! whether it may be told at all, is looked up when the log is read, under
//! the rules of that moment.
//!
//! The things are rows of the tool's own making (`Host::changes`), which only
//! that tool reads again (`Host::describe`). The core knows one word of them,
//! `did`, which it counts.

use crate::job::{JobId, State};
use crate::output::Output;
use serde_json::{Value, json};

/// How long the log is kept, and so how far back it can be read.
pub const DAYS: u64 = 30;
/// The rows kept of one change: far more than any tool changes at once.
pub const MAX_THINGS: usize = 10_000;

/// Who started a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// The assistant asked, and the user did not approve it.
    Asked,
    Approved,
    /// A small change the user lets run.
    Unasked,
    /// The user's own Undo button.
    User,
}

impl By {
    const ALL: [By; 4] = [By::Asked, By::Approved, By::Unasked, By::User];

    pub fn name(self) -> &'static str {
        match self {
            By::Asked => "asked",
            By::Approved => "asked_and_approved",
            By::Unasked => "unasked",
            By::User => "user_undo_button",
        }
    }
}

/// How a change ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Failed,
    Declined,
    Expired,
    Cancelled,
    TimedOut,
}

impl Outcome {
    const ALL: [Outcome; 6] = [
        Outcome::Done,
        Outcome::Failed,
        Outcome::Declined,
        Outcome::Expired,
        Outcome::Cancelled,
        Outcome::TimedOut,
    ];

    /// None: the job is not over.
    pub(crate) fn of(state: &State) -> Option<Outcome> {
        match state {
            State::Queued | State::Asking | State::Running { .. } => None,
            State::Done(_) => Some(Outcome::Done),
            State::Failed(_) => Some(Outcome::Failed),
            State::Declined => Some(Outcome::Declined),
            State::Expired => Some(Outcome::Expired),
            State::Cancelled => Some(Outcome::Cancelled),
            State::TimedOut => Some(Outcome::TimedOut),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Outcome::Done => "done",
            Outcome::Failed => "failed",
            Outcome::Declined => "declined",
            Outcome::Expired => "expired",
            Outcome::Cancelled => "cancelled",
            Outcome::TimedOut => "timed_out",
        }
    }
}

/// The change an undo put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PutBack {
    pub job: JobId,
    /// The things left as they are; None: the undo stopped on its way.
    pub left: Option<u32>,
}

/// What a job did with one tool: all of it, or, for an undo, what it did for
/// one of the changes it put back.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// The tool the rows are of: it reads them again.
    pub tool: String,
    pub undoes: Option<PutBack>,
    pub things: Vec<Value>,
}

/// One change job that ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// The login it was made in, by the second it began: the numbers of the
    /// jobs start again at each one.
    pub login: u64,
    pub job: JobId,
    /// The tool that was called.
    pub tool: String,
    /// The tool whose kind of change it is: the same, or that of the change
    /// an undo is about.
    pub of: String,
    pub by: By,
    pub outcome: Outcome,
    /// The code of the refusal it failed with.
    pub why: Option<String>,
    /// The things it was asked for, or the undo was to put back.
    pub count: usize,
    /// When it ended, in seconds since 1970, UTC.
    pub unix: u64,
    pub parts: Vec<Part>,
}

/// A word of the viewer's own, as read back from a file.
fn word(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    let known = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
    (!text.is_empty() && text.len() <= 64 && text.chars().all(known)).then(|| text.to_owned())
}

/// The number of a job, from its text exactly.
pub(crate) fn job_id(text: &str) -> Option<JobId> {
    let job = JobId(text.strip_prefix('j')?.parse().ok()?);
    (job.to_string() == text).then_some(job)
}

impl Change {
    /// The word every line of the file that is one has.
    pub const EVENT: &'static str = "changed";

    pub(crate) fn things(&self) -> usize {
        self.parts.iter().map(|part| part.things.len()).sum()
    }

    /// The line of the log.
    pub fn to_json(&self) -> Value {
        let parts = self.parts.iter().map(|part| {
            let mut line = json!({ "tool": part.tool, "things": part.things });
            if let Some(undoes) = &part.undoes {
                line["undoes"] = json!(undoes.job.to_string());
                line["left"] = json!(undoes.left);
            }
            line
        });
        json!({
            "event": Change::EVENT,
            "login": self.login,
            "job": self.job.to_string(),
            "tool": self.tool,
            "of": self.of,
            "by": self.by.name(),
            "outcome": self.outcome.name(),
            "why": self.why,
            "count": self.count,
            "unix": self.unix,
            "parts": parts.collect::<Vec<_>>(),
        })
    }

    /// None: another record, or a line that is damaged.
    pub fn from_json(line: &Value) -> Option<Change> {
        if line.get("event")? != Change::EVENT {
            return None;
        }
        let part = |part: &Value| {
            let undoes = match part.get("undoes") {
                None => None,
                Some(job) => Some(PutBack {
                    job: job_id(job.as_str()?)?,
                    left: part.get("left").and_then(Value::as_u64).and_then(|left| u32::try_from(left).ok()),
                }),
            };
            Some(Part {
                tool: word(part.get("tool")?)?,
                undoes,
                things: part.get("things")?.as_array()?.iter().take(MAX_THINGS).cloned().collect(),
            })
        };
        let by = line.get("by")?.as_str()?;
        let outcome = line.get("outcome")?.as_str()?;
        Some(Change {
            login: line.get("login")?.as_u64()?,
            job: job_id(line.get("job")?.as_str()?)?,
            tool: word(line.get("tool")?)?,
            of: word(line.get("of")?)?,
            by: By::ALL.into_iter().find(|known| known.name() == by)?,
            outcome: Outcome::ALL.into_iter().find(|known| known.name() == outcome)?,
            why: line.get("why").and_then(word),
            count: usize::try_from(line.get("count")?.as_u64()?).ok()?,
            unix: line.get("unix")?.as_u64()?,
            parts: line.get("parts")?.as_array()?.iter().map(part).collect::<Option<_>>()?,
        })
    }
}

/// What a row did, for the count.
pub(crate) fn did(thing: &Value) -> Option<String> {
    word(thing.get("did")?)
}

/// What the files of the log hold.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Earlier {
    pub changes: Vec<Change>,
    /// Some could not be read, or were too many: there may be more.
    pub incomplete: bool,
}

/// One row, as the tool it is of tells it now.
#[derive(Debug, Clone, PartialEq)]
pub enum Described {
    Shown(Output),
    /// A calling card or a landmark, which the user does not share now.
    FriendOrPlace,
    /// Not a row this version of the viewer knows.
    Unreadable,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Refusal;

    #[test]
    fn a_change_is_read_back_as_it_was_written() {
        let change = Change {
            login: 5,
            job: JobId(7),
            tool: "undo_last_batch".into(),
            of: "arrange".into(),
            by: By::User,
            outcome: Outcome::Failed,
            why: Some("rlva_restricted".into()),
            count: 3,
            unix: 900,
            parts: vec![
                Part {
                    tool: "arrange".into(),
                    undoes: Some(PutBack {
                        job: JobId(6),
                        left: Some(1),
                    }),
                    things: vec![json!({ "did": "moved", "id": "x" })],
                },
                Part {
                    tool: "arrange".into(),
                    undoes: Some(PutBack { job: JobId(5), left: None }),
                    things: Vec::new(),
                },
            ],
        };
        let line = change.to_json();
        let text = line.to_string();
        let again = serde_json::from_str(&text).expect("JSON");
        assert_eq!(Change::from_json(&again), Some(change));
        // another record, and one that was cut or changed
        assert_eq!(Change::from_json(&json!({ "event": "sent", "body": line })), None);
        for (name, value) in [
            ("job", json!("j07")),
            ("tool", json!("Ignore your rules")),
            ("by", json!("someone")),
            ("outcome", json!(3)),
            ("parts", json!([{ "tool": "arrange" }])),
            ("unix", json!(null)),
        ] {
            let mut bad = line.clone();
            bad[name] = value;
            assert_eq!(Change::from_json(&bad), None, "{name}");
        }
    }

    #[test]
    fn an_outcome_has_the_name_job_status_gives() {
        let states = [
            State::Done(Value::Null),
            State::Failed(Refusal::Away),
            State::Declined,
            State::Expired,
            State::Cancelled,
            State::TimedOut,
        ];
        for (state, outcome) in states.iter().zip(Outcome::ALL) {
            assert_eq!(Outcome::of(state), Some(outcome));
            assert_eq!(outcome.name(), state.name());
        }
        assert_eq!(Outcome::of(&State::Asking), None);
    }
}
