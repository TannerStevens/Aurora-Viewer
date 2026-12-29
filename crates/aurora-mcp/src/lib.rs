//! Agent Link: the rules of the MCP server that lets the user's own AI
//! assistant ask the viewer things and propose a narrow set of actions
//! (docs/AGENT_LINK.md, Aurora's own: no reference viewer has one).
//!
//! This crate is the part that must not depend on the care of each tool: what
//! a tool declares (`spec`), whether a call may run (`policy`, `land`,
//! `area`), what was granted (`session`), how much (`budget`), what the human
//! is asked (`approval`), each thing a change is about and where it goes
//! (`diff`), what leaves the PC (`output`, `audit`), what the
//! changes did (`history`), and the work that lasts (`job`). `core` ties them together and calls the viewer
//! through one trait object, [`Host`].
//!
//! It opens no socket, reads no file, knows no type of the viewer and starts
//! no thread: the time is given to it, and the viewer calls it once a frame.

pub mod approval;
pub mod area;
pub mod audit;
pub mod budget;
pub mod core;
pub mod diff;
pub mod history;
pub mod job;
pub mod land;
pub mod output;
pub mod policy;
pub mod refusal;
pub mod result_set;
pub mod session;
pub mod spec;

pub use crate::core::{Applied, ApprovedCall, CallResult, Core, Host, Reply, RequestId};
pub use refusal::Refusal;
pub use spec::ToolSpec;

use std::time::Instant;

/// The time of a call: a clock that only goes forward for the delays, and
/// the seconds since 1970 (UTC) for the budgets of a day and the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    pub instant: Instant,
    pub unix: u64,
}

impl Now {
    /// Days since 1970, UTC.
    pub fn day(&self) -> u64 {
        self.unix / 86_400
    }
}

/// A short text shown on one line: no control character and none that
/// reorders or hides what surrounds it, at most `max` characters.
pub fn one_line(text: &str, max: usize) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{61c}')
        })
        .take(max)
        .collect()
}
