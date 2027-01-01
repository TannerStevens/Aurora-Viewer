//! Several assistants, one session.

use super::*;

impl Test {
    /// Nobody has the session; `count` clients of one name are connected, as
    /// the connections 1, 2…
    fn idle(count: u64) -> Test {
        let mut t = Test::connected();
        t.leave();
        for connection in 11..11 + count {
            t.core.opened(connection, "code");
        }
        t.core.take_records();
        t
    }

    fn call_from(&mut self, connection: ConnectionId, name: &str, arguments: Value) -> Reply {
        self.from = connection;
        self.call(name, arguments)
    }

    fn plain(&mut self, connection: ConnectionId) -> Reply {
        self.call_from(connection, "plain", json!({}))
    }

    fn pick(&mut self, connection: ConnectionId) -> bool {
        let now = self.now();
        self.core.pick(&mut self.viewer, connection, now)
    }

    /// (connection, number, picked) of each that waits.
    fn waiting(&self) -> Vec<(ConnectionId, u32, bool)> {
        self.core.waiting().map(|w| (w.connection, w.number, w.picked)).collect()
    }

    fn events(&mut self) -> Vec<Event> {
        self.core.take_records().into_iter().map(|record| record.event).collect()
    }
}

const BUSY: Reply = Reply::Refused(Refusal::SessionBusy);
const SWITCHED: Reply = Reply::Refused(Refusal::UserSwitched);

#[test]
fn a_connection_claims_nothing_before_its_first_call() {
    let mut t = Test::idle(2);
    assert!(t.core.session().is_none() && t.events().is_empty());
    // nor by asking how things stand
    let status = t.call_from(11, "viewer_status", json!({}));
    assert!(!status.is_error());
    assert_eq!(
        (&status.body()["viewer_reachable"], &status.body()["active"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(status.body().as_object().map(|body| body.len()), Some(3), "and nothing else");
    assert!(t.core.session().is_none() && t.waiting().is_empty() && t.events().is_empty());

    assert!(matches!(t.plain(12), Reply::AwaitingConnection(_)));
    assert!(t.core.session().is_some_and(|s| s.client() == "code" && s.number() == 3));
    assert_eq!(t.call("viewer_status", json!({})).body()["active"], json!(false));
    assert!(matches!(t.plain(12), Reply::AwaitingConnection(_)), "the same request");
    assert!(t.viewer.told().is_empty());
    t.accept();
    assert_eq!(t.call("viewer_status", json!({})).body()["active"], json!(true));
    t.done("plain", json!({}));
}

#[test]
fn a_request_to_connect_left_without_an_answer_is_declined() {
    let mut t = Test::idle(2);
    assert!(matches!(t.plain(11), Reply::AwaitingConnection(_)));
    let first = t.core.session().expect("asked").id();
    t.poll(119_000);
    assert!(t.core.session().is_some());
    t.time += 1000;
    assert!(!t.core.accept(first, t.now()), "a click that comes too late");
    t.poll(0);
    assert!(t.core.session().is_none());
    assert_eq!(t.events().last(), Some(&Event::Ended(End::Expired)));
    // it is told, then may ask again; the old request accepts nothing
    assert_eq!(t.plain(11), Reply::Refused(Refusal::ConnectionExpired));
    assert!(matches!(t.plain(11), Reply::AwaitingConnection(_)));
    assert!(!t.core.accept(first, t.now()));
    t.accept();
    // accepted, it does not expire
    t.poll(600_000);
    t.done("plain", json!({}));
}

#[test]
fn a_second_assistant_is_refused_and_listed() {
    let mut t = Test::idle(3);
    t.plain(11);
    assert_eq!(t.plain(12), BUSY, "one is asked about");
    t.from = 11;
    t.accept();
    t.time += 5000;
    assert_eq!((t.plain(12), t.plain(13), t.plain(12)), (BUSY, BUSY, BUSY));
    assert_eq!(t.waiting(), [(12, 3, false), (13, 4, false)]);
    let since: Vec<u64> = t.core.waiting().map(|w| w.since).collect();
    assert_eq!(since, [900_000, 900_005], "the first time it asked");
    // the user reads it once in the log
    let waits = t.events().into_iter().filter(|event| matches!(event, Event::Waits { .. })).count();
    assert_eq!(waits, 2);
    // the active one goes on
    t.from = 11;
    t.done("plain", json!({}));
    // one that leaves is no longer there
    t.from = 12;
    t.leave();
    assert_eq!(t.waiting(), [(13, 4, false)]);
    assert!(!t.pick(12), "gone");
    assert!(!t.pick(11), "it never waited");
    assert!(t.core.has_session(11));
    // the place is free: the next call asks the user, as the first did
    t.from = 11;
    t.leave();
    assert_eq!(t.waiting(), [(13, 4, false)]);
    assert!(matches!(t.plain(13), Reply::AwaitingConnection(_)));
    assert!(t.waiting().is_empty());
}

#[test]
fn the_user_picks_another_assistant() {
    let mut t = Test::idle(2);
    t.plain(11);
    t.accept();
    t.core.choose(Choice::SmallChanges, true, t.now());
    let arguments = arranging(&mut t, 10);
    let small = t.pending("arrange", arguments);
    t.viewer.steps.push_back(Step::Done(Output::Int(10)));
    t.poll(100);
    assert!(matches!(t.state(small), State::Done(_)));
    let left = t.core.small_changes_left();
    assert!(left < crate::budget::SOFT_CAP);
    t.viewer.proposal = Viewer::new().proposal;
    let asked = t.pending("tag", Test::one_item());
    assert_eq!(t.plain(12), BUSY);
    t.events();
    t.viewer.told();

    assert!(t.pick(12));
    assert_eq!(t.viewer.told(), [format!("discard {asked}")], "what it asked is declined");
    let session = t.core.session().expect("the one picked");
    assert!(t.core.has_session(12) && session.grants.accepted() && session.number() == 3);
    assert!(!session.grants.small_changes(), "its choices start off");
    assert_eq!(t.core.small_changes_left(), left, "and give nothing back");
    assert!(t.core.can_undo().is_some(), "the user's undo stays");
    let events = t.events();
    let client = "code".to_owned();
    assert_eq!(
        events[events.len() - 3..],
        [Event::Ended(End::Replaced), Event::Connected { client }, Event::Accepted]
    );
    t.done("plain", json!({}));
    assert_eq!(t.refused("job_status", json!({ "job": asked.to_string() })), Refusal::UnknownJob);

    // the other one is told, and waits without a request to the user
    assert!(t.waiting().is_empty());
    assert_eq!((t.plain(11), t.plain(11)), (SWITCHED, BUSY));
    assert_eq!(t.waiting(), [(11, 2, false)]);
    assert!(t.pick(11) && t.core.has_session(11));
}

#[test]
fn a_switch_waits_for_the_work_under_way() {
    let mut t = Test::idle(3);
    t.plain(11);
    t.accept();
    let job = moving(&mut t, 100);
    assert!(t.answer(job, true));
    t.poll(100);
    assert!(matches!(t.state(job), State::Running { .. }));
    assert_eq!((t.plain(12), t.plain(13)), (BUSY, BUSY));
    t.viewer.told();
    assert!(t.pick(12));
    assert!(t.core.has_session(11) && t.viewer.told().is_empty(), "not cut in half");
    assert_eq!(t.waiting(), [(12, 3, true), (13, 4, false)]);
    // it follows its job and starts nothing else
    assert_eq!(t.plain(11), SWITCHED);
    let arguments = Test::one_item();
    assert_eq!(t.call("tag", arguments), SWITCHED);
    assert_eq!(t.call("job_status", json!({ "job": job.to_string() })).body()["state"], "running");
    assert_eq!(t.plain(12), BUSY);
    // the user changes their mind
    assert!(t.pick(13));
    t.poll(100);
    assert_eq!(t.waiting(), [(12, 3, false), (13, 4, true)]);
    t.viewer.steps.push_back(Step::Done(Output::Int(100)));
    t.poll(100);
    assert!(t.core.has_session(13), "the work is over");
    assert!(t.core.session().is_some_and(|s| s.grants.accepted()));
    t.from = 13;
    t.done("plain", json!({}));
    assert_eq!(t.waiting(), [(12, 3, false)]);
}

#[test]
fn a_switch_under_way_ends_as_the_user_or_the_assistants_do() {
    let busy = || {
        let mut t = Test::idle(2);
        t.plain(11);
        t.accept();
        let job = moving(&mut t, 100);
        assert!(t.answer(job, true));
        t.poll(100);
        t.plain(12);
        assert!(t.pick(12) && t.core.has_session(11));
        t
    };
    // the one with the work leaves: the other takes over at once
    let mut t = busy();
    t.from = 11;
    t.leave();
    assert!(t.core.has_session(12));
    // the one picked leaves: nothing changes
    let mut t = busy();
    t.from = 12;
    t.leave();
    t.poll(100);
    assert!(t.core.has_session(11) && t.waiting().is_empty());
    // the user disconnects: nobody is connected
    let mut t = busy();
    let now = t.now();
    t.core.end(&mut t.viewer, End::Stopped, now);
    t.poll(100);
    assert!(t.core.session().is_none());
    assert_eq!(t.waiting(), [(12, 3, false)]);
    // and one that waits can be picked while the place is free
    assert!(t.pick(12) && t.core.has_session(12));
    // the link turned off
    let now = t.now();
    t.core.close_all(&mut t.viewer, now);
    assert!(t.core.session().is_none() && t.waiting().is_empty());
    assert_eq!(t.plain(12), Reply::Refused(Refusal::NoSession));
}
