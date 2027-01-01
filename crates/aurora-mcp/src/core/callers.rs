//! Who is connected, and which one has the session. Assistants connect
//! several at once, and a connection claims nothing: the first tool call of
//! one, while no other has the session, asks the user. While one has it, or
//! is asked about, the call of another is refused at once and that one waits
//! in a list, from which the user picks. The core has one session, always.

use super::waiting::connection_job;
use super::{Core, Host, Reply, RequestId};
use crate::approval;
use crate::audit::{End, Event};
use crate::session::Session;
use crate::{Now, Refusal, one_line};
use serde_json::{Value, json};

/// The transport's number for a connection.
pub type ConnectionId = u64;

/// One connection.
struct Caller {
    connection: ConnectionId,
    /// The name it gives itself.
    client: String,
    /// Two of the same name are told apart by it: given once in a login.
    number: u32,
    /// When it first asked, in vain, while another had the session.
    since: Option<Now>,
    /// Why its session ended, until it is told.
    told: Option<Refusal>,
    /// Its last request to connect.
    request: Option<Request>,
}

/// A request to connect, which the assistant follows as a job.
#[derive(Clone, Copy)]
struct Request {
    /// The session it was for.
    session: u64,
    accepted: bool,
    /// Why that session ended.
    ended: Option<Refusal>,
}

impl Request {
    /// Its state, in the words of the jobs.
    fn state(&self) -> &'static str {
        match self.ended {
            None if self.accepted => "done",
            None => "waiting_for_the_user",
            Some(Refusal::ConnectionExpired) => "expired",
            Some(Refusal::ConnectionRefused | Refusal::UserDisconnected) if !self.accepted => "declined",
            Some(_) => "cancelled",
        }
    }
}

/// What became of a call before the rules.
pub(super) enum Gate {
    /// Its connection has the session, or has just claimed it.
    Through,
    Answer(Reply),
    /// It waits: a poll answers.
    Held,
}

/// An assistant that asked while another one had the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waiting<'a> {
    pub connection: ConnectionId,
    /// Its own claim.
    pub client: &'a str,
    pub number: u32,
    /// Seconds since 1970, UTC.
    pub since: u64,
    /// The user picked it: it takes over once the work that runs ends.
    pub picked: bool,
}

#[derive(Default)]
pub(super) struct Callers {
    list: Vec<Caller>,
    /// The number of the last one.
    numbered: u32,
    /// The one the user picked, while the other's work ends.
    picked: Option<ConnectionId>,
}

impl Callers {
    fn get(&mut self, connection: ConnectionId) -> Option<&mut Caller> {
        self.list.iter_mut().find(|caller| caller.connection == connection)
    }

    /// Whether the one that has the session is about to lose it.
    pub(super) fn switching(&self) -> bool {
        self.picked.is_some()
    }

    pub(super) fn forget_pick(&mut self) {
        self.picked = None;
    }
}

/// How things stand, for one that has no session: nothing of the user.
fn idle(message: &str) -> Reply {
    Reply::Done(json!({ "viewer_reachable": true, "active": false, "message": message }))
}

impl Core {
    /// An assistant connected. It claims nothing, and the user hears of
    /// nothing.
    pub fn opened(&mut self, connection: ConnectionId, client: &str) {
        self.callers.numbered += 1;
        self.callers.list.push(Caller {
            connection,
            client: one_line(client, crate::session::CLIENT_NAME),
            number: self.callers.numbered,
            since: None,
            told: None,
            request: None,
        });
    }

    /// A connection is over, and its session if it had it.
    pub fn closed(&mut self, host: &mut dyn Host, connection: ConnectionId, now: Now) {
        self.callers.list.retain(|caller| caller.connection != connection);
        self.callers.picked.take_if(|picked| *picked == connection);
        self.held.retain(|held| held.connection != connection);
        if self.has_session(connection) {
            self.end(host, End::Disconnected, now);
            self.switch(host, now);
        }
    }

    /// Nothing listens any more: every connection is over.
    pub fn close_all(&mut self, host: &mut dyn Host, now: Now) {
        self.callers.list.clear();
        self.callers.picked = None;
        self.held.clear();
        self.end(host, End::Off, now);
    }

    pub fn has_session(&self, connection: ConnectionId) -> bool {
        self.session.as_ref().is_some_and(|session| session.connection == connection)
    }

    /// Those the user can pick, in the order they connected.
    pub fn waiting(&self) -> impl Iterator<Item = Waiting<'_>> {
        self.callers.list.iter().filter_map(|caller| {
            Some(Waiting {
                connection: caller.connection,
                client: &caller.client,
                number: caller.number,
                since: caller.since?.unix,
                picked: self.callers.picked == Some(caller.connection),
            })
        })
    }

    /// A call before the rules. Asking how things stand, or how a job does,
    /// never makes a request to connect.
    pub(super) fn outside(&mut self, connection: ConnectionId, request: RequestId, tool: &str, arguments: &Value, now: Now) -> Gate {
        let status = tool == "viewer_status";
        let own = self.session.as_ref().filter(|session| session.connection == connection);
        if own.is_some_and(|session| session.grants.accepted()) {
            return Gate::Through;
        }
        if matches!(tool, "job_status" | "job_cancel") {
            return self.follow_outside(connection, request, tool, arguments, now);
        }
        if own.is_some() {
            return if status {
                Gate::Answer(idle("The user has not accepted the connection in the viewer yet."))
            } else {
                Gate::Through
            };
        }
        let busy = self.session.is_some();
        let Some(caller) = self.callers.get(connection) else {
            return Gate::Answer(Reply::Refused(Refusal::NoSession));
        };
        if status {
            return Gate::Answer(idle(if busy {
                Refusal::SessionBusy.message()
            } else {
                "This assistant has no session: its first call of another tool asks the user."
            }));
        }
        let told = caller.told.take();
        if busy {
            if caller.since.is_none() {
                caller.since = Some(now);
                let client = caller.client.clone();
                self.record(now, Event::Waits { client });
            }
            return Gate::Answer(Reply::Refused(told.unwrap_or(Refusal::SessionBusy)));
        }
        if let Some(why) = told {
            return Gate::Answer(Reply::Refused(why));
        }
        self.claim(connection, now);
        Gate::Through
    }

    /// What the last request to connect of `connection` came to, if `job` is
    /// its id: its session, its state and the answer of `job_status`.
    pub(super) fn connection_request(&mut self, connection: ConnectionId, job: &str) -> Option<(u64, &'static str, Value)> {
        let request = self.callers.get(connection)?.request?;
        if connection_job(request.session) != job {
            return None;
        }
        let state = request.state();
        let mut body = json!({ "job": job, "state": state });
        match request.ended {
            Some(why) => why.write("reason", &mut body),
            None if request.accepted => body["message"] = json!("The user accepted the connection: send your call again."),
            None => {}
        }
        Some((request.session, state, body))
    }

    /// Whether the user is asked to accept `connection` now.
    pub(super) fn waits_for_the_user(&self, connection: ConnectionId) -> bool {
        let own = self.session.as_ref().filter(|session| session.connection == connection);
        own.is_some_and(|session| !session.grants.accepted())
    }

    /// The assistant was told how its request to connect ended.
    pub(super) fn connection_told(&mut self, connection: ConnectionId) {
        if let Some(caller) = self.callers.get(connection) {
            caller.told = None;
        }
    }

    /// The answer about a job, for a connection that has no session to have
    /// jobs in.
    pub(super) fn no_session(&mut self, connection: ConnectionId) -> Reply {
        if let Some(session) = self.session.as_ref().filter(|session| session.connection == connection) {
            return Reply::AwaitingConnection(session.id);
        }
        let busy = self.session.is_some();
        let told = self.callers.get(connection).and_then(|caller| caller.told.take());
        Reply::Refused(told.unwrap_or(if busy { Refusal::SessionBusy } else { Refusal::NoSession }))
    }

    /// The connection has the session from here on. It can do nothing with it
    /// before the user accepts it.
    pub(super) fn claim(&mut self, connection: ConnectionId, now: Now) {
        let Some(caller) = self.callers.get(connection) else { return };
        (caller.since, caller.told) = (None, None);
        let client = caller.client.clone();
        let number = caller.number;
        self.last_session += 1;
        caller.request = Some(Request {
            session: self.last_session,
            accepted: false,
            ended: None,
        });
        self.session = Some(Session::new(self.last_session, connection, &client, number, &self.limits, now));
        self.session_jobs_from = self.last_job + 1;
        self.record(now, Event::Connected { client });
    }

    /// The user accepted the connection of the session `id`. (Refusing it is
    /// [`Core::end`].) False when it no longer waits.
    pub fn accept(&mut self, id: u64, now: Now) -> bool {
        let late = self.request_expired(now);
        let Some(session) = self.session.as_mut().filter(|s| s.id == id && !s.grants.accepted() && !late) else {
            return false;
        };
        session.grants.accept();
        let connection = session.connection;
        if let Some(request) = self.callers.get(connection).and_then(|caller| caller.request.as_mut()) {
            request.accepted = true;
        }
        self.record(now, Event::Accepted);
        true
    }

    fn request_expired(&self, now: Now) -> bool {
        let waited = |session: &Session| now.instant.saturating_duration_since(session.since.instant);
        let asks = self.session.as_ref().filter(|session| !session.grants.accepted());
        asks.is_some_and(|session| waited(session) >= approval::LIFETIME)
    }

    /// The user picked a waiting assistant: their click accepts it. The one
    /// that has the session loses it, once the work it has under way ends.
    /// False when the one picked is gone.
    pub fn pick(&mut self, host: &mut dyn Host, connection: ConnectionId, now: Now) -> bool {
        if !self.waiting().any(|waiting| waiting.connection == connection) {
            return false;
        }
        self.callers.picked = Some(connection);
        // nothing new of the other one starts
        self.decline_all(host, now);
        self.switch(host, now);
        true
    }

    /// Hands the session to the one the user picked, unless work of the other
    /// one still runs.
    pub(super) fn switch(&mut self, host: &mut dyn Host, now: Now) {
        let runs = self.jobs.iter().any(|job| !job.by_user && job.state.active());
        if runs {
            return;
        }
        let Some(picked) = self.callers.picked.take() else { return };
        self.end(host, End::Replaced, now);
        self.claim(picked, now);
        let id = self.last_session;
        self.accept(id, now);
    }

    /// Once a frame: a request left without an answer is over, and so is the
    /// wait of the one the user picked.
    pub(super) fn poll_callers(&mut self, host: &mut dyn Host, now: Now) {
        if self.request_expired(now) {
            self.end(host, End::Expired, now);
        }
        self.switch(host, now);
    }

    /// The session of `connection` ended: what its next call is told, and what
    /// its calls that still wait are.
    pub(super) fn tell_why(&mut self, connection: ConnectionId, why: End) -> Refusal {
        let refusal = match why {
            End::Disconnected | End::Off => return Refusal::NoSession,
            End::Stopped => Refusal::UserDisconnected,
            End::Refused => Refusal::ConnectionRefused,
            End::Expired => Refusal::ConnectionExpired,
            End::Replaced => Refusal::UserSwitched,
        };
        if let Some(caller) = self.callers.get(connection) {
            caller.told = Some(refusal);
            if let Some(request) = &mut caller.request {
                request.ended = Some(refusal);
            }
        }
        refusal
    }

    /// The core's part of the answer of `viewer_status`, for the one that has
    /// the session.
    pub(super) fn active(mut status: Value) -> Value {
        status["viewer_reachable"] = json!(true);
        status["active"] = json!(true);
        status
    }
}
