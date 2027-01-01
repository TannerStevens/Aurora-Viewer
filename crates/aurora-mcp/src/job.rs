//! Work that outlives its request: what waits for the user, and what runs a
//! little at each frame. The core drives it, so that Stop, the time limits
//! and the pauses do not depend on the tool.

use crate::Now;
use crate::Refusal;
use crate::budget::{GridBudget, GridToken};
use crate::output::Output;
use serde_json::{Value, json};
use std::time::Duration;

/// The longest a job may run, whatever it asks for.
pub const MAX_RUN: Duration = Duration::from_secs(60 * 60);
/// The jobs running or waiting for the user, at once.
pub const MAX_ACTIVE: usize = 4;
/// The requests waiting behind the one shown, or behind the change that runs.
pub const MAX_QUEUED: usize = 8;
/// The finished jobs whose result can still be read.
pub const MAX_KEPT: usize = 16;

/// The number of a job. Its text is `j` and the number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(pub u64);

impl std::fmt::Display for JobId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "j{}", self.0)
    }
}

/// What a tool says of the work it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobSpec {
    /// The time it may run, pauses not counted; [`MAX_RUN`] at most.
    pub timeout: Duration,
}

/// Proof that a change can be undone: the tool keeps what the undo needs under
/// the job's id, and says so with this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Undoable {
    /// What putting it back would change, at most.
    pub things: u32,
    /// Something else changed the same data since, and is not the link's to
    /// take back: an undo would leave all of it as it is, for now.
    pub superseded: bool,
}

/// One step of a job.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Working {
        done: u32,
        total: u32,
    },
    /// An action was sent and the region has not answered yet: no other is
    /// sent, by any job, until this one says something else.
    InFlight {
        done: u32,
        total: u32,
    },
    Done(Output),
    Failed(Refusal),
}

/// What a job may use during one step.
pub struct Tick<'a> {
    grid: Option<(&'a mut GridBudget, Sends)>,
    /// The things it was given the right to change.
    pub(crate) taken: u32,
    now: Now,
}

/// What a job may send now.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sends {
    /// Others see it: one action at a time, counted for the day.
    pub visible: bool,
    /// What is left of what the job may do.
    pub left: u32,
}

impl<'a> Tick<'a> {
    pub(crate) fn new(grid: Option<(&'a mut GridBudget, Sends)>, now: Now) -> Tick<'a> {
        Tick { grid, taken: 0, now }
    }

    pub fn now(&self) -> Now {
        self.now
    }

    /// The right to send one action others see, when it is time: one a step
    /// at most, and only for a tool that says it reaches the grid.
    pub fn grid_token(&mut self) -> Option<GridToken> {
        self.take(true, 1)
    }

    /// The right to change `things` of the user's own that nobody else sees,
    /// [`crate::budget::CHUNK`] at most, in one go.
    pub fn grid_chunk(&mut self, things: u32) -> Option<GridToken> {
        self.take(false, things)
    }

    fn take(&mut self, visible: bool, things: u32) -> Option<GridToken> {
        let (grid, sends) = self.grid.as_mut()?;
        if self.taken > 0 || sends.visible != visible || things > sends.left {
            return None;
        }
        let token = if visible {
            grid.action(self.now)?
        } else {
            grid.chunk(things, self.now)?
        };
        self.taken = token.things();
        Some(token)
    }
}

/// Why a job waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pause {
    Rlva,
    Away,
    /// The region refused an action.
    Grid,
}

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    /// Waits for its turn, as its arguments only: what it would do is worked
    /// out when its turn comes.
    Queued,
    /// Waits for the user's answer.
    Asking,
    Running {
        done: u32,
        total: u32,
        paused: Option<Pause>,
    },
    /// With what the client gets.
    Done(Value),
    Failed(Refusal),
    Declined,
    Expired,
    Cancelled,
    TimedOut,
}

impl State {
    pub fn name(&self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Asking => "waiting_for_the_user",
            State::Running { paused: None, .. } => "running",
            State::Running { paused: Some(_), .. } => "paused",
            State::Done(_) => "done",
            State::Failed(_) => "failed",
            State::Declined => "declined",
            State::Expired => "expired",
            State::Cancelled => "cancelled",
            State::TimedOut => "timed_out",
        }
    }

    /// Asked about, or running: its turn has come.
    pub fn active(&self) -> bool {
        matches!(self, State::Asking | State::Running { .. })
    }

    /// Nothing more will become of it.
    pub fn over(&self) -> bool {
        !self.active() && *self != State::Queued
    }

    /// What `job_status` answers.
    pub(crate) fn report(&self, id: JobId) -> Value {
        let mut report = json!({ "job": id.to_string(), "state": self.name() });
        match self {
            State::Running { done, total, paused } => {
                report["done"] = json!(done);
                report["total"] = json!(total);
                if let Some(pause) = paused {
                    report["paused_by"] = json!(match pause {
                        Pause::Rlva => "rlva",
                        Pause::Away => "user_away",
                        Pause::Grid => "region_refused",
                    });
                }
            }
            State::Done(result) => report["result"] = result.clone(),
            State::Failed(why) => why.write("reason", &mut report),
            _ => {}
        }
        report
    }
}

/// The time a job has run, its pauses left out.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Running {
    limit: Duration,
    ran: Duration,
    last: Now,
}

impl Running {
    pub fn new(spec: JobSpec, now: Now) -> Running {
        Running {
            limit: spec.timeout.min(MAX_RUN),
            ran: Duration::ZERO,
            last: now,
        }
    }

    /// Whether it is over its time.
    pub fn advance(&mut self, now: Now, paused: bool) -> bool {
        let passed = now.instant.saturating_duration_since(self.last.instant);
        self.last = now;
        if !paused {
            self.ran += passed;
        }
        self.ran >= self.limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::{Daily, Limits};
    use std::time::Instant;

    #[test]
    fn a_step_sends_one_action_and_only_a_grid_tool() {
        let now = Now {
            instant: Instant::now(),
            unix: 0,
        };
        assert!(Tick::new(None, now).grid_token().is_none());
        let fast = Limits {
            actions_per_second: 1e9,
            ..Limits::default()
        };
        let mut budget = GridBudget::new(fast, Daily::default(), now);
        let visible = Sends { visible: true, left: 9 };
        let mut tick = Tick::new(Some((&mut budget, visible)), now);
        assert!(tick.grid_chunk(1).is_none(), "what others see is counted as such");
        assert!(tick.grid_token().is_some());
        assert!(tick.grid_token().is_none());
        assert_eq!(budget.daily().actions, 1);
        let own = Sends { visible: false, left: 9 };
        let mut tick = Tick::new(Some((&mut budget, own)), now);
        assert!(tick.grid_token().is_none());
        assert!(tick.grid_chunk(10).is_none(), "more than it may do");
        assert!(tick.grid_chunk(9).is_some() && tick.grid_chunk(1).is_none());
        assert_eq!((tick.taken, budget.daily().actions), (9, 1));
    }

    #[test]
    fn a_pause_does_not_count_and_no_job_is_endless() {
        let start = Instant::now();
        let at = |seconds| Now {
            instant: start + Duration::from_secs(seconds),
            unix: 0,
        };
        let spec = JobSpec {
            timeout: Duration::from_secs(10),
        };
        let mut running = Running::new(spec, at(0));
        assert!(!running.advance(at(9), false));
        assert!(!running.advance(at(500), true));
        assert!(running.advance(at(501), false));
        let forever = JobSpec { timeout: Duration::MAX };
        assert!(Running::new(forever, at(0)).advance(at(3600), false));
    }
}
