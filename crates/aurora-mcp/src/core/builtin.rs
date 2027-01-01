//! The tools of the core itself: what the link allows now, the jobs, and
//! undo. They follow the same rules as the others.

use super::waiting::MAX_WAIT;
use super::{ApprovedCall, Core, Host, Reply};
use crate::approval::Proposal;
use crate::job::JobId;
use crate::policy::{AreaState, Attended};
use crate::spec::{Flag, Flags, Scope, ToolSpec};
use crate::{Now, Refusal};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Builtin {
    Status,
    JobStatus,
    JobCancel,
    Undo,
    Activity,
}

pub(super) const ALL: [Builtin; 5] = [
    Builtin::Status,
    Builtin::JobStatus,
    Builtin::JobCancel,
    Builtin::Undo,
    Builtin::Activity,
];

fn nothing() -> Value {
    json!({ "type": "object", "properties": {} })
}

fn one_job() -> Value {
    json!({
        "type": "object",
        "properties": { "job": { "type": "string", "description": "The job id a call answered with." } },
        "required": ["job"],
    })
}

/// The same, for a call that may wait for it.
fn followed_job() -> Value {
    let mut schema = one_job();
    schema["properties"]["wait_seconds"] = json!({
        "type": "number", "minimum": 0, "maximum": MAX_WAIT.as_secs(),
        "description": "Wait up to this long for the job to leave the state it is in, and answer as soon as it does. Default: 0, answer at once.",
    });
    schema
}

impl Builtin {
    pub fn spec(self) -> ToolSpec {
        let read = |name, description, schema| ToolSpec {
            name,
            description,
            schema,
            scope: Scope::LINK,
            flags: Flags::NONE,
            requires: &[],
            accepts: &[],
            each: None,
            folders: false,
            sets_in: None,
            unasked: false,
        };
        match self {
            Builtin::Status => read(
                "viewer_status",
                "Whether the viewer can be reached and this assistant is the one it listens to (`active`); then what the user allows \
in this session, what is left of the budgets, and whether a build area is ready. It asks the user nothing.",
                nothing,
            ),
            Builtin::JobStatus => read(
                "job_status",
                "Where a job stands, and its result once it is done. With `wait_seconds` it answers when the state changes, or at the \
end of the wait: better than calling again and again. It also follows the `job` of a request to connect, and never makes one. \
`queued` jobs wait for their turn, at `position`: they are worked out when it comes, and may fail then.",
                followed_job,
            ),
            Builtin::JobCancel => read(
                "job_cancel",
                "Cancels a job, or a request the user has not answered, shown or still queued.",
                one_job,
            ),
            Builtin::Activity => read(
                "activity_log",
                "What your own changes did, the newest first, so that you can put things back yourself where undo_last_batch does \
not do: each thing with where it was before (`from`) and where it went (`to`). It lists only the changes made through this link, \
those of earlier connections included, and the undoing of them; never what the user did in the viewer, nor what you read. Names \
are those of now. For tags, a row is one thing and one `tag`. `did` counts what became of the things; `sent_not_seen` was sent and never seen done. \
`kind_unknown_left_out` counts things that are not loaded or gone and may be calling cards or landmarks, which the user does not \
share. The first 10 things of \
each change are shown: when `more_things` is there, call again with its `job` to page through all of them. Read further with \
`offset`, from `next_offset`. It changes nothing: move, wear or tag things with the other tools.",
                super::activity::schema,
            ),
            Builtin::Undo => ToolSpec {
                flags: Flags::of(&[Flag::ChangesLocal, Flag::ReachesGrid]),
                ..read(
                    "undo_last_batch",
                    "Asks the user to undo your last change of this session that is not undone yet: what is still where that change left \
it goes back. Call it again for the change before; the last 8 that the user approved can be undone, and small changes made \
without asking are undone together. A change of tags is passed over while the tags were changed since, by the user for one: \
activity_log tells what it did. The result says what was `undone`, and how many times it can still be called (`undos_left`). \
It is refused while a change runs or waits.",
                    nothing,
                )
            },
        }
    }
}

pub(super) fn undo_proposal(things: u32) -> Proposal {
    Proposal {
        action: "undo",
        count: things as usize,
        grid_actions: things,
        ..Proposal::default()
    }
}

impl Core {
    pub(super) fn run_builtin(&mut self, host: &mut dyn Host, builtin: Builtin, call: &ApprovedCall, now: Now) -> Result<Reply, Refusal> {
        match builtin {
            Builtin::Status => Ok(Reply::Done(self.status(host, now))),
            // it may wait for the job (`Core::follow`)
            Builtin::JobStatus => Err(Refusal::UnknownTool),
            Builtin::JobCancel => {
                let id = self.own_job(call)?;
                let cancelled = self.cancel_job(host, id, now);
                Ok(Reply::Done(json!({ "job": id.to_string(), "cancelled": cancelled })))
            }
            // a change: it goes through its approval (`Core::propose`)
            Builtin::Undo => Err(Refusal::NothingToUndo),
            // it may wait for the files (`Core::advance_activity`)
            Builtin::Activity => Err(Refusal::UnknownTool),
        }
    }

    pub(super) fn own_job(&self, call: &ApprovedCall) -> Result<JobId, Refusal> {
        let given = call.arguments()["job"].as_str().ok_or(Refusal::UnknownJob)?;
        let own = |job: &&super::Job| job.id.to_string() == given;
        // the user's own undo is not the assistant's to follow or cancel
        self.jobs
            .iter()
            .filter(|job| !job.by_user)
            .find(own)
            .map(|job| job.id)
            .ok_or(Refusal::UnknownJob)
    }

    fn status(&mut self, host: &mut dyn Host, now: Now) -> Value {
        let facts = host.facts();
        let actions_left = self.grid.left(now);
        let paused = self.grid.paused();
        let unasked = self.small_changes_left();
        let Some(session) = &self.session else { return Value::Null };
        let grants = &session.grants;
        Core::active(json!({
            "allowed": {
                "world_read": grants.world_read(),
                "texts_of_others": grants.texts_of_others(),
                "friends_and_places": grants.friends_and_places(),
                "small_changes_without_asking": grants.small_changes(),
                "scopes": self.tools.iter().map(|(spec, _)| spec.scope).fold(Vec::new(), |mut seen, scope| {
                    if grants.has(scope) && !seen.contains(&scope.0) {
                        seen.push(scope.0);
                    }
                    seen
                }),
            },
            "user_present": facts.attended == Attended::Present,
            "build_area": match facts.area {
                AreaState::None => json!({ "state": "none" }),
                AreaState::Invalid => json!({ "state": "invalid" }),
                AreaState::Valid(area) => {
                    let (low, high) = area.corners();
                    json!({ "state": "valid", "from": low, "to": high })
                }
            },
            "small_changes_left": if grants.small_changes() { unasked } else { 0 },
            "world_actions_left_today": actions_left,
            "grid_paused": paused,
            "objects_left": facts.room.map(|room| room.left()),
            "result_sets": session.sets.len(),
        }))
    }
}
