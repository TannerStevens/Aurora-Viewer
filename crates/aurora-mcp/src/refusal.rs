//! Why a call was refused: one closed list, with a stable code for the
//! client and a sentence for the model that reads it. These texts go to the
//! assistant, not to the interface: the viewer translates by variant when it
//! shows one to the user.

use crate::job::{JobId, MAX_QUEUED};
use crate::result_set::MAX_SETS;
use serde_json::{Map, Value, json};

/// The result set a call named, which is not there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingSet {
    /// It was dropped for newer ones.
    Gone(u64),
    /// No search of this session gave that number.
    NeverMade(u64),
    /// Not the handle of a set.
    NoHandle,
}

/// Why a call, a job or a registration did not go through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// No session, or the user has ended it.
    NoSession,
    /// One assistant at a time: another one has the session, or is asked
    /// about.
    SessionBusy,
    /// The user picked another assistant.
    UserSwitched,
    UserDisconnected,
    /// The user refused the connection.
    ConnectionRefused,
    /// The user did not answer the request to connect in time.
    ConnectionExpired,
    UnknownTool,
    /// What is wrong with the arguments; never quotes them.
    BadArguments(&'static str),
    /// The same of one node of a query, by its number: the outermost is 1, the
    /// others follow in the order they are written.
    BadNode(u16, &'static str),
    RateLimited,
    /// Pictures were asked for a moment ago.
    LooksTooSoon,
    /// An RLVa restriction is held: the link refuses every tool.
    RlvaHeld,
    RunsScripts,
    CostsMoney,
    ScopeNotGranted,
    WorldReadOff,
    /// Nobody has used the computer for a while, or it cannot be told.
    Away,
    NotInWorld,
    NoBuildArea,
    /// The build area is somewhere else, or no longer valid.
    BuildAreaInvalid,
    OutsideBuildArea,
    NoBuildRight,
    /// Some of the land could not be looked up in time.
    LandUnresolved,
    UnknownSet(MissingSet),
    WrongKind,
    TooManyIds,
    DailyBudget,
    /// The simulator refused something: grid actions wait.
    GridPaused,
    TooManyObjects,
    /// A plan others would see, without a preview to approve.
    NoPreview,
    /// A local change that came back without its undo.
    NoUndo,
    /// As many requests as may wait do: the first of them, which the user is
    /// asked about or which runs.
    ApprovalPending(JobId),
    TooManyJobs,
    /// Nothing is undone while a change runs or waits: the first of them,
    /// when it is the assistant's to follow.
    ChangeRunning(Option<JobId>),
    UnknownJob,
    NothingToUndo,
    /// Only by going over what someone else changed since.
    ChangedSince,
    /// The change would change nothing.
    NothingToChange,
    /// The user took back the choice a change ran under.
    ChoiceTakenBack,
    /// A reason of the tool's own.
    Tool(&'static str),
}

impl Refusal {
    /// A name that does not change, for the client.
    pub fn code(self) -> &'static str {
        match self {
            Refusal::NoSession => "no_session",
            Refusal::SessionBusy => "session_busy",
            Refusal::UserSwitched => "user_switched",
            Refusal::UserDisconnected => "user_disconnected",
            Refusal::ConnectionRefused => "connection_refused",
            Refusal::ConnectionExpired => "connection_expired",
            Refusal::UnknownTool => "unknown_tool",
            Refusal::BadArguments(_) | Refusal::BadNode(..) => "bad_arguments",
            Refusal::RateLimited => "rate_limited",
            Refusal::LooksTooSoon => "pictures_too_soon",
            Refusal::RlvaHeld => "rlva_restricted",
            Refusal::RunsScripts => "runs_scripts",
            Refusal::CostsMoney => "costs_money",
            Refusal::ScopeNotGranted => "scope_not_granted",
            Refusal::WorldReadOff => "world_read_off",
            Refusal::Away => "user_away",
            Refusal::NotInWorld => "not_in_world",
            Refusal::NoBuildArea => "no_build_area",
            Refusal::BuildAreaInvalid => "build_area_invalid",
            Refusal::OutsideBuildArea => "outside_build_area",
            Refusal::NoBuildRight => "no_build_right",
            Refusal::LandUnresolved => "land_unresolved",
            Refusal::UnknownSet(_) => "unknown_set",
            Refusal::WrongKind => "wrong_kind",
            Refusal::TooManyIds => "too_many_ids",
            Refusal::DailyBudget => "daily_budget",
            Refusal::GridPaused => "grid_paused",
            Refusal::TooManyObjects => "too_many_objects",
            Refusal::NoPreview => "no_preview",
            Refusal::NoUndo => "no_undo",
            Refusal::ApprovalPending(_) => "approval_pending",
            Refusal::TooManyJobs => "too_many_jobs",
            Refusal::ChangeRunning(_) => "change_running",
            Refusal::UnknownJob => "unknown_job",
            Refusal::NothingToUndo => "nothing_to_undo",
            Refusal::ChangedSince => "changed_since",
            Refusal::NothingToChange => "nothing_to_change",
            Refusal::ChoiceTakenBack => "choice_taken_back",
            Refusal::Tool(_) => "tool_refused",
        }
    }

    /// A sentence for the assistant.
    pub fn message(self) -> &'static str {
        match self {
            Refusal::NoSession => "No session is open.",
            Refusal::SessionBusy => {
                "The viewer listens to another assistant. To use this one instead, the user has to pick it in the viewer's \
AI assistant window (Advanced, AI assistant). Ask them, then call again."
            }
            Refusal::UserSwitched => {
                "The user switched to another assistant. Do not call again unless they ask: \
they can pick this one again in the viewer's AI assistant window (Advanced, AI assistant)."
            }
            Refusal::UserDisconnected => "The user disconnected this assistant. Do not call again unless they ask.",
            Refusal::ConnectionRefused => "The user refused the connection. Do not call again unless they ask.",
            Refusal::ConnectionExpired => {
                "The user did not answer the request to connect, so it is declined. Ask them whether they want it, then call again."
            }
            Refusal::UnknownTool => {
                "The viewer has no tool of that name. If the viewer was updated since this assistant started, \
the user has to restart the assistant."
            }
            Refusal::BadArguments(what) | Refusal::BadNode(_, what) | Refusal::Tool(what) => what,
            Refusal::RateLimited => "Too many requests: wait a moment.",
            Refusal::LooksTooSoon => "Pictures can be asked for once every 10 seconds: ask for all the angles you need in one call.",
            Refusal::RlvaHeld => "The user is under an RLVa restriction: no tool runs while it holds.",
            Refusal::RunsScripts => "No tool that writes, compiles, resets or starts scripts is allowed.",
            Refusal::CostsMoney => "Nothing that costs money is allowed.",
            Refusal::ScopeNotGranted => "The user has not granted this group of tools.",
            Refusal::WorldReadOff => "The user has not turned on reading the world for this session.",
            Refusal::Away => {
                "The user is away from the computer, or the viewer cannot tell: nothing is changed, and no picture taken, without them."
            }
            Refusal::NotInWorld => "The user is not in the world.",
            Refusal::NoBuildArea => "The user has not drawn a build area.",
            Refusal::BuildAreaInvalid => "The build area is not valid at the moment.",
            Refusal::OutsideBuildArea => "That is outside the build area.",
            Refusal::NoBuildRight => "The user may not build there.",
            Refusal::LandUnresolved => "The land there could not be looked up in time: try again.",
            Refusal::UnknownSet(MissingSet::Gone(_)) => "That result set made room for newer ones: only the latest are kept. Search again.",
            Refusal::UnknownSet(MissingSet::NeverMade(_)) => {
                "No search of this session made that result set: sets do not outlive their session. Search again."
            }
            Refusal::UnknownSet(MissingSet::NoHandle) => "That is not a result set: give the `id` a search answered with.",
            Refusal::WrongKind => "This tool does not take that kind of thing.",
            Refusal::TooManyIds => "Too many ids at once.",
            Refusal::DailyBudget => "The budget of the day is spent.",
            Refusal::GridPaused => "The region refused an action: the queue is paused.",
            Refusal::TooManyObjects => "That would be more objects than allowed here.",
            Refusal::NoPreview => "The plan has no preview the user could approve.",
            Refusal::NoUndo => "The change came back without a way to undo it.",
            Refusal::ApprovalPending(_) => "As many requests as may wait do so already. Wait for `job` with job_status, then call again.",
            Refusal::TooManyJobs => "Too many jobs are running.",
            Refusal::ChangeRunning(_) => {
                "A change is running, or waits for the user: nothing can be undone before it ends. `job`, when it is given, is \
yours to follow with job_status or to cancel with job_cancel; without it, the user is undoing something: try again in a moment."
            }
            Refusal::UnknownJob => "There is no job of that id.",
            Refusal::NothingToUndo => "There is nothing to undo.",
            Refusal::ChangedSince => {
                "Something else changed the same things after the changes of yours that are left: they can no longer be undone here. \
activity_log tells what it did, so that you can put it back with the other tools."
            }
            Refusal::NothingToChange => "That would change nothing: everything is there already, or may not be changed.",
            Refusal::ChoiceTakenBack => "The user no longer lets small changes run without asking: the work stopped.",
        }
    }

    /// What the refusal is about, in fields beside the code: numbers and
    /// handles of the viewer's own, never a word of the client.
    pub fn detail(self) -> Map<String, Value> {
        let detail = match self {
            Refusal::UnknownSet(missing) => {
                let mut detail = json!({ "sets_kept_at_most": MAX_SETS });
                match missing {
                    MissingSet::Gone(set) => {
                        detail["set"] = json!(format!("s{set}"));
                        detail["was"] = json!("dropped");
                    }
                    MissingSet::NeverMade(set) => {
                        detail["set"] = json!(format!("s{set}"));
                        detail["was"] = json!("never_made");
                    }
                    MissingSet::NoHandle => {}
                }
                detail
            }
            Refusal::BadNode(node, _) => json!({ "node": node }),
            Refusal::ApprovalPending(job) => json!({ "job": job.to_string(), "may_wait": MAX_QUEUED }),
            Refusal::ChangeRunning(Some(job)) => json!({ "job": job.to_string() }),
            _ => return Map::new(),
        };
        match detail {
            Value::Object(detail) => detail,
            _ => Map::new(),
        }
    }

    /// Writes the refusal into an object: its code under `name`, the
    /// sentence, and the detail.
    pub(crate) fn write(self, name: &str, body: &mut Value) {
        for (field, value) in self.detail() {
            body[field] = value;
        }
        body[name] = json!(self.code());
        body["message"] = json!(self.message());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_says_what_it_is_about() {
        let told = |why: Refusal| {
            let mut body = json!({});
            why.write("refused", &mut body);
            body
        };
        let gone = told(Refusal::UnknownSet(MissingSet::Gone(3)));
        assert_eq!(gone["refused"], "unknown_set");
        assert_eq!((&gone["set"], &gone["was"]), (&json!("s3"), &json!("dropped")));
        assert_eq!(gone["sets_kept_at_most"], MAX_SETS);
        let never = told(Refusal::UnknownSet(MissingSet::NeverMade(9)));
        assert_eq!((&never["set"], &never["was"]), (&json!("s9"), &json!("never_made")));
        assert!(told(Refusal::UnknownSet(MissingSet::NoHandle)).get("set").is_none());
        let full = told(Refusal::ApprovalPending(JobId(4)));
        assert_eq!((&full["job"], &full["may_wait"]), (&json!("j4"), &json!(MAX_QUEUED)));
        assert_eq!(told(Refusal::ChangeRunning(Some(JobId(2))))["job"], "j2");
        let node = told(Refusal::BadNode(7, "An empty group."));
        assert_eq!((&node["refused"], &node["node"]), (&json!("bad_arguments"), &json!(7)));
        assert_eq!(told(Refusal::Away).as_object().map(Map::len), Some(2), "the code and the sentence");
    }
}
