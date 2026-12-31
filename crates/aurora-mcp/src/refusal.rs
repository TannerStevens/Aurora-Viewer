//! Why a call was refused: one closed list, with a stable code for the
//! client and a sentence for the model that reads it. These texts go to the
//! assistant, not to the interface: the viewer translates by variant when it
//! shows one to the user.

/// Why a call, a job or a registration did not go through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// No session, or the user has ended it.
    NoSession,
    /// One assistant at a time: another one has the session, or is asked
    /// about.
    SessionBusy,
    /// The user picked another assistant.
    UserSwitched,
    UserDisconnected,
    /// The user refused the connection.
    ConnectionRefused,
    /// The user did not answer the request to connect in time.
    ConnectionExpired,
    UnknownTool,
    /// What is wrong with the arguments; never quotes them.
    BadArguments(&'static str),
    RateLimited,
    /// Pictures were asked for a moment ago.
    LooksTooSoon,
    /// An RLVa restriction is held: the link refuses every tool.
    RlvaHeld,
    RunsScripts,
    CostsMoney,
    ScopeNotGranted,
    WorldReadOff,
    /// Nobody has used the computer for a while, or it cannot be told.
    Away,
    NotInWorld,
    NoBuildArea,
    /// The build area is somewhere else, or no longer valid.
    BuildAreaInvalid,
    OutsideBuildArea,
    NoBuildRight,
    /// Some of the land could not be looked up in time.
    LandUnresolved,
    /// A result set that expired, was dropped or never existed.
    UnknownSet,
    WrongKind,
    TooManyIds,
    DailyBudget,
    /// The simulator refused something: grid actions wait.
    GridPaused,
    TooManyObjects,
    /// A plan others would see, without a preview to approve.
    NoPreview,
    /// A local change that came back without its undo.
    NoUndo,
    /// Another request already waits for the user.
    ApprovalPending,
    TooManyJobs,
    /// One change at a time.
    ChangeRunning,
    UnknownJob,
    NothingToUndo,
    /// Only by going over what someone else changed since.
    ChangedSince,
    /// The change would change nothing.
    NothingToChange,
    /// The user took back the choice a change ran under.
    ChoiceTakenBack,
    /// A reason of the tool's own.
    Tool(&'static str),
}

impl Refusal {
    /// A name that does not change, for the client.
    pub fn code(self) -> &'static str {
        match self {
            Refusal::NoSession => "no_session",
            Refusal::SessionBusy => "session_busy",
            Refusal::UserSwitched => "user_switched",
            Refusal::UserDisconnected => "user_disconnected",
            Refusal::ConnectionRefused => "connection_refused",
            Refusal::ConnectionExpired => "connection_expired",
            Refusal::UnknownTool => "unknown_tool",
            Refusal::BadArguments(_) => "bad_arguments",
            Refusal::RateLimited => "rate_limited",
            Refusal::LooksTooSoon => "pictures_too_soon",
            Refusal::RlvaHeld => "rlva_restricted",
            Refusal::RunsScripts => "runs_scripts",
            Refusal::CostsMoney => "costs_money",
            Refusal::ScopeNotGranted => "scope_not_granted",
            Refusal::WorldReadOff => "world_read_off",
            Refusal::Away => "user_away",
            Refusal::NotInWorld => "not_in_world",
            Refusal::NoBuildArea => "no_build_area",
            Refusal::BuildAreaInvalid => "build_area_invalid",
            Refusal::OutsideBuildArea => "outside_build_area",
            Refusal::NoBuildRight => "no_build_right",
            Refusal::LandUnresolved => "land_unresolved",
            Refusal::UnknownSet => "unknown_set",
            Refusal::WrongKind => "wrong_kind",
            Refusal::TooManyIds => "too_many_ids",
            Refusal::DailyBudget => "daily_budget",
            Refusal::GridPaused => "grid_paused",
            Refusal::TooManyObjects => "too_many_objects",
            Refusal::NoPreview => "no_preview",
            Refusal::NoUndo => "no_undo",
            Refusal::ApprovalPending => "approval_pending",
            Refusal::TooManyJobs => "too_many_jobs",
            Refusal::ChangeRunning => "change_running",
            Refusal::UnknownJob => "unknown_job",
            Refusal::NothingToUndo => "nothing_to_undo",
            Refusal::ChangedSince => "changed_since",
            Refusal::NothingToChange => "nothing_to_change",
            Refusal::ChoiceTakenBack => "choice_taken_back",
            Refusal::Tool(_) => "tool_refused",
        }
    }

    /// A sentence for the assistant.
    pub fn message(self) -> &'static str {
        match self {
            Refusal::NoSession => "No session is open.",
            Refusal::SessionBusy => {
                "The viewer listens to another assistant. To use this one instead, the user has to pick it in the viewer's \
AI assistant window (Advanced, AI assistant). Ask them, then call again."
            }
            Refusal::UserSwitched => {
                "The user switched to another assistant. Do not call again unless they ask: \
they can pick this one again in the viewer's AI assistant window (Advanced, AI assistant)."
            }
            Refusal::UserDisconnected => "The user disconnected this assistant. Do not call again unless they ask.",
            Refusal::ConnectionRefused => "The user refused the connection. Do not call again unless they ask.",
            Refusal::ConnectionExpired => {
                "The user did not answer the request to connect, so it is declined. Ask them whether they want it, then call again."
            }
            Refusal::UnknownTool => {
                "The viewer has no tool of that name. If the viewer was updated since this assistant started, \
the user has to restart the assistant."
            }
            Refusal::BadArguments(what) | Refusal::Tool(what) => what,
            Refusal::RateLimited => "Too many requests: wait a moment.",
            Refusal::LooksTooSoon => "Pictures can be asked for once every 10 seconds: ask for all the angles you need in one call.",
            Refusal::RlvaHeld => "The user is under an RLVa restriction: no tool runs while it holds.",
            Refusal::RunsScripts => "No tool that writes, compiles, resets or starts scripts is allowed.",
            Refusal::CostsMoney => "Nothing that costs money is allowed.",
            Refusal::ScopeNotGranted => "The user has not granted this group of tools.",
            Refusal::WorldReadOff => "The user has not turned on reading the world for this session.",
            Refusal::Away => {
                "The user is away from the computer, or the viewer cannot tell: nothing is changed, and no picture taken, without them."
            }
            Refusal::NotInWorld => "The user is not in the world.",
            Refusal::NoBuildArea => "The user has not drawn a build area.",
            Refusal::BuildAreaInvalid => "The build area is not valid at the moment.",
            Refusal::OutsideBuildArea => "That is outside the build area.",
            Refusal::NoBuildRight => "The user may not build there.",
            Refusal::LandUnresolved => "The land there could not be looked up in time: try again.",
            Refusal::UnknownSet => "That result set does not exist any more: search again.",
            Refusal::WrongKind => "This tool does not take that kind of thing.",
            Refusal::TooManyIds => "Too many ids at once.",
            Refusal::DailyBudget => "The budget of the day is spent.",
            Refusal::GridPaused => "The region refused an action: the queue is paused.",
            Refusal::TooManyObjects => "That would be more objects than allowed here.",
            Refusal::NoPreview => "The plan has no preview the user could approve.",
            Refusal::NoUndo => "The change came back without a way to undo it.",
            Refusal::ApprovalPending => "Another request already waits for the user's answer.",
            Refusal::TooManyJobs => "Too many jobs are running.",
            Refusal::ChangeRunning => "Another change is still running: wait for its job to end.",
            Refusal::UnknownJob => "There is no job of that id.",
            Refusal::NothingToUndo => "There is nothing to undo.",
            Refusal::ChangedSince => {
                "Something else changed the same things after your last change: it can no longer be undone here. \
activity_log tells what it did, so that you can put it back with the other tools."
            }
            Refusal::NothingToChange => "That would change nothing: everything is there already, or may not be changed.",
            Refusal::ChoiceTakenBack => "The user no longer lets small changes run without asking: the work stopped.",
        }
    }
}
