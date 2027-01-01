//! What happened, for the log on this PC: the only place where the user can
//! see exactly what left it. The core makes the records; the viewer writes,
//! rotates, shows and deletes them.

use crate::Refusal;
use crate::job::JobId;
use crate::output::Picture;

/// How a session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The client went away.
    Disconnected,
    /// The user pressed Stop.
    Stopped,
    /// The user refused the connection.
    Refused,
    /// The link was turned off, or the viewer logs out or quits.
    Off,
    /// The user left the request to connect without an answer.
    Expired,
    /// The user picked another assistant.
    Replaced,
}

/// How the user, or the time, answered a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Approved,
    Declined,
    Expired,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Connected {
        /// The client's own words, on one line.
        client: String,
    },
    Accepted,
    /// Another assistant asked while one had the session, for the first time.
    Waits {
        client: String,
    },
    /// A choice of the user for this session ("world_read"…).
    Choice {
        name: &'static str,
        on: bool,
    },
    Called {
        tool: String,
        /// What the client asked, cut at [`MAX_ARGUMENTS`] bytes.
        arguments: String,
    },
    /// What left the PC, whole.
    Sent {
        tool: String,
        body: String,
        /// The pictures sent with it, in the order they were sent.
        pictures: Vec<Picture>,
    },
    Refused {
        tool: String,
        why: Refusal,
    },
    Asked {
        job: JobId,
        tool: &'static str,
        count: usize,
    },
    /// A small change that ran without asking, as the user chose.
    Unasked {
        job: JobId,
        tool: &'static str,
        /// What it took of the changes that may run so.
        cost: u32,
        /// The names the assistant gave to what it makes: no request showed
        /// them.
        names: Vec<String>,
    },
    /// It waits behind the request shown, or the change that runs.
    Queued {
        job: JobId,
        tool: &'static str,
    },
    Answered {
        job: JobId,
        answer: Answer,
    },
    JobEnded {
        job: JobId,
        state: &'static str,
        /// Why it failed.
        why: Option<Refusal>,
    },
    /// A change was put back, by the user or as they approved.
    Undone {
        job: JobId,
        /// The things left where they are: changed again since.
        left: u32,
    },
    Ended(End),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// Seconds since 1970, UTC.
    pub unix: u64,
    pub event: Event,
}

/// The arguments kept in a record.
pub const MAX_ARGUMENTS: usize = 16 * 1024;

/// `text` cut at `max` bytes, on a character.
pub(crate) fn cut(text: String, max: usize) -> String {
    match text
        .char_indices()
        .map(|(at, c)| at + c.len_utf8())
        .take_while(|end| *end <= max)
        .last()
    {
        Some(end) if end < text.len() => text[..end].to_owned(),
        _ if text.len() > max => String::new(),
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_cut_on_a_character() {
        assert_eq!(cut("abc".into(), 3), "abc");
        assert_eq!(cut("abcd".into(), 3), "abc");
        assert_eq!(cut("éé".into(), 3), "é");
        assert_eq!(cut("é".into(), 1), "");
        assert_eq!(cut(String::new(), 0), "");
    }
}
