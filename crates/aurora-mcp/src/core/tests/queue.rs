//! The requests that wait for their turn.

use super::*;
use crate::job::MAX_QUEUED;

impl Test {
    fn shown(&self) -> Option<JobId> {
        let mut prompts = self.core.prompts().map(|(job, _)| job);
        let first = prompts.next();
        assert!(prompts.next().is_none(), "one at a time");
        first
    }
}

/// One request shown, and `count` behind it.
fn waiting(count: usize) -> (Test, JobId, Vec<JobId>) {
    let mut t = Test::new();
    let shown = t.pending("tag", Test::one_item());
    let behind = (0..count)
        .map(|n| match t.call("tag", Test::one_item()) {
            Reply::Queued(job, position) => {
                assert_eq!(position, n + 1);
                job
            }
            other => panic!("{other:?}"),
        })
        .collect();
    (t, shown, behind)
}

#[test]
fn requests_are_shown_one_after_the_other() {
    let (mut t, shown, behind) = waiting(2);
    assert_eq!(t.viewer.told(), [format!("prepare {shown}")], "the others are only kept");
    assert_eq!((t.shown(), t.core.queued()), (Some(shown), 2));
    assert_eq!(
        Reply::Queued(behind[1], 2).body(),
        json!({ "pending": true, "job": behind[1].to_string(), "queued": true, "position": 2 })
    );
    let status = t.follow(behind[1]).body();
    assert_eq!((&status["state"], &status["position"]), (&json!("queued"), &json!(2)));

    // they wait as long as it takes, and the time to answer starts when shown
    t.poll(100_000);
    t.answer(shown, true);
    assert_eq!(t.core.queued(), 2, "the next frame");
    t.viewer.told();
    t.poll(10);
    assert_eq!(t.shown(), Some(behind[0]));
    assert_eq!(t.viewer.told(), [format!("prepare {}", behind[0])], "worked out now");
    assert_eq!(t.follow(behind[1]).body()["position"], 1);
    t.poll(119_000);
    assert_eq!(t.shown(), Some(behind[0]));
    // one left without an answer makes room too
    t.poll(1_000);
    assert_eq!(*t.state(behind[0]), State::Expired);
    assert_eq!(t.shown(), Some(behind[1]));
    t.answer(behind[1], false);
    t.poll(10);
    assert_eq!((t.shown(), t.core.queued()), (None, 0));
}

#[test]
fn a_full_queue_names_what_it_waits_for() {
    let (mut t, shown, _) = waiting(MAX_QUEUED);
    let full = t.refused("tag", Test::one_item());
    assert_eq!(full, Refusal::ApprovalPending(shown));
    assert_eq!(Reply::Refused(full).body()["job"], shown.to_string());
    // outside the jobs that may run at once
    for _ in 0..crate::job::MAX_ACTIVE - 1 {
        t.pending("slow", json!({}));
    }
    assert_eq!(t.refused("slow", json!({})), Refusal::TooManyJobs);
    // and none of them makes room for the finished ones
    for _ in 0..MAX_KEPT + 4 {
        let now = t.now();
        let job = t
            .core
            .jobs()
            .filter(|(_, tool, state)| *tool == "slow" && state.active())
            .map(|job| job.0)
            .next();
        t.core.cancel_job(&mut t.viewer, job.expect("one"), now);
        t.time += 100;
        t.pending("slow", json!({}));
    }
    assert_eq!(t.core.queued(), MAX_QUEUED);
}

#[test]
fn a_request_waits_behind_the_change_that_runs() {
    let mut t = Test::new();
    small_changes(&mut t);
    let job = moving(&mut t, 200);
    t.answer(job, true);
    t.poll(100);
    // however small: what it is, is known only when its turn comes
    let arguments = arranging(&mut t, 2);
    let small = t.queued("arrange", arguments);
    t.poll(100);
    assert_eq!(*t.state(small), State::Queued);
    t.viewer.chunk = 0;
    t.viewer.steps.push_back(Step::Done(Output::Int(200)));
    t.poll(100);
    assert!(
        matches!(t.state(small), State::Done(_)),
        "it ran unasked: the approval before it started the count again"
    );
    assert_eq!(t.core.small_changes_left(), SOFT_CAP - 2);
}

#[test]
fn a_queued_request_that_turns_out_wrong_fails_as_a_job() {
    let (mut t, shown, behind) = waiting(3);
    t.core.take_records();
    t.answer(shown, true);
    // nothing of what it names would change any more
    t.viewer.proposal.things = Some([].into());
    t.poll(10);
    assert_eq!(*t.state(behind[0]), State::Failed(Refusal::NothingToChange));
    assert_eq!(t.follow(behind[0]).body()["reason"], "nothing_to_change");
    let ended = Event::JobEnded {
        job: behind[0],
        state: "failed",
        why: Some(Refusal::NothingToChange),
    };
    assert!(t.core.take_records().iter().any(|record| record.event == ended));
    // the rules of the moment hold too
    t.viewer.proposal.things = None;
    t.viewer.facts.attended = Attended::Away;
    t.poll(10);
    assert_eq!(*t.state(behind[1]), State::Failed(Refusal::Away));
    t.viewer.facts.attended = Attended::Present;
    t.poll(10);
    assert_eq!(t.shown(), Some(behind[2]), "the rest goes on");
}

#[test]
fn what_a_queued_request_names_is_frozen_when_it_is_made() {
    let mut t = Test::new();
    t.done("search", json!({}));
    let shown = t.pending("tag", Test::one_item());
    let behind = t.queued("tag", json!({ "set": "s1" }));
    for _ in 0..crate::result_set::MAX_SETS {
        t.time += 1000;
        t.done("search", json!({}));
    }
    assert!(matches!(t.refused("tag", json!({ "set": "s1" })), Refusal::UnknownSet(_)));
    t.answer(shown, false);
    t.poll(10);
    assert_eq!(t.shown(), Some(behind));
    assert_eq!(t.core.prompts().next().map(|(_, prompt)| prompt.count), Some(214));
}

#[test]
fn the_user_declines_one_or_all() {
    let (mut t, shown, behind) = waiting(3);
    t.answer(shown, false);
    t.poll(10);
    assert_eq!((t.shown(), t.core.queued()), (Some(behind[0]), 2), "the others stay");
    t.core.take_records();
    t.viewer.told();
    let now = t.now();
    t.core.decline_all(&mut t.viewer, now);
    for job in &behind {
        assert_eq!(*t.state(*job), State::Declined);
    }
    assert_eq!(t.viewer.told(), [format!("discard {}", behind[0])], "it never heard of the others");
    let answer = Answer::Declined;
    let declined = t.core.take_records().into_iter();
    let declined = declined.filter(|record| matches!(&record.event, Event::Answered { answer: a, .. } if *a == answer));
    assert_eq!(declined.count(), 3);
    t.poll(10);
    assert_eq!((t.shown(), t.core.queued()), (None, 0));
}

#[test]
fn the_assistant_cancels_one_that_waits() {
    let (mut t, shown, behind) = waiting(2);
    let cancelled = t.done("job_cancel", json!({ "job": behind[0].to_string() }));
    assert_eq!(cancelled["cancelled"], true);
    assert_eq!(*t.state(behind[0]), State::Cancelled);
    assert_eq!(t.follow(behind[1]).body()["position"], 1);
    t.done("job_cancel", json!({ "job": shown.to_string() }));
    t.poll(10);
    assert_eq!(t.shown(), Some(behind[1]));
}

#[test]
fn the_end_of_a_session_or_a_switch_empties_the_queue() {
    let (mut t, shown, _) = waiting(3);
    t.viewer.told();
    let now = t.now();
    t.core.end(&mut t.viewer, End::Stopped, now);
    t.poll(10);
    assert_eq!((t.shown(), t.core.queued()), (None, 0));
    assert_eq!(t.viewer.told(), [format!("discard {shown}")]);

    let (mut t, _, behind) = waiting(2);
    t.core.opened(50, "other");
    let own = t.from;
    t.from = 50;
    assert_eq!(t.refused("plain", json!({})), Refusal::SessionBusy);
    t.from = own;
    t.core.take_records();
    let now = t.now();
    assert!(t.core.pick(&mut t.viewer, 50, now));
    assert!(t.core.has_session(50));
    let declined = |record: &Record| matches!(record.event, Event::Answered { job, answer: Answer::Declined } if job == behind[1]);
    assert!(t.core.take_records().iter().any(declined));
    t.poll(10);
    assert_eq!((t.shown(), t.core.queued()), (None, 0));
}

#[test]
fn nothing_is_undone_through_the_link_while_a_request_waits_or_runs() {
    let (mut t, shown, _) = waiting(1);
    assert_eq!(t.refused("undo_last_batch", json!({})), Refusal::ChangeRunning(Some(shown)));
    let now = t.now();
    t.core.decline_all(&mut t.viewer, now);
    let job = moving(&mut t, 100);
    t.answer(job, true);
    t.poll(10);
    assert_eq!(t.refused("undo_last_batch", json!({})), Refusal::ChangeRunning(Some(job)));
}

#[test]
fn pictures_wait_for_their_turn_and_their_rate() {
    let mut t = Test::new();
    let change = t.pending("tag", Test::one_item());
    let first = t.queued("portrait", json!({}));
    let second = t.queued("portrait", json!({}));
    t.answer(change, false);
    t.poll(10);
    assert_eq!(t.shown(), Some(first));
    t.portraits(&["front"]);
    t.answer(first, true);
    // too soon for another one: it waits a little more, rather than fail
    t.poll(5_000);
    assert_eq!(*t.state(second), State::Queued);
    t.poll(5_100);
    assert_eq!(t.shown(), Some(second));
}
