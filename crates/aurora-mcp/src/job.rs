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

/// Proof that a local change can be undone: the tool keeps what the undo
/// needs under the job's id, and says so with this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Undoable;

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
    Done {
        output: Output,
        /// Required of a tool that changes local data.
        undo: Option<Undoable>,
    },
    Failed(Refusal),
}

/// What a job may use during one step.
pub struct Tick<'a> {
    pub(crate) grid: Option<&'a mut GridBudget>,
    pub(crate) taken: bool,
    now: Now,
}

impl<'a> Tick<'a> {
    pub(crate) fn new(grid: Option<&'a mut GridBudget>, now: Now) -> Tick<'a> {
        Tick { grid, taken: false, now }
    }

    pub fn now(&self) -> Now {
        self.now
    }

    /// The right to send one action, when it is time: one a step at most,
    /// and only for a tool that says it reaches the grid.
    pub fn grid_token(&mut self) -> Option<GridToken> {
        if self.taken {
            return None;
        }
        let token = self.grid.as_mut()?.action(self.now)?;
        self.taken = true;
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

    pub fn active(&self) -> bool {
        matches!(self, State::Asking | State::Running { .. })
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
            State::Failed(why) => {
                report["reason"] = json!(why.code());
                report["message"] = json!(why.message());
            }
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
        let mut tick = Tick::new(Some(&mut budget), now);
        assert!(tick.grid_token().is_some());
        assert!(tick.grid_token().is_none());
        assert_eq!(budget.daily().actions, 1);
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
