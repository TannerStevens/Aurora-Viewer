//! `job_status` with a wait.

use super::*;

impl Test {
    fn hold(&mut self, job: &str, seconds: u64) -> Option<Reply> {
        self.try_call("job_status", json!({ "job": job, "wait_seconds": seconds }))
    }

    /// The state the one answer of a poll tells.
    fn told_after(&mut self, milliseconds: u64) -> Option<Value> {
        let mut replies = self.poll(milliseconds);
        assert!(replies.len() < 2);
        replies.pop().map(|(_, reply)| reply.body())
    }
}

#[test]
fn a_wait_ends_with_the_state() {
    let mut t = Test::new();
    let job = t.pending("tag", Test::one_item());
    let id = job.to_string();
    assert_eq!(t.hold(&id, 30), None);
    let request = t.requests;
    assert!(t.poll(10_000).is_empty());
    t.core.take_records();
    t.answer(job, true);
    let [(answered, reply)] = &t.poll(10)[..] else {
        panic!("one answer")
    };
    assert_eq!((*answered, &reply.body()["state"]), (request, &json!("done")));
    let sent = |record: &Record| matches!(&record.event, Event::Sent { tool, .. } if tool == "job_status");
    assert!(t.core.take_records().iter().any(sent), "the log has what left");
    // one that is over is told at once
    assert!(t.hold(&id, 30).is_some());
}

#[test]
fn a_wait_ends_with_its_time() {
    let mut t = Test::new();
    let job = t.pending("tag", Test::one_item()).to_string();
    assert_eq!(t.hold(&job, 20), None);
    assert_eq!(t.told_after(19_900), None);
    assert_eq!(t.told_after(100).expect("its time is over")["state"], "waiting_for_the_user");
    // never longer than it may
    assert_eq!(t.hold(&job, 9_999), None);
    assert_eq!(t.told_after(49_900), None);
    assert!(t.told_after(100).is_some());
    for bad in [json!(-1), json!("5"), json!([])] {
        let arguments = json!({ "job": job, "wait_seconds": bad });
        assert!(matches!(t.refused("job_status", arguments), Refusal::BadArguments(_)));
    }
}

#[test]
fn a_wait_follows_a_job_from_the_queue_on() {
    let mut t = Test::new();
    let shown = t.pending("tag", Test::one_item());
    let behind = t.queued("tag", Test::one_item()).to_string();
    assert_eq!(t.hold(&behind, 50), None);
    t.answer(shown, false);
    assert_eq!(t.told_after(10).expect("its turn")["state"], "waiting_for_the_user");
}

#[test]
fn held_calls_have_a_room_of_their_own() {
    let mut t = Test::new();
    let job = t.pending("tag", Test::one_item());
    let id = job.to_string();
    for _ in 0..8 {
        t.time += 100;
        assert_eq!(t.hold(&id, 50), None);
    }
    let reply = t.hold(&id, 50).expect("no room: told at once");
    assert_eq!(reply.body()["state"], "waiting_for_the_user");
    // one the client gave up makes room
    t.core.cancel_request(t.requests - 1);
    assert_eq!(t.hold(&id, 50), None);
    // the end of the session answers them
    let now = t.now();
    t.core.end(&mut t.viewer, End::Stopped, now);
    let replies = t.poll(10);
    assert_eq!(replies.len(), 8);
    assert!(replies.iter().all(|(_, reply)| *reply == Reply::Refused(Refusal::UserDisconnected)));
}

#[test]
fn a_request_to_connect_is_followed_as_a_job() {
    let mut t = Test::connected();
    let asked = t.call("plain", json!({})).body();
    let job = asked["job"].as_str().expect("a job").to_owned();
    assert_eq!(asked["pending"], true);
    assert_eq!(t.hold(&job, 0).expect("at once").body()["state"], "waiting_for_the_user");
    assert_eq!(t.hold(&job, 50), None);
    assert_eq!(t.told_after(1_000), None);
    t.accept();
    let told = t.told_after(10).expect("accepted");
    assert_eq!((&told["job"], &told["state"]), (&json!(job), &json!("done")));
    assert_eq!(t.follow_text(&job)["state"], "done", "and still known after");
    t.done("plain", json!({}));
}

impl Test {
    fn follow_text(&mut self, job: &str) -> Value {
        self.call("job_status", json!({ "job": job })).body()
    }
}

#[test]
fn a_request_to_connect_that_ends_says_how() {
    let ends: [(End, &str, Refusal); 2] = [
        (End::Refused, "declined", Refusal::ConnectionRefused),
        (End::Replaced, "cancelled", Refusal::UserSwitched),
    ];
    for (end, state, why) in ends {
        let mut t = Test::connected();
        let job = t.call("plain", json!({})).body()["job"].as_str().expect("a job").to_owned();
        assert_eq!(t.hold(&job, 50), None);
        let now = t.now();
        t.core.end(&mut t.viewer, end, now);
        let told = t.told_after(10).expect("an answer");
        assert_eq!((&told["state"], &told["reason"]), (&json!(state), &json!(why.code())));
        assert!(t.core.session().is_none(), "following it asks for nothing");
        // it was told: the next call of a tool asks again
        assert!(matches!(t.call("plain", json!({})), Reply::AwaitingConnection(_)));
    }
    let mut t = Test::connected();
    let job = t.call("plain", json!({})).body()["job"].as_str().expect("a job").to_owned();
    t.poll(100_000);
    assert_eq!(t.hold(&job, 50), None);
    assert_eq!(t.told_after(20_000).expect("expired")["state"], "expired");
}

#[test]
fn following_a_job_never_asks_to_connect() {
    let mut t = Test::connected();
    t.leave();
    t.core.opened(30, "code");
    t.from = 30;
    for name in ["job_status", "job_cancel"] {
        assert_eq!(t.refused(name, json!({ "job": "j1" })), Refusal::NoSession);
        assert_eq!(t.refused(name, json!({ "job": "c1", "wait_seconds": 50 })), Refusal::NoSession);
    }
    assert!(t.core.session().is_none() && t.core.waiting().next().is_none());
    // nor does it put one in the list, while another has the session
    t.core.opened(31, "other");
    t.from = 31;
    t.call("plain", json!({}));
    t.from = 30;
    assert_eq!(t.refused("job_status", json!({ "job": "j1" })), Refusal::SessionBusy);
    assert!(t.core.waiting().next().is_none());
    // a request to connect is the user's to answer
    t.from = 31;
    let cancelled = t.done("job_cancel", json!({ "job": "c2" }));
    assert_eq!(cancelled, json!({ "job": "c2", "cancelled": false }));
    assert!(matches!(t.call("job_status", json!({ "job": "j1" })), Reply::AwaitingConnection(2)));
}

#[test]
fn a_client_that_leaves_is_answered_no_more() {
    let mut t = Test::connected();
    let job = t.call("plain", json!({})).body()["job"].as_str().expect("a job").to_owned();
    assert_eq!(t.hold(&job, 50), None);
    t.leave();
    assert!(t.poll(60_000).is_empty());
}
