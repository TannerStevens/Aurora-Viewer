//! The changes that can be put back, one press after the other.

use super::*;

impl Test {
    fn approved(&mut self) -> JobId {
        self.viewer.proposal = Viewer::new().proposal;
        let job = self.pending("tag", Test::one_item());
        assert!(self.answer(job, true));
        job
    }

    fn small(&mut self, count: u32) -> JobId {
        let arguments = arranging(self, count);
        let job = self.pending("arrange", arguments);
        assert!(matches!(self.state(job), State::Done(_)));
        job
    }

    /// The user presses Undo: what was put back.
    fn undo(&mut self) -> Vec<String> {
        self.viewer.told();
        let now = self.now();
        self.core.undo_last(&mut self.viewer, now).expect("something to undo");
        self.viewer.told()
    }

    fn left(&self) -> u32 {
        self.core.can_undo().map_or(0, |undo| undo.more + 1)
    }
}

fn undone(jobs: &[JobId]) -> Vec<String> {
    jobs.iter().map(|job| format!("undo {job}")).collect()
}

#[test]
fn each_press_takes_back_the_change_before() {
    let mut t = Test::new();
    small_changes(&mut t);
    let (a, b) = (t.small(1), t.approved());
    let (c, d, e) = (t.small(1), t.small(2), t.approved());
    let f = t.small(1);
    let next = t.core.can_undo().expect("the small one");
    assert_eq!((next.tool, next.changes, next.more), (Some("arrange"), 1, 4));
    assert_eq!(t.undo(), undone(&[f]));
    let next = t.core.can_undo().expect("the approved one");
    assert_eq!((next.tool, next.changes, next.things, next.more), (Some("tag"), 1, 3, 3));
    assert_eq!(t.undo(), undone(&[e]));
    assert_eq!(t.core.can_undo().map(|undo| undo.changes), Some(2));
    assert_eq!(t.undo(), undone(&[d, c]), "the small ones together");
    assert_eq!(t.undo(), undone(&[b]));
    assert_eq!(t.undo(), undone(&[a]));
    assert_eq!(t.core.can_undo(), None);
    let now = t.now();
    assert_eq!(t.core.undo_last(&mut t.viewer, now), Err(Refusal::NothingToUndo));
}

#[test]
fn the_last_eight_approved_changes_are_kept() {
    let mut t = Test::new();
    small_changes(&mut t);
    let old = [t.small(1), t.approved(), t.small(1)];
    for _ in 1..MAX_UNDOS {
        t.approved();
    }
    assert_eq!(t.left() as usize, MAX_UNDOS + 2);
    t.viewer.told();
    t.approved();
    let forgotten: Vec<String> = t.viewer.told().into_iter().filter(|told| told.starts_with("forget")).collect();
    assert_eq!(
        forgotten,
        old.map(|job| format!("forget {job}")),
        "with the small ones it came with"
    );
    assert_eq!(t.left() as usize, MAX_UNDOS);
    // those put back make room
    t.undo();
    t.viewer.told();
    t.approved();
    assert!(!t.viewer.told().iter().any(|told| told.starts_with("forget")));
}

#[test]
fn undo_takes_back_the_request_shown_and_leaves_the_queue() {
    let mut t = Test::new();
    let (first, second) = (t.approved(), t.approved());
    let shown = t.pending("tag", Test::one_item());
    let behind = [t.queued("tag", Test::one_item()), t.queued("tag", Test::one_item())];
    assert_eq!(t.undo(), [format!("discard {shown}"), format!("undo {second}")]);
    assert_eq!(*t.state(shown), State::Cancelled);
    assert_eq!(t.core.queued(), 2);
    t.poll(10);
    assert_eq!(*t.state(behind[0]), State::Asking, "the next one is shown");
    assert_eq!(t.undo(), [format!("discard {}", behind[0]), format!("undo {first}")]);
    assert_eq!(*t.state(behind[1]), State::Queued);
}

#[test]
fn the_queue_waits_for_an_undo_to_end() {
    let mut t = Test::new();
    t.approved();
    t.viewer.undos.push_back(Applied::Later(TEN_MINUTES));
    t.undo();
    let behind = t.queued("tag", Test::one_item());
    t.poll(100);
    assert_eq!(*t.state(behind), State::Queued);
    // the user's own undo is not the assistant's to follow
    assert_eq!(t.refused("undo_last_batch", json!({})), Refusal::ChangeRunning(Some(behind)));
    t.viewer.steps.push_back(Step::Done(Output::Label("undone")));
    t.poll(100);
    assert_eq!(*t.state(behind), State::Asking);
}

#[test]
fn the_button_names_the_change_that_runs() {
    let mut t = Test::new();
    t.approved();
    let job = moving(&mut t, 200);
    t.answer(job, true);
    assert_eq!(t.core.can_undo().and_then(|undo| undo.tool), Some("tag"), "it did nothing yet");
    t.poll(100);
    let next = t.core.can_undo().expect("what it did");
    assert_eq!((next.tool, next.changes, next.more), (Some("arrange"), 1, 1));
    assert_eq!(t.undo(), [format!("cancel {job}"), format!("undo {job}")]);
}

#[test]
fn a_change_whose_undo_failed_does_not_hide_the_others() {
    let mut t = Test::new();
    let jobs = [t.approved(), t.approved(), t.approved()];
    t.viewer.undos.push_back(Applied::Refused(Refusal::Tool("no")));
    assert_eq!(t.undo(), undone(&[jobs[2]]));
    assert_eq!(t.left(), 3);
    // one that fails on its way, too
    t.viewer.undos.push_back(Applied::Later(TEN_MINUTES));
    assert_eq!(t.undo(), undone(&[jobs[1]]));
    t.viewer.steps.push_back(Step::Failed(Refusal::Tool("no")));
    t.poll(100);
    assert_eq!(t.undo(), undone(&[jobs[0]]));
    let next = t.core.can_undo().expect("those that failed");
    assert_eq!((next.failed, next.more), (true, 1));
    assert_eq!(t.undo(), undone(&[jobs[2]]), "tried again, the newest first");
}

/// The user changed the same things since: the next press takes the next
/// change, and the window says what was passed over.
#[test]
fn a_change_someone_came_over_gives_its_turn_to_the_next() {
    let mut t = Test::new();
    small_changes(&mut t);
    let (a, b, c) = (t.approved(), t.small(2), t.approved());
    t.viewer.superseded = vec![a];
    t.poll(100);
    assert_eq!((t.left(), t.core.undo_superseded()), (2, false), "two others come first");
    t.viewer.superseded = vec![a, c];
    t.poll(100);
    let next = t.core.can_undo().expect("the small one");
    assert_eq!((next.tool, next.more), (Some("arrange"), 0));
    assert!(t.core.undo_superseded());
    assert_eq!(t.undo(), undone(&[b]));
    // only those are left
    assert_eq!(t.core.can_undo(), None);
    assert!(t.core.undo_superseded());
    let now = t.now();
    assert_eq!(t.core.undo_last(&mut t.viewer, now), Err(Refusal::ChangedSince));
    assert_eq!(t.refused("undo_last_batch", json!({})), Refusal::ChangedSince);
    // the user took back their own: the newest first again
    t.viewer.superseded.clear();
    t.poll(100);
    assert!(!t.core.undo_superseded());
    assert_eq!(t.undo(), undone(&[c]));
    assert_eq!(t.undo(), undone(&[a]));
}

#[test]
fn only_an_undo_that_sends_something_waits_for_the_grid() {
    let mut t = Test::new();
    small_changes(&mut t);
    let (sent, local) = (t.small(1), t.approved());
    t.core.pause_grid();
    let now = t.now();
    assert_eq!(t.undo(), undone(&[local]));
    assert!(matches!(t.core.undo_last(&mut t.viewer, now), Err(Refusal::GridPaused)));
    t.core.resume_grid();
    assert_eq!(t.undo(), undone(&[sent]));
}

#[test]
fn the_assistant_walks_back_through_its_own_session() {
    let mut t = Test::new();
    let other = t.approved();
    t.leave();
    t.connect("Again");
    t.accept();
    let (first, second) = (t.approved(), t.approved());
    for (job, left) in [(second, 1), (first, 0)] {
        let undo = t.pending("undo_last_batch", json!({}));
        t.answer(undo, true);
        let result = t.follow(undo).body()["result"].clone();
        assert_eq!(
            result["undone"],
            json!([{ "job": job.to_string(), "tool": "tag", "left_as_they_are": 1 }])
        );
        assert_eq!(result["undos_left"], left);
    }
    assert_eq!(t.refused("undo_last_batch", json!({})), Refusal::NothingToUndo);
    assert_eq!(t.undo(), undone(&[other]), "the user's reaches further");
}

#[test]
fn logging_out_forgets_what_can_be_undone() {
    let mut t = Test::new();
    let job = t.approved();
    t.viewer.told();
    let now = t.now();
    t.core.close(&mut t.viewer, now);
    assert_eq!(t.viewer.told(), [format!("forget {job}")]);
    assert_eq!(t.core.can_undo(), None);
}
