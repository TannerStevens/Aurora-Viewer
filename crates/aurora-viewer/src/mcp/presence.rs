//! Whether somebody is at the computer: nothing an assistant asks changes
//! anything while the user is away (docs/AGENT_LINK.md).
//!
//! It is the time since the last key or mouse input to the whole computer,
//! not to the viewer: the user may well be in the assistant's window. Read on
//! Windows only for now; elsewhere it is not known, which refuses changes.

use aurora_mcp::policy::Attended;
use std::time::Duration;

/// Without any input for longer than this, the user is away.
const AWAY: Duration = Duration::from_secs(10 * 60);

/// `AURORA_DEMO_AGENT_PRESENT`, in the demo only: a run without anybody at
/// the computer.
pub fn attended(demo: bool) -> Attended {
    let forced = demo.then(|| std::env::var("AURORA_DEMO_AGENT_PRESENT").ok()).flatten();
    match forced.as_deref() {
        Some("1") => Attended::Present,
        Some("0") => Attended::Away,
        _ => judge(idle()),
    }
}

fn judge(idle: Option<Duration>) -> Attended {
    match idle {
        None => Attended::Unknown,
        Some(idle) if idle > AWAY => Attended::Away,
        Some(_) => Attended::Present,
    }
}

/// Between two readings of a clock that counts milliseconds and starts again
/// at 0 every 49.7 days.
#[cfg(any(windows, test))]
fn between(last: u32, now: u32) -> Duration {
    Duration::from_millis(u64::from(now.wrapping_sub(last)))
}

#[cfg(windows)]
fn idle() -> Option<Duration> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `last` is a valid LASTINPUTINFO with its size set, as the call
    // asks, and lives through it.
    if unsafe { GetLastInputInfo(&mut last) } == 0 {
        return None;
    }
    // the clock is read after the input: an input in between makes the time
    // shorter, never negative
    // SAFETY: takes nothing and only reads the clock.
    Some(between(last.dwTime, unsafe { GetTickCount() }))
}

#[cfg(not(windows))]
fn idle() -> Option<Duration> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_minutes_without_input_is_away() {
        assert_eq!(judge(Some(Duration::ZERO)), Attended::Present);
        assert_eq!(judge(Some(AWAY)), Attended::Present);
        assert_eq!(judge(Some(AWAY + Duration::from_millis(1))), Attended::Away);
        assert_eq!(judge(None), Attended::Unknown, "not known is not present");
    }

    #[test]
    fn the_clock_starts_again() {
        assert_eq!(between(1_000, 61_000), Duration::from_secs(60));
        assert_eq!(between(u32::MAX - 499, 500), Duration::from_secs(1));
    }
}
