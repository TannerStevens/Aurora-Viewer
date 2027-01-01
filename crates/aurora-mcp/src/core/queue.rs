//! The requests that wait for their turn. The user reads one at a time, and
//! nothing changes while they read: a change, or a picture, that comes
//! meanwhile waits behind the one shown or the change that runs, as its
//! arguments only. What it would do is worked out when its turn comes, so what
//! the user reads is true then; one that cannot be done any more fails then.

use super::{Core, Host, Job, Kind, Ready, Reply, look_inside_again};
use crate::audit::{Answer, Event};
use crate::job::{JobId, MAX_QUEUED, State};
use crate::spec::Flag;
use crate::{Now, Refusal};

impl Core {
    /// The requests behind the one the user reads, or behind the change that
    /// runs.
    pub fn queued(&self) -> usize {
        self.jobs.iter().filter(|job| job.state == State::Queued).count()
    }

    /// A request is shown, or a change runs: no other may be.
    fn occupied(&self) -> bool {
        self.changing().is_some() || self.jobs.iter().any(|job| job.state == State::Asking)
    }

    /// Whether a new request has to wait for its turn.
    pub(super) fn busy(&self) -> bool {
        self.occupied() || self.queued() > 0
    }

    /// What a new request waits for, when it is the assistant's to follow:
    /// the user's own undo is not.
    pub(super) fn first_in_line(&self) -> Option<JobId> {
        let holds = |job: &&Job| !job.by_user && !job.state.over() && (job.is_change() || !matches!(job.state, State::Running { .. }));
        self.jobs.iter().find(holds).map(|job| job.id)
    }

    /// Where a job stands in the queue: 1 is the next one.
    pub(super) fn position(&self, id: JobId) -> Option<usize> {
        let mut queued = self.jobs.iter().filter(|job| job.state == State::Queued);
        queued.position(|job| job.id == id).map(|at| at + 1)
    }

    pub(super) fn queue(&mut self, ready: Ready, now: Now) -> Result<Reply, Refusal> {
        if self.queued() >= MAX_QUEUED {
            return Err(Refusal::ApprovalPending(self.first_in_line().unwrap_or(JobId(self.last_job))));
        }
        let (id, tool) = (self.next_job(), ready.spec.name);
        let mut job = Job::new(id, ready, State::Queued, now);
        job.count = job.ready.call.selections.iter().map(|selection| selection.ids.len()).sum();
        self.record(now, Event::Queued { job: id, tool });
        self.keep_job(job);
        Ok(Reply::Queued(id, self.queued()))
    }

    /// Once a frame: the next request, when its turn has come. One a frame:
    /// working it out takes time.
    pub(super) fn advance_queue(&mut self, host: &mut dyn Host, now: Now) {
        let Some(at) = self.jobs.iter().position(|job| job.state == State::Queued) else {
            return;
        };
        if self.occupied() || self.room_for_a_job().is_err() {
            return;
        }
        // (a picture asked for too soon waits a little more, rather than fail)
        if self.jobs[at].ready.spec.flags.has(Flag::SendsImage) && !self.looks.has(now.instant) {
            return;
        }
        let mut job = self.jobs.remove(at);
        // time has passed: the rules again
        let kind = job.ready.verdict.approval.unwrap_or(Kind::Batch);
        let planned = self
            .recheck(host, &mut job.ready)
            .and_then(|()| look_inside_again(&mut job.ready.call, host))
            .and_then(|()| self.plan(host, &mut job, kind, now));
        if let Err(why) = planned {
            self.finish(host, &mut job, State::Failed(why), now);
        }
        self.jobs.insert(at, job);
    }

    /// The user declines the request shown and all those behind it.
    pub fn decline_all(&mut self, host: &mut dyn Host, now: Now) {
        let waits = |job: &&Job| matches!(job.state, State::Asking | State::Queued);
        let waiting: Vec<(JobId, bool)> = self
            .jobs
            .iter()
            .filter(waits)
            .map(|job| (job.id, job.state == State::Asking))
            .collect();
        for (job, shown) in waiting {
            if shown {
                self.answer(host, job, false, now);
            } else {
                let answer = Answer::Declined;
                self.record(now, Event::Answered { job, answer });
                self.stop(host, job, State::Declined, now);
            }
        }
    }
}
