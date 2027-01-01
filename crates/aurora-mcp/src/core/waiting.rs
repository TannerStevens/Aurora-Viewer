//! `job_status` with a wait: the call is held until the job leaves the state
//! it is in, or until its time is over, and a poll gives the answer. The
//! request to connect can be followed the same way: it has the id of a job,
//! and is told before there is a session.

use super::callers::{ConnectionId, Gate};
use super::{Core, Host, Ready, Reply, RequestId};
use crate::job::JobId;
use crate::{Now, Refusal};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// The longest a call waits: under the minute most clients give a call.
pub const MAX_WAIT: Duration = Duration::from_secs(50);
/// The calls held at once; one more is answered at once.
const MAX_HELD: usize = 8;

/// What a held call follows.
enum Follows {
    /// A job of the session, with the call that asks.
    Job(JobId, Box<Ready>),
    /// The request to connect of this session.
    Connection(u64),
}

pub(super) struct Held {
    pub request: RequestId,
    pub connection: ConnectionId,
    follows: Follows,
    /// The state it was in.
    was: &'static str,
    until: Instant,
}

/// The id of the request to connect, among those of the jobs.
pub(super) fn connection_job(session: u64) -> String {
    format!("c{session}")
}

/// How long a call wants to wait. What is over the limit waits as long as it
/// may.
fn wait(arguments: &Value) -> Result<Duration, Refusal> {
    let given = arguments.get("wait_seconds").filter(|wait| !wait.is_null());
    let Some(given) = given else { return Ok(Duration::ZERO) };
    let seconds = given.as_f64().filter(|seconds| *seconds >= 0.0);
    let seconds = seconds.ok_or(Refusal::BadArguments("`wait_seconds` must be a number of seconds, from 0 to 50."))?;
    Ok(Duration::from_secs_f64(seconds.min(MAX_WAIT.as_secs_f64())))
}

impl Core {
    fn hold(&mut self, held: Held) -> bool {
        let room = self.held.len() < MAX_HELD;
        if room {
            self.held.push(held);
        }
        room
    }

    /// `job_status`. None: it is held, and a poll answers.
    pub(super) fn follow(&mut self, request: RequestId, ready: Ready, now: Now) -> Option<Reply> {
        let Some(connection) = self.session.as_ref().map(|session| session.connection) else {
            return Some(Reply::Refused(Refusal::NoSession));
        };
        let arguments = &ready.call.arguments;
        let given = arguments["job"].as_str().unwrap_or_default();
        if let Some((_, _, body)) = self.connection_request(connection, given) {
            return Some(Reply::Done(body));
        }
        let (wait, job) = match (wait(arguments), self.own_job(&ready.call)) {
            (Ok(wait), Ok(job)) => (wait, job),
            (Err(why), _) | (_, Err(why)) => return Some(Reply::Refused(why)),
        };
        let was = self.jobs.iter().find(|known| known.id == job && !known.state.over());
        if let Some(was) = was.map(|job| job.state.name()).filter(|_| !wait.is_zero()) {
            let held = Held {
                request,
                connection,
                follows: Follows::Job(job, Box::new(ready)),
                was,
                until: now.instant + wait,
            };
            if self.hold(held) {
                return None;
            }
        }
        Some(self.deliver(job))
    }

    /// Where a job stands now, as it leaves.
    fn deliver(&mut self, id: JobId) -> Reply {
        let position = self.position(id);
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else {
            return Reply::Refused(Refusal::UnknownJob);
        };
        let mut reply = job.deliver();
        if let (Reply::Done(body), Some(position)) = (&mut reply, position) {
            body["position"] = json!(position);
        }
        reply
    }

    /// `job_status` or `job_cancel` of a connection that has no session, or
    /// whose session the user has not accepted: about the request to connect,
    /// and never a reason to make one.
    pub(super) fn follow_outside(&mut self, connection: ConnectionId, request: RequestId, tool: &str, arguments: &Value, now: Now) -> Gate {
        let given = arguments["job"].as_str().unwrap_or_default();
        let Some((session, was, body)) = self.connection_request(connection, given) else {
            return Gate::Answer(self.no_session(connection));
        };
        if tool == "job_cancel" {
            // only the user answers it; or the client goes away
            return Gate::Answer(Reply::Done(json!({ "job": given, "cancelled": false })));
        }
        let wait = match wait(arguments) {
            Ok(wait) => wait,
            Err(why) => return Gate::Answer(Reply::Refused(why)),
        };
        let held = Held {
            request,
            connection,
            follows: Follows::Connection(session),
            was,
            until: now.instant + wait,
        };
        if self.waits_for_the_user(connection) && !wait.is_zero() && self.hold(held) {
            return Gate::Held;
        }
        self.connection_told(connection);
        Gate::Answer(Reply::Done(body))
    }

    /// The session is over: the calls that follow its jobs are told.
    pub(super) fn refuse_held(&mut self, why: Refusal) {
        for held in self.held.extract_if(.., |held| matches!(held.follows, Follows::Job(..))) {
            self.late.push((held.request, Reply::Refused(why)));
        }
    }

    /// Once a frame: the held calls whose job changed, or whose time is over.
    pub(super) fn poll_held(&mut self, host: &mut dyn Host, now: Now) {
        for mut held in std::mem::take(&mut self.held) {
            let over = now.instant >= held.until;
            let reply = match &mut held.follows {
                Follows::Job(id, ready) => {
                    let job = self.jobs.iter().find(|job| job.id == *id);
                    if !over && job.is_some_and(|job| job.state.name() == held.was) {
                        None
                    } else {
                        // time has passed: the rules again
                        let id = *id;
                        let reply = match self.recheck(host, ready) {
                            Ok(()) => self.deliver(id),
                            Err(why) => Reply::Refused(why),
                        };
                        self.sent(ready.spec.name, &reply, now);
                        Some(reply)
                    }
                }
                Follows::Connection(session) => match self.connection_request(held.connection, &connection_job(*session)) {
                    Some((_, state, _)) if !over && state == held.was => None,
                    Some((_, _, body)) => {
                        self.connection_told(held.connection);
                        Some(Reply::Done(body))
                    }
                    None => Some(Reply::Refused(Refusal::UnknownJob)),
                },
            };
            match reply {
                Some(reply) => self.late.push((held.request, reply)),
                None => self.held.push(held),
            }
        }
    }
}
