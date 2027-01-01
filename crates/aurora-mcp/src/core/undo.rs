//! What can be put back: the last changes the user approved, and the small
//! ones that ran without a request. Each press of Undo takes back the newest
//! that is left: the small ones since an approval go together, then the
//! approved one before them. A change whose undo failed is passed over, and
//! tried again once there is nothing else. One that something else came over
//! is passed over for as long as that stands: the user's own change of the
//! same tags, which they take back first.

use super::builtin::Builtin;
use super::{Applied, ApprovedCall, Core, Host, Job, PutBack, Ready, activity, start};
use crate::audit::Event;
use crate::job::{JobId, MAX_QUEUED, State, Undoable};
use crate::output::Output;
use crate::policy::Verdict;
use crate::spec::Flag;
use crate::{Now, Refusal};
use serde_json::json;
use std::collections::HashSet;

/// The approved changes that stay undoable: as many as the requests that may
/// wait, since a whole queue may be approved before the user looks.
pub const MAX_UNDOS: usize = MAX_QUEUED;

/// A change that can be put back.
struct UndoStep {
    job: JobId,
    /// The tool that made it.
    tool: &'static str,
    /// The user approved it, rather than let it run unasked.
    approved: bool,
    things: u32,
    /// Raised by each approved change: the small ones keep the number of the
    /// one they came after.
    batch: u64,
    /// How often putting it back failed.
    failed: u32,
    /// Putting it back sends something.
    grid: bool,
    /// See [`crate::job::Undoable::superseded`]: it is passed over for now.
    superseded: bool,
}

impl UndoStep {
    /// The steps with the same one go in the same press.
    fn press(&self) -> (u64, bool, u32) {
        (self.batch, self.approved, self.failed)
    }
}

/// What a press of the user's Undo button takes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NextUndo {
    /// The tool that made the change; None: several changes, by several tools.
    pub tool: Option<&'static str>,
    /// The changes that go together.
    pub changes: u32,
    /// The things put back, at most.
    pub things: u32,
    /// The presses left after this one.
    pub more: u32,
    /// Putting it back failed before.
    pub failed: bool,
}

/// The changes that can be put back, the newest last.
#[derive(Default)]
pub(super) struct Undos {
    steps: Vec<UndoStep>,
    batch: u64,
}

impl Undos {
    /// The changes the next press puts back, among those from the job `from`
    /// on. The one to put back first is the last.
    pub fn next(&self, from: u64) -> Vec<JobId> {
        let own = || self.steps.iter().filter(|step| step.job.0 >= from && !step.superseded);
        // (of equals, the first one: the newest)
        let Some(press) = own().rev().min_by_key(|step| step.failed).map(UndoStep::press) else {
            return Vec::new();
        };
        own().filter(|step| step.press() == press).map(|step| step.job).collect()
    }

    /// The presses it takes to put back all the changes from the job `from` on.
    pub fn presses(&self, from: u64) -> u32 {
        let own = self.steps.iter().filter(|step| step.job.0 >= from && !step.superseded);
        own.map(UndoStep::press).collect::<HashSet<_>>().len() as u32
    }

    fn get(&self, job: JobId) -> Option<&UndoStep> {
        self.steps.iter().find(|step| step.job == job)
    }

    /// Whether putting one of `jobs` back sends something.
    pub fn reach_grid(&self, jobs: &[JobId]) -> bool {
        self.steps.iter().any(|step| step.grid && jobs.contains(&step.job))
    }

    /// An undo of `undoes` sends nothing. Not said of what undoes nothing.
    pub fn are_local(&self, undoes: &[JobId]) -> bool {
        !undoes.is_empty() && !self.reach_grid(undoes)
    }

    /// Why there is no undo, among the changes from the job `from` on.
    pub fn none_left(&self, from: u64) -> Refusal {
        if self.steps.iter().any(|step| step.superseded && step.job.0 >= from) {
            Refusal::ChangedSince
        } else {
            Refusal::NothingToUndo
        }
    }

    pub fn tool(&self, job: JobId) -> Option<&'static str> {
        self.get(job).map(|step| step.tool)
    }

    pub fn things(&self, jobs: &[JobId]) -> u32 {
        let steps = self.steps.iter().filter(|step| jobs.contains(&step.job));
        steps.fold(0, |sum, step| sum.saturating_add(step.things))
    }

    /// Putting `job` back did not work: the others go first from now on.
    pub fn failed(&mut self, job: Option<&JobId>) {
        if let Some(step) = self.steps.iter_mut().find(|step| Some(&step.job) == job) {
            step.failed += 1;
        }
    }

    /// Keeps a change, and gives those that are too old for it.
    fn keep(&mut self, job: &Job, undo: Undoable) -> Vec<JobId> {
        let approved = !job.ready.unasked;
        self.batch += u64::from(approved);
        self.steps.push(UndoStep {
            job: job.id,
            tool: job.ready.spec.name,
            approved,
            things: undo.things,
            batch: self.batch,
            failed: 0,
            grid: job.ready.spec.flags.has(Flag::ReachesGrid),
            superseded: undo.superseded,
        });
        let approved = self.steps.iter().filter(|step| step.approved);
        let too_many = approved.clone().count().saturating_sub(MAX_UNDOS);
        // (the small ones that came with the one that goes, go too)
        let Some(last) = approved.map(|step| step.batch).take(too_many).last() else {
            return Vec::new();
        };
        self.steps.extract_if(.., |step| step.batch <= last).map(|step| step.job).collect()
    }

    /// Forgets them all, and gives them.
    pub fn clear(&mut self) -> Vec<JobId> {
        self.steps.drain(..).map(|step| step.job).collect()
    }
}

impl Core {
    fn undo_runs(&self) -> bool {
        self.changing().is_some_and(|job| !job.undoes.is_empty())
    }

    /// The changes of this PC alone are the user's to take back or to go over
    /// in the viewer's own windows: what of them can still be undone here.
    pub(super) fn refresh_undos(&mut self, host: &mut dyn Host) {
        let mut gone = Vec::new();
        for step in self.undos.steps.iter_mut().filter(|step| !step.grid) {
            match host.undoable(step.job) {
                Some(undo) => (step.things, step.superseded) = (undo.things, undo.superseded),
                None => gone.push(step.job),
            }
        }
        for job in gone {
            self.undos.steps.retain(|step| step.job != job);
            host.forget(job);
        }
    }

    /// The next press passes over a newer change, because something else
    /// changed the same things since; or that is all there is.
    pub fn undo_superseded(&self) -> bool {
        let next = self.undos.next(0);
        let newer = |job: JobId| next.first().is_none_or(|first| job > *first);
        self.undos.steps.iter().any(|step| step.superseded && newer(step.job))
    }

    /// What the user's Undo button would put back; None: nothing to undo, or
    /// an undo already runs.
    pub fn can_undo(&self) -> Option<NextUndo> {
        if self.undo_runs() {
            return None;
        }
        let next = self.undos.next(0);
        let steps = || next.iter().filter_map(|job| self.undos.get(*job));
        let mut undo = NextUndo {
            tool: steps().next().map(|step| step.tool),
            changes: next.len() as u32,
            things: self.undos.things(&next),
            more: self.undos.presses(0).saturating_sub(1),
            failed: steps().any(|step| step.failed > 0),
        };
        if steps().any(|step| Some(step.tool) != undo.tool) {
            undo.tool = None;
        }
        // the change that runs is stopped by the press: what it did goes first
        let running = self.changing().and_then(|job| match job.state {
            State::Running { done, .. } if done > 0 => Some((job, done)),
            _ => None,
        });
        if let Some((job, done)) = running {
            let with = job.ready.unasked && steps().all(|step| (step.batch, step.approved, step.failed) == (self.undos.batch, false, 0));
            let tool = job.ready.spec.name;
            undo = if with && undo.changes > 0 {
                NextUndo {
                    tool: undo.tool.filter(|same| *same == tool),
                    changes: undo.changes + 1,
                    things: undo.things.saturating_add(done),
                    ..undo
                }
            } else {
                NextUndo {
                    tool: Some(tool),
                    changes: 1,
                    things: done,
                    more: self.undos.presses(0),
                    failed: false,
                }
            };
        }
        (undo.changes > 0).then_some(undo)
    }

    /// The user's own Undo button: no approval to ask, no session needed. It
    /// stops the change that runs, and takes back the request that is shown:
    /// what that one says would no longer be true. Those behind it stay.
    pub fn undo_last(&mut self, host: &mut dyn Host, now: Now) -> Result<JobId, Refusal> {
        if host.facts().rlva_held {
            return Err(Refusal::RlvaHeld);
        }
        self.refresh_undos(host);
        // (a change that runs is stopped first, then what it did goes back)
        let runs = self.changing().is_some_and(|job| job.ready.spec.flags.has(Flag::ReachesGrid));
        if runs || self.undos.reach_grid(&self.undos.next(0)) {
            self.grid.open()?;
        }
        if self.undo_runs() {
            return Err(Refusal::ChangeRunning(None));
        }
        let changes = self.jobs.iter().filter(|job| job.is_change() && job.state.active());
        for change in changes.map(|job| job.id).collect::<Vec<JobId>>() {
            self.cancel_job(host, change, now);
        }
        let group = self.undos.next(0);
        if group.is_empty() {
            return Err(self.undos.none_left(0));
        }
        let id = self.next_job();
        let spec = Builtin::Undo.spec();
        let ready = Ready {
            spec,
            builtin: Some(Builtin::Undo),
            verdict: Verdict {
                approval: None,
                area: None,
            },
            call: ApprovedCall {
                tool: spec.name,
                arguments: json!({}),
                selections: Vec::new(),
                sets: Vec::new(),
                land: None,
                area: None,
                friends_and_places: false,
            },
            need: None,
            unasked: false,
        };
        let mut job = Job::new(id, ready, State::Asking, now);
        job.by_user = true;
        let things = self.undos.things(&group);
        job.actions_left = Some(things);
        job.count = things as usize;
        self.set_undoes(&mut job, group);
        self.undo_next(host, &mut job, now);
        self.keep_job(job);
        Ok(id)
    }

    /// What an undo puts back: for the log, the kind of its next change.
    pub(super) fn set_undoes(&self, job: &mut Job, undoes: Vec<JobId>) {
        let next = undoes.last().and_then(|target| self.undos.tool(*target));
        job.of = next.unwrap_or(job.ready.spec.name);
        job.undoes = undoes;
    }

    /// Goes on with an undo: the next change to put back, or the end.
    pub(super) fn undo_next(&mut self, host: &mut dyn Host, job: &mut Job, now: Now) {
        while let Some(target) = job.undoes.last().copied() {
            if self.undos.get(target).is_none() {
                // taken back in the viewer since: it holds no other back
                job.undoes.pop();
                if job.undoes.is_empty() && job.outputs.is_empty() {
                    self.finish(host, job, State::Failed(Refusal::NothingToUndo), now);
                    return;
                }
                continue;
            }
            match host.undo(job.id, target) {
                Applied::Done(output) => self.undone(host, job, output, now),
                Applied::Refused(why) => {
                    self.undos.failed(Some(&target));
                    self.finish(host, job, State::Failed(why), now);
                    return;
                }
                Applied::Later(spec) => {
                    let total = job.actions_left.unwrap_or(0);
                    start(job, spec, total, now);
                    return;
                }
            }
        }
        let output = Output::List(std::mem::take(&mut job.outputs));
        let mut body = self.job_body(host, &job.ready.call, &output);
        if !job.by_user {
            body["undone"] = json!(std::mem::take(&mut job.undone));
            body["undos_left"] = json!(self.undos.presses(self.session_jobs_from));
        }
        self.finish(host, job, State::Done(body), now);
    }

    /// One change of an undo is put back.
    pub(super) fn undone(&mut self, host: &mut dyn Host, job: &mut Job, output: Output, now: Now) {
        if let Some(target) = job.undoes.pop() {
            let tool = self.undos.tool(target).unwrap_or(job.of);
            self.undos.steps.retain(|step| step.job != target);
            let things = host.changes(job.id);
            let left = host.undone(target);
            let undoes = PutBack {
                job: target,
                left: Some(left),
            };
            job.parts.push(activity::part(tool, Some(undoes), things));
            job.outputs.push(output);
            job.undone
                .push(json!({ "job": target.to_string(), "tool": tool, "left_as_they_are": left }));
            self.record(now, Event::Undone { job: target, left });
        }
    }

    /// A change ended, well or not: what it did can be undone.
    pub(super) fn keep_undo(&mut self, host: &mut dyn Host, job: &Job) {
        if job.ready.builtin.is_some() {
            // an undo stopped on its way: what is left of its changes
            for target in &job.undoes {
                let left = host.undoable(*target);
                if let Some(step) = self.undos.steps.iter_mut().find(|step| step.job == *target) {
                    step.things = left.map_or(0, |undo| undo.things);
                }
            }
            for gone in self.undos.steps.extract_if(.., |step| step.things == 0) {
                host.forget(gone.job);
            }
            return;
        }
        let Some(undo) = host.undoable(job.id) else { return };
        for old in self.undos.keep(job, undo) {
            host.forget(old);
        }
    }
}
