//! The windows of Agent Link (docs/AGENT_LINK.md): what the user reads
//! before the first use, the request of an assistant to connect, what it may
//! see, what it asks to change, and what it did. Aurora's own: no reference
//! viewer has it.
//!
//! What lets an assistant in, or lets it change something, is accepted with
//! the mouse button only, and not in the moment the request appears: never
//! by a key, an Enter meant for something else, or a click already on its way.

use crate::theme::Palette;
use crate::ui::widgets::{self, ActionKind, Floater};
use aurora_i18n::tr;
use aurora_mcp::Refusal;
use aurora_mcp::approval::{Kind, Line, Outline, Prompt, Shown};
use aurora_mcp::audit::{Answer, End, Event, Record};
use aurora_mcp::budget::SOFT_CAP;
use aurora_mcp::core::{ConnectionId, NextUndo, Waiting};
use aurora_mcp::diff::Place;
use aurora_mcp::job::JobId;
use aurora_mcp::output::{Picture, Thumbnail};
use aurora_mcp::refusal::MissingSet;
use aurora_mcp::session::Choice;
use egui::{RichText, Vec2};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const WINDOW: &str = "agent_link";
/// The assistant, wherever the interface names it.
pub const ICON: &str = "robot";
/// How long a request is on screen before it can be accepted.
const SETTLE: Duration = Duration::from_millis(700);
/// The same for one that comes on the heels of another: it stands where the
/// last one stood, and a second click may still be meant for that one.
const SETTLE_AGAIN: Duration = Duration::from_millis(1500);
/// How soon after an answer a request is such a one: an assistant works a
/// while between two changes, and the user is still at the first.
const ON_THE_HEELS: Duration = Duration::from_secs(60);
const BUTTON: Vec2 = Vec2::new(0.0, 26.0);
/// The side of a picture in the activity: five are in a row.
const PICTURE: f32 = 72.0;
/// The height of a list opened in a request, which scrolls past it.
const LIST: f32 = 140.0;
/// The height of the list of the assistants that wait: two and a half, so
/// that a third one shows.
const WAITING: f32 = 76.0;
/// The least height of the activity's list.
const ACTIVITY: f32 = 60.0;
/// The height kept under what a request would change, before the first frame
/// has measured it: the buttons, Undo and the start of the activity.
const UNDER_REQUEST: f32 = 210.0;

/// One line of the activity.
#[derive(Debug, PartialEq)]
pub struct Row {
    unix: u64,
    icon: &'static str,
    text: String,
    refused: bool,
    /// What the assistant was shown, the same pixels, smaller.
    pictures: Vec<Seen>,
}

/// A picture sent to the assistant.
struct Seen {
    name: &'static str,
    thumbnail: Thumbnail,
    /// Made the first time it is on screen.
    texture: std::cell::OnceCell<egui::TextureHandle>,
}

impl From<&Picture> for Seen {
    fn from(picture: &Picture) -> Seen {
        Seen {
            name: picture.name(),
            thumbnail: picture.thumbnail().clone(),
            texture: std::cell::OnceCell::new(),
        }
    }
}

impl PartialEq for Seen {
    fn eq(&self, other: &Seen) -> bool {
        self.name == other.name && self.thumbnail == other.thumbnail
    }
}

impl std::fmt::Debug for Seen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Seen({})", self.name)
    }
}

/// The newest `most` pictures stay in the activity, whose newest row is the
/// first.
pub fn keep_newest_pictures(activity: &mut VecDeque<Row>, most: usize) {
    let mut left = most;
    for row in activity {
        row.pictures.truncate(left);
        left -= row.pictures.len();
    }
}

impl From<&Record> for Row {
    fn from(record: &Record) -> Row {
        let (icon, text, refused) = match &record.event {
            Event::Connected { client } => ("plug-connected", tr!("agent-link-log-connected", client = client.clone()), false),
            Event::Accepted => ("check", tr!("agent-link-log-accepted").to_owned(), false),
            Event::Waits { client } => (ICON, tr!("agent-link-log-waits", client = client.clone()), false),
            Event::Choice { name, on } => {
                let label = choice_label(name);
                let text = if *on {
                    tr!("agent-link-log-choice-on", choice = label)
                } else {
                    tr!("agent-link-log-choice-off", choice = label)
                };
                ("adjustments-horizontal-filled", text, false)
            }
            Event::Called { tool, .. } => ("arrow-right", tr!("agent-link-log-called", tool = tool.clone()), false),
            Event::Sent { tool, body, .. } => {
                let size = (body.len() as f64 / 1024.0).max(0.1);
                (
                    "arrow-left",
                    tr!("agent-link-log-sent", tool = tool.clone(), size = format!("{size:.1}")),
                    false,
                )
            }
            Event::Refused { tool, why } => (
                "ban",
                tr!("agent-link-log-viewer-refused", tool = tool.clone(), reason = reason_of(*why)),
                true,
            ),
            Event::Queued { tool, .. } => ("hourglass-filled", tr!("agent-link-log-queued", tool = *tool), false),
            Event::Asked { tool, count, .. } => (
                "help-circle-filled",
                tr!("agent-link-log-request", tool = *tool, count = *count as i64),
                false,
            ),
            Event::Unasked { tool, cost, names, .. } => {
                let count = i64::from(*cost);
                let text = if names.is_empty() {
                    tr!("agent-link-log-unasked", tool = *tool, count = count)
                } else {
                    // no request showed them: they are read here
                    let quoted: Vec<String> = names.iter().map(|name| tr!("agent-link-quoted", text = name.clone())).collect();
                    tr!(
                        "agent-link-log-unasked-names",
                        tool = *tool,
                        count = count,
                        names = quoted.join(" ")
                    )
                };
                ("check", text, false)
            }
            Event::Answered { answer, .. } => match answer {
                Answer::Approved => ("check", tr!("agent-link-log-request-approved").to_owned(), false),
                Answer::Declined => ("x", tr!("agent-link-log-request-declined").to_owned(), true),
                Answer::Expired => ("clock-filled", tr!("agent-link-log-request-unanswered").to_owned(), true),
            },
            Event::JobEnded { why: Some(why), .. } => ("ban", tr!("agent-link-log-job-refused", reason = reason_of(*why)), true),
            Event::JobEnded { state, .. } => match *state {
                "cancelled" => ("x", tr!("agent-link-log-job-cancelled").to_owned(), false),
                "timed_out" => ("clock-filled", tr!("agent-link-log-job-too-long").to_owned(), true),
                _ => ("circle-check-filled", tr!("agent-link-log-job-done").to_owned(), false),
            },
            Event::Undone { left: 0, .. } => ("arrow-back-up", tr!("agent-link-log-put-back").to_owned(), false),
            Event::Undone { left, .. } => (
                "arrow-back-up",
                tr!("agent-link-log-put-back-except", count = i64::from(*left)),
                false,
            ),
            Event::Ended(why) => {
                let text = match why {
                    End::Disconnected => tr!("agent-link-log-disconnected"),
                    End::Stopped => tr!("agent-link-log-stopped"),
                    End::Refused => tr!("agent-link-log-turned-away"),
                    End::Off => tr!("agent-link-log-off"),
                    End::Expired => tr!("agent-link-log-expired"),
                    End::Replaced => tr!("agent-link-log-replaced"),
                };
                ("unlink", text.to_owned(), false)
            }
        };
        let pictures = match &record.event {
            Event::Sent { pictures, .. } => pictures.iter().map(Seen::from).collect(),
            _ => Vec::new(),
        };
        Row {
            unix: record.unix,
            icon,
            text,
            refused,
            pictures,
        }
    }
}

impl Row {
    /// Whether the window tells it: the answer to a request is a line of its
    /// own, and says already that the request is over.
    pub fn is_shown(event: &Event) -> bool {
        let answered = |state: &str| matches!(state, "declined" | "expired");
        !matches!(event, Event::JobEnded { state, .. } if answered(state))
    }
}

/// Why the viewer refused something, for the user. The log file has the
/// sentence the assistant got.
fn reason_of(why: Refusal) -> &'static str {
    match why {
        Refusal::NoSession
        | Refusal::SessionBusy
        | Refusal::UserSwitched
        | Refusal::UserDisconnected
        | Refusal::ConnectionRefused
        | Refusal::ConnectionExpired => tr!("agent-link-why-not-connected"),
        Refusal::UnknownTool | Refusal::BadArguments(_) | Refusal::BadNode(..) | Refusal::WrongKind | Refusal::UnknownJob => {
            tr!("agent-link-why-bad-call")
        }
        Refusal::RateLimited | Refusal::LooksTooSoon => tr!("agent-link-why-too-often"),
        Refusal::RlvaHeld => tr!("agent-link-why-rlva"),
        Refusal::RunsScripts | Refusal::CostsMoney => tr!("agent-link-why-never"),
        Refusal::ScopeNotGranted | Refusal::WorldReadOff | Refusal::ChoiceTakenBack => tr!("agent-link-why-not-allowed"),
        Refusal::Away => tr!("agent-link-why-away"),
        Refusal::NotInWorld => tr!("agent-link-why-not-in-world"),
        Refusal::NoBuildArea | Refusal::BuildAreaInvalid | Refusal::OutsideBuildArea => tr!("agent-link-why-build-area"),
        Refusal::NoBuildRight | Refusal::LandUnresolved => tr!("agent-link-why-land"),
        Refusal::UnknownSet(MissingSet::Gone(_)) => tr!("agent-link-why-no-set"),
        Refusal::UnknownSet(_) => tr!("agent-link-why-no-such-set"),
        Refusal::TooManyIds | Refusal::TooManyObjects => tr!("agent-link-why-too-many"),
        Refusal::DailyBudget => tr!("agent-link-why-daily"),
        Refusal::GridPaused => tr!("agent-link-why-region"),
        Refusal::NoPreview | Refusal::NoUndo => tr!("agent-link-why-no-undo"),
        Refusal::ApprovalPending(_) => tr!("agent-link-why-queue-full"),
        Refusal::TooManyJobs => tr!("agent-link-why-busy"),
        Refusal::ChangeRunning(_) => tr!("agent-link-why-change-first"),
        Refusal::NothingToUndo => tr!("agent-link-why-nothing-to-undo"),
        Refusal::ChangedSince => tr!("agent-link-why-changed-since"),
        Refusal::NothingToChange => tr!("agent-link-why-nothing-to-change"),
        Refusal::Tool(_) => tr!("agent-link-why-tool"),
    }
}

/// What a press of Undo takes back, in words.
fn undo_label(undo: &NextUndo) -> String {
    let count = i64::from(undo.things);
    // (tags go on thousands of items at once)
    let shown = aurora_i18n::integer(count);
    let what = match undo.tool {
        Some("inventory_move") => tr!("agent-link-undo-moved", count = count),
        Some("inventory_organize") => tr!("agent-link-undo-organized", count = count),
        Some("inventory_create_folder") => tr!("agent-link-undo-made", count = count),
        Some("outfit_wear") => tr!("agent-link-undo-wore", count = count),
        Some("outfit_take_off") => tr!("agent-link-undo-took-off", count = count),
        Some("tags_create") => tr!("agent-link-undo-made-tags", count = count, shown = shown),
        Some("tags_assign") => tr!("agent-link-undo-tagged", count = count, shown = shown),
        Some("tags_unassign") => tr!("agent-link-undo-untagged", count = count, shown = shown),
        Some("tags_change") => tr!("agent-link-undo-changed-tags", count = count, shown = shown),
        Some("tags_rename") => tr!("agent-link-undo-renamed-tags", count = count, shown = shown),
        Some("tags_merge") => tr!("agent-link-undo-merged-tags", count = count, shown = shown),
        Some("tags_delete") => tr!("agent-link-undo-deleted-tags", count = count, shown = shown),
        // several tools, or one of a group another part of the viewer added
        _ => tr!("agent-link-undo-changed", count = count),
    };
    if undo.more > 0 {
        tr!("agent-link-undo-what-more", what = what, more = i64::from(undo.more))
    } else {
        tr!("agent-link-undo-what", what = what)
    }
}

fn choice_label(name: &str) -> String {
    match name {
        "world_read" => tr!("agent-link-world-read").to_owned(),
        "texts_of_others" => tr!("agent-link-texts-of-others").to_owned(),
        "friends_and_places" => tr!("agent-link-friends-and-places").to_owned(),
        "small_changes" => tr!("agent-link-small-changes").to_owned(),
        // a group of tools another part of the viewer added
        other => other.to_owned(),
    }
}

/// The session, as the window shows it.
pub struct SessionView<'a> {
    /// Which request to connect it is.
    pub id: u64,
    /// The viewer's number for it, and when it asked (seconds since 1970).
    pub number: u32,
    pub since: u64,
    /// The assistant's own words.
    pub client: &'a str,
    pub accepted: bool,
    pub world_read: bool,
    pub friends_and_places: bool,
    pub small_changes: bool,
    /// The things that may still change without asking.
    pub small_changes_left: u32,
}

/// The work that runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub done: u32,
    pub total: u32,
    pub waits: bool,
    /// Pictures are taken; else a change is made.
    pub pictures: bool,
}

pub struct View<'a> {
    pub listening: bool,
    pub session: Option<SessionView<'a>>,
    /// The assistants the user can use instead.
    pub waiting: Vec<Waiting<'a>>,
    pub prompt: Option<(JobId, &'a Prompt)>,
    /// The requests behind it, or behind the change that runs.
    pub queued: usize,
    pub running: Option<Progress>,
    /// What Undo would put back.
    pub undo: Option<NextUndo>,
    /// Undo passes over a change of the user's tags: they changed them since.
    pub undo_superseded: bool,
    /// The name of one of the user's own things.
    pub names: &'a dyn Fn(Uuid) -> String,
    /// The name of a place of a request.
    pub places: &'a dyn Fn(&Place) -> String,
    pub activity: &'a VecDeque<Row>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// The request to connect of this session.
    Accept(u64),
    /// Use this waiting assistant instead: the click accepts it.
    Use(ConnectionId),
    /// Refuse the connection, or end the session.
    Disconnect,
    Choose(Choice, bool),
    Answer(JobId, bool),
    /// Decline the request on screen and those that wait.
    DeclineAll,
    /// Put back what the assistant changed last.
    Undo,
    OpenLog,
    ClearLog,
    Preferences,
}

/// What is asked, to tell one request from the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// Of the session of this number.
    Connection(u64),
    Job(JobId),
}

#[derive(Debug, Default)]
pub struct AgentLinkUi {
    /// The user read what an assistant can do, and said no.
    pub turned_down: bool,
    /// The request on screen.
    since: Option<Since>,
    /// When the user answered the last request.
    answered: Option<Instant>,
    /// When the last request left the screen, answered or expired: what takes
    /// its place under the pointer waits a moment too, so that a click meant
    /// for Approve never lands on a switch.
    left: Option<Instant>,
    /// The session drawn at the last frame.
    session: Option<u64>,
    /// The waiting assistants on screen, and since when they are these.
    listed: Option<(Vec<ConnectionId>, Instant)>,
    /// How the diff of the request on screen is laid out.
    layout: Option<(JobId, diff::Layout)>,
    /// The height that what is under the diff of a request took at the last
    /// frame. The diff leaves it free: with less, the window would grow at
    /// each frame and take the buttons off the screen.
    under: Option<f32>,
}

#[derive(Debug, Clone, Copy)]
struct Since {
    asked: Asked,
    at: Instant,
    /// It came just after the user answered another one.
    again: bool,
}

impl Since {
    fn settle(&self) -> Duration {
        if self.again { SETTLE_AGAIN } else { SETTLE }
    }
}

/// Where a request stands.
#[derive(Debug, Clone, Copy, Default)]
struct Moment {
    /// A click may accept it.
    settled: bool,
    /// It came just after another one: how much of its wait is left, from 1
    /// to 0.
    again: Option<f32>,
}

impl AgentLinkUi {
    /// Whether a click may accept what is asked: it was on screen for a
    /// moment. Another request, or a window closed and opened, starts again.
    fn moment(&mut self, asked: Option<Asked>, now: Instant) -> Moment {
        let Some(asked) = asked else {
            if self.since.take().is_some() {
                self.left = Some(now);
            }
            return Moment::default();
        };
        let since = match self.since {
            Some(since) if since.asked == asked => since,
            before => {
                let soon = |at| now.saturating_duration_since(at) <= ON_THE_HEELS;
                // (the next one of the queue, after one that was cancelled or
                // left without an answer, as much as a second connection)
                let replaces = before.is_some_and(|before| std::mem::discriminant(&before.asked) == std::mem::discriminant(&asked));
                *self.since.insert(Since {
                    asked,
                    at: now,
                    again: replaces || self.answered.is_some_and(soon),
                })
            }
        };
        let waited = now.saturating_duration_since(since.at);
        let left = 1.0 - waited.as_secs_f32() / since.settle().as_secs_f32();
        Moment {
            settled: waited >= since.settle(),
            again: since.again.then_some(left.max(0.0)),
        }
    }

    /// The user answered a request: the next one, if it comes soon, says that
    /// it is another.
    pub fn answered(&mut self, now: Instant) {
        self.answered = Some(now);
    }

    /// A request has just left: nothing that took its place takes a click yet.
    fn held(&self, now: Instant) -> bool {
        self.left.is_some_and(|at| now.saturating_duration_since(at) < SETTLE)
    }

    /// Whether a click may pick one of the waiting assistants: the list has
    /// been the same for a moment. One that comes or leaves moves the others.
    fn list_settled(&mut self, waiting: &[Waiting<'_>], now: Instant) -> bool {
        let same = |ids: &[ConnectionId]| ids.iter().copied().eq(waiting.iter().map(|w| w.connection));
        let since = match &self.listed {
            Some((ids, since)) if same(ids) => *since,
            _ => {
                self.listed = Some((waiting.iter().map(|w| w.connection).collect(), now));
                now
            }
        };
        now.saturating_duration_since(since) >= SETTLE
    }

    pub fn show(&mut self, ctx: &egui::Context, p: &Palette, open: &mut bool, view: &View<'_>, now: Instant) -> Option<Action> {
        if !*open {
            self.since = None;
            self.left = None;
            self.layout = None;
            self.session = None;
            self.listed = None;
            return None;
        }
        // another assistant took over by itself, when the work ended: a click
        // meant for the one before does nothing to it
        let session = view.session.as_ref().map(|session| session.id);
        if std::mem::replace(&mut self.session, session).is_some_and(|before| session.is_some_and(|id| id != before)) {
            self.left = Some(now);
        }
        let asked = match (&view.session, &view.prompt) {
            (Some(session), _) if !session.accepted => Some(Asked::Connection(session.id)),
            (_, Some((job, _))) => Some(Asked::Job(*job)),
            _ => None,
        };
        let moment = self.moment(asked, now);
        match &view.prompt {
            Some((job, prompt)) if self.layout.as_ref().is_none_or(|(of, _)| of != job) => {
                self.layout = Some((*job, diff::Layout::of(prompt)));
            }
            Some(_) => {}
            None => self.layout = None,
        }
        let held = asked.is_none() && self.held(now);
        let list_settled = self.list_settled(&view.waiting, now) && !held && (asked.is_none() || moment.settled);
        if held || !list_settled {
            // it wakes up by itself
            ctx.request_repaint_after(SETTLE);
        }
        let mut action = None;
        let layout = self.layout.as_ref().map(|(_, layout)| layout);
        let under = self.under.unwrap_or(UNDER_REQUEST);
        let mut diff_bottom = None;
        let mut list_top = 0.0;
        Floater::new(
            WINDOW,
            tr!("agent-link-title"),
            ctx.content_rect().center() - Vec2::new(220.0, 280.0),
            Vec2::new(440.0, 560.0),
        )
        .show(ctx, p, open, |ui| {
            let out = &mut action;
            match (&view.session, view.prompt) {
                (Some(session), _) if !session.accepted => connection(ui, p, session, moment, out),
                // alone, so that nothing else is read or clicked before it
                (Some(_), Some((job, prompt))) => {
                    if let Some(layout) = layout {
                        diff_bottom = Some(request(ui, p, job, prompt, layout, under, view, moment, out));
                    }
                }
                (Some(session), None) => {
                    ui.add_enabled_ui(!held, |ui| connected(ui, p, session, out));
                }
                (None, _) => nobody(ui, p, view.listening, out),
            }
            waiting(ui, p, view, list_settled, out);
            ui.add_enabled_ui(!held, |ui| changes(ui, p, view, out));
            widgets::divider(ui, p);
            list_top = activity(ui, p, view, out);
        });
        self.under = diff_bottom.map(|bottom| list_top - bottom + ACTIVITY);
        action
    }
}

/// A click of the mouse button itself: a key, or a program driving the
/// interface, does not accept anything here.
fn accepted(button: &egui::Response, settled: bool) -> bool {
    settled && button.clicked_by(egui::PointerButton::Primary)
}

fn heading(ui: &mut egui::Ui, p: &Palette, icon: &str, text: &str) {
    heading_quoting(ui, p, icon, text, "");
}

/// [`heading`], where `theirs`, the assistant's words in it, are drawn as
/// they are everywhere.
fn heading_quoting(ui: &mut egui::Ui, p: &Palette, icon: &str, text: &str, theirs: &str) {
    let at = text.rfind(theirs).filter(|_| !theirs.is_empty()).unwrap_or(text.len());
    let (before, rest) = text.split_at(at);
    let (theirs, after) = rest.split_at(theirs.len().min(rest.len()));
    let mut job = egui::text::LayoutJob::default();
    let ours = |text| RichText::new(text).size(14.0).strong().color(p.ink);
    let quoted = RichText::new(theirs).size(14.0).italics().color(p.amber);
    for part in [ours(before), quoted, ours(after)] {
        part.append_to(&mut job, ui.style(), egui::FontSelection::Default, egui::Align::Center);
    }
    ui.horizontal(|ui| {
        widgets::glyph(ui, icon, p.violet_light, 18.0);
        ui.add(egui::Label::new(job).wrap());
    });
}

fn note(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p.muted)).wrap());
}

/// Which connection it is, when several have the same name.
fn numbered(number: u32, since: u64) -> String {
    let time = crate::ui::chat::hhmm(std::time::UNIX_EPOCH + Duration::from_secs(since));
    tr!("agent-link-numbered", number = number.to_string(), time = time)
}

/// How the assistant calls itself, and the viewer's own mark of it.
fn who(ui: &mut egui::Ui, p: &Palette, session: &SessionView<'_>) {
    ui.add(egui::Label::new(RichText::new(tr!("agent-link-calls-itself", client = session.client)).color(p.ink)).wrap());
    note(ui, p, &numbered(session.number, session.since));
}

fn connection(ui: &mut egui::Ui, p: &Palette, session: &SessionView<'_>, moment: Moment, out: &mut Option<Action>) {
    let settled = moment.settled;
    if let Some(left) = moment.again {
        another(ui, p, left);
    }
    heading(ui, p, ICON, tr!("agent-link-asks"));
    who(ui, p, session);
    note(ui, p, tr!("agent-link-claim-asked"));
    note(ui, p, tr!("agent-link-accept-grants"));
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let allow = widgets::action_button_if(ui, p, "check", tr!("agent-link-allow"), ActionKind::Primary, BUTTON, settled);
        if accepted(&allow, settled) {
            *out = Some(Action::Accept(session.id));
        }
        if widgets::action_button(ui, p, "x", tr!("agent-link-refuse"), ActionKind::Flat, BUTTON).clicked() {
            *out = Some(Action::Disconnect);
        }
    });
    if !settled {
        // the button wakes up by itself
        ui.ctx().request_repaint_after(SETTLE);
    }
}

fn connected(ui: &mut egui::Ui, p: &Palette, session: &SessionView<'_>, out: &mut Option<Action>) {
    heading(ui, p, ICON, tr!("agent-link-connected"));
    who(ui, p, session);
    note(ui, p, &tr!("agent-link-can-read-tags", client = session.client));
    ui.add_space(2.0);
    note(ui, p, tr!("agent-link-session-only"));
    let small = tr!("agent-link-small-changes-tags-rule", cap = i64::from(SOFT_CAP));
    for (choice, on, label, hint) in [
        (
            Choice::FriendsAndPlaces,
            session.friends_and_places,
            tr!("agent-link-friends-and-places"),
            tr!("agent-link-friends-and-places-hint"),
        ),
        (
            Choice::WorldRead,
            session.world_read,
            tr!("agent-link-world-read"),
            tr!("agent-link-world-read-hint"),
        ),
        (
            Choice::SmallChanges,
            session.small_changes,
            tr!("agent-link-small-changes"),
            small.as_str(),
        ),
    ] {
        let mut value = on;
        widgets::switch_labeled_wrapped(ui, p, &mut value, label);
        note(ui, p, hint);
        if value != on {
            *out = Some(Action::Choose(choice, value));
        }
    }
    if session.small_changes {
        note(
            ui,
            p,
            &tr!("agent-link-small-changes-left", count = i64::from(session.small_changes_left)),
        );
    }
    ui.add_space(4.0);
    if widgets::action_button(ui, p, "unlink", tr!("agent-link-disconnect"), ActionKind::Danger, BUTTON).clicked() {
        *out = Some(Action::Disconnect);
    }
}

/// The assistants that asked while another one was connected: one click uses
/// one of them instead.
fn waiting(ui: &mut egui::Ui, p: &Palette, view: &View<'_>, settled: bool, out: &mut Option<Action>) {
    if view.waiting.is_empty() {
        return;
    }
    widgets::divider(ui, p);
    ui.label(RichText::new(tr!("agent-link-others")).strong().color(p.ink));
    note(ui, p, tr!("agent-link-use-means"));
    crate::ui::scroll_area::ScrollArea::vertical()
        .id_salt("agent-link-waiting")
        .max_height(WAITING)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for other in &view.waiting {
                ui.horizontal(|ui| {
                    let label = tr!("agent-link-use-this");
                    let can = settled && !other.picked;
                    if accepted(
                        &widgets::action_button_if(ui, p, "check", label, ActionKind::Flat, BUTTON, can),
                        can,
                    ) {
                        *out = Some(Action::Use(other.connection));
                    }
                    note_line(ui, p, &numbered(other.number, other.since));
                    let name = RichText::new(tr!("agent-link-quoted", text = other.client))
                        .italics()
                        .color(p.amber);
                    ui.add(egui::Label::new(name).truncate());
                });
                if other.picked {
                    note(ui, p, tr!("agent-link-use-waits"));
                }
            }
        });
}

fn note_line(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p.muted)).extend());
}

fn nobody(ui: &mut egui::Ui, p: &Palette, listening: bool, out: &mut Option<Action>) {
    if listening {
        heading(ui, p, ICON, tr!("agent-link-waiting"));
        note(ui, p, tr!("agent-link-waiting-hint"));
    } else {
        heading(ui, p, ICON, tr!("agent-link-is-off"));
        note(ui, p, tr!("agent-link-is-off-hint"));
        if widgets::action_button(
            ui,
            p,
            "settings-filled",
            tr!("agent-link-open-preferences"),
            ActionKind::Flat,
            BUTTON,
        )
        .clicked()
        {
            *out = Some(Action::Preferences);
        }
    }
}

/// A change to approve, or pictures to take: what the viewer understood of
/// it. How many things it is about stays above, the buttons below; what is
/// between them scrolls when it is long, and leaves `under` free below; its
/// bottom is returned.
#[allow(clippy::too_many_arguments)]
fn request(
    ui: &mut egui::Ui,
    p: &Palette,
    job: JobId,
    prompt: &Prompt,
    layout: &diff::Layout,
    under: f32,
    view: &View<'_>,
    moment: Moment,
    out: &mut Option<Action>,
) -> f32 {
    let look = prompt.kind == Kind::Look;
    if let Some(left) = moment.again {
        another(ui, p, left);
    }
    if look {
        heading(ui, p, "camera-filled", tr!("agent-link-look"));
        let count = tr!("agent-link-look-count", count = prompt.count as i64);
        ui.add(egui::Label::new(RichText::new(count).strong().color(p.ink)).wrap());
    } else {
        let (text, theirs) = title(prompt, view.names);
        heading_quoting(ui, p, "help-circle-filled", &text, &theirs);
    }
    if let Some(given) = prompt.given.filter(|given| *given != prompt.count) {
        let count = given as i64;
        note(
            ui,
            p,
            &if matches!(prompt.action, "tags_change" | "tags_assign" | "tags_unassign") {
                tr!("agent-link-tags-given", count = count, shown = aurora_i18n::integer(count))
            } else {
                tr!("agent-link-change-given", count = count)
            },
        );
    }
    if let Some(holds) = layout.holds {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr!("agent-link-line-with-contents")).size(12.0).color(p.muted));
            ui.label(RichText::new(diff::holds_text(holds)).strong().color(p.ink));
        });
    }
    // what the list cannot show is said before it, and stays in sight
    let (before, after): (Vec<&Line>, Vec<&Line>) = prompt.lines.iter().partition(|line| line.label == "tag_and_under");
    for line in before {
        shown(ui, p, line);
    }
    crate::ui::scroll_area::ScrollArea::vertical()
        .id_salt(("agent-link-request", job.0))
        .max_height((ui.available_height() - under).max(LIST))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            diff::show(ui, p, job, prompt, layout, view);
            for line in after {
                shown(ui, p, line);
            }
            outline(ui, p, &prompt.query, view.names);
            if look {
                note(ui, p, tr!("agent-link-look-shows"));
                // the viewer cannot know those rules, and never takes them
                // from the assistant: its words do not belong in a consent
                note(ui, p, tr!("agent-link-look-rules"));
            }
            if let Some(ids) = prompt.ids.as_deref() {
                widgets::collapsing(ui, p, ("agent_link_all", job.0), tr!("agent-link-change-all"), false, |ui| {
                    all_of(ui, p, ids, view.names);
                });
            }
        });
    let bottom = ui.cursor().top() - ui.spacing().item_spacing.y;
    if prompt.irreversible {
        ui.add(egui::Label::new(RichText::new(tr!("agent-link-change-irreversible")).color(p.danger)).wrap());
    }
    if view.queued > 0 {
        note(ui, p, &tr!("agent-link-more-requests", count = view.queued as i64));
    }
    ui.horizontal_wrapped(|ui| {
        let settled = moment.settled;
        let approve = widgets::action_button_if(ui, p, "check", tr!("agent-link-approve"), ActionKind::Primary, BUTTON, settled);
        if accepted(&approve, settled) {
            *out = Some(Action::Answer(job, true));
        }
        // one that slid in where the last one stood: a second click may still
        // be meant for that one
        let declines = settled || moment.again.is_none();
        if widgets::action_button_if(ui, p, "x", tr!("agent-link-decline"), ActionKind::Flat, BUTTON, declines).clicked() {
            *out = Some(Action::Answer(job, false));
        }
        if view.queued > 0 {
            let all = tr!("agent-link-decline-all");
            if widgets::action_button_if(ui, p, "x", all, ActionKind::Flat, BUTTON, declines).clicked() {
                *out = Some(Action::DeclineAll);
            }
        }
        // a tool that can show its change in place gets its button here
        // ("Show me"), beside the text: the first entry of `InPlace` stops
        // this from compiling until it has one
        if let Some(in_place) = prompt.in_place {
            match in_place {}
        }
        // the link can always be cut: the request ends with it, as declined
        if widgets::action_button(ui, p, "unlink", tr!("agent-link-disconnect"), ActionKind::Danger, BUTTON).clicked() {
            *out = Some(Action::Disconnect);
        }
    });
    // it ends by itself, and its button wakes up
    ui.ctx().request_repaint_after(if moment.settled { SETTLE } else { SETTLE / 7 });
    bottom
}

/// The sign that a request is not the one the user just answered. It stays;
/// the light behind it goes out while the request cannot be accepted yet.
fn another(ui: &mut egui::Ui, p: &Palette, left: f32) {
    // (Preferences › Accessibility › Reduce motion: a steady light)
    let steady = ui.style().animation_time <= 0.0;
    let wash = if steady { 0.25 } else { 0.15 + 0.45 * left };
    egui::Frame::NONE
        .fill(p.violet.gamma_multiply(wash))
        .corner_radius(ui.visuals().window_corner_radius)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::glyph(ui, "bell-filled", p.violet_light, 15.0);
                ui.label(RichText::new(tr!("agent-link-new-request")).strong().color(p.ink));
            });
        });
    if !steady && left > 0.0 {
        ui.ctx().request_repaint();
    }
}

/// What a request would do, and to how many things: each action in words of
/// its own. Then the name in it that the assistant chose, as quoted there.
fn title(prompt: &Prompt, names: &dyn Fn(Uuid) -> String) -> (String, String) {
    let count = prompt.count as i64;
    // where the things named go: one folder, for all of them
    let to = prompt.diff.iter().find(|delta| !delta.along).map(|delta| &delta.to);
    let folder = match to {
        Some(Place::Folder(id)) => Some(own_name(*id, names)),
        _ => None,
    };
    let new = match to {
        Some(Place::NewFolder { name, .. }) => quoted(name),
        _ => String::new(),
    };
    let text = match (prompt.action, folder) {
        ("move_items", Some(place)) => tr!("agent-link-do-move-items", count = count, place = place),
        ("move_items", None) => tr!("agent-link-do-move-items-new-named", count = count, name = new.as_str()),
        ("move_folders", Some(place)) => tr!("agent-link-do-move-folders", count = count, place = place),
        ("move_folders", None) => tr!("agent-link-do-move-folders-new-named", count = count, name = new.as_str()),
        ("organize", _) => return (organize_title(prompt), String::new()),
        ("create_folder", Some(place)) => tr!("agent-link-do-create-folder", place = place),
        ("wear", _) => tr!("agent-link-do-wear", count = count),
        ("wear_replacing", _) => tr!("agent-link-do-wear-replacing", count = count),
        ("take_off", _) => tr!("agent-link-do-take-off", count = count),
        ("tags_change" | "tags_assign" | "tags_unassign" | "tags_create", _) => return (tags_title(prompt), String::new()),
        ("tags_delete", _) => tr!("agent-link-do-delete-tags", count = count, shown = aurora_i18n::integer(count)),
        ("tags_rename", _) => tr!("agent-link-do-rename-tags", count = count, shown = aurora_i18n::integer(count)),
        ("tags_merge", _) => tr!("agent-link-do-merge-tag").to_owned(),
        ("undo", _) => tr!("agent-link-do-undo", count = count),
        // of a group of tools another part of the viewer added
        _ => tr!("agent-link-change-things", count = count),
    };
    (text, new)
}

/// The title of a whole plan: how many of each kind, and into how many
/// folders, those that only hold the others included.
fn organize_title(prompt: &Prompt) -> String {
    let named = || prompt.diff.iter().filter(|delta| !delta.along);
    let is_new = |place: &Place| matches!(place, Place::NewFolder { .. });
    let new = prompt.places.iter().filter(|at| is_new(&at.place)).count() as i64;
    let folders = named().filter(|delta| delta.holds.is_some()).count();
    let items = named().count() - folders;
    let folders_text = tr!("agent-link-organize-folders", count = folders as i64);
    let items_text = tr!("agent-link-organize-items", count = items as i64);
    let things = match (folders, items) {
        (0, 0) => return tr!("agent-link-do-make-folders", count = new),
        (0, _) => items_text,
        (_, 0) => folders_text,
        _ => tr!("agent-link-organize-both", folders = folders_text, items = items_text),
    };
    if new == 0 {
        let into = prompt.places.iter().filter(|at| !at.arrives.is_empty()).count() as i64;
        tr!("agent-link-do-organize-into", things = things, count = into)
    } else if named().all(|delta| is_new(&delta.to)) {
        tr!("agent-link-do-organize-into-new", things = things, count = new)
    } else {
        tr!("agent-link-do-organize-with-new", things = things, count = new)
    }
}

/// The title of a change of tags. The tags themselves are drawn below, as the
/// viewer draws them.
fn tags_title(prompt: &Prompt) -> String {
    let count = prompt.count as i64;
    let shown = aurora_i18n::integer(count);
    let tags = prompt.places.len() as i64;
    match prompt.action {
        "tags_create" => tr!("agent-link-do-make-tags", count = count, shown = shown),
        "tags_change" => tr!("agent-link-do-change-tags", count = count, shown = shown),
        "tags_assign" => tr!("agent-link-do-tag", count = count, shown = shown),
        _ if tags == 1 => tr!("agent-link-do-untag", count = count, shown = shown),
        _ => tr!("agent-link-do-untag-several", count = count, shown = shown, tags = tags),
    }
}

/// The name of a folder to make, between quotes.
fn quoted(name: &Shown) -> String {
    match name {
        Shown::Name(name) | Shown::FromAssistant { quoted: name, .. } => tr!("agent-link-quoted", text = name.clone()),
        Shown::Label(_) | Shown::Number(_) | Shown::Day(_) | Shown::Things { .. } | Shown::Bare => String::new(),
    }
}

/// The day of a moment, as the inventory dates things: in UTC.
fn day(time: i64) -> String {
    let (year, month, day) = aurora_net::profile::civil_from_days(time.div_euclid(86_400));
    crate::ui::land::day_month(Some(year), month as usize, i64::from(day))
}

/// The name of one of the user's own things, as it is now.
fn own_name(id: Uuid, names: &dyn Fn(Uuid) -> String) -> String {
    let name = aurora_mcp::one_line(&names(id), 80);
    if name.trim().is_empty() { "?".to_owned() } else { name }
}

/// The names of all that would change, however many.
fn all_of(ui: &mut egui::Ui, p: &Palette, ids: &[Uuid], names: &dyn Fn(Uuid) -> String) {
    crate::ui::scroll_area::ScrollArea::vertical()
        .id_salt("agent-link-all")
        .max_height(LIST)
        .auto_shrink([false, true])
        .show_rows(ui, 16.0, ids.len(), |ui, rows| {
            for id in ids.get(rows).unwrap_or_default() {
                ui.add(egui::Label::new(RichText::new(own_name(*id, names)).size(12.0).color(p.ink)).truncate());
            }
        });
}

/// What a line of a request says, by the tools' own words.
fn label_of(label: &'static str) -> &'static str {
    match label {
        "angle" => tr!("agent-link-line-angle"),
        "left_already_there" => tr!("agent-link-line-left-there"),
        "left_protected" => tr!("agent-link-line-left-protected"),
        "left_unknown" => tr!("agent-link-line-left-unknown"),
        "left_wrong_kind" => tr!("agent-link-line-left-kind"),
        "left_inside" => tr!("agent-link-line-left-inside"),
        "type" => tr!("agent-link-line-type"),
        "right" => tr!("agent-link-line-right"),
        "worn" => tr!("agent-link-line-worn"),
        "acquired_after" => tr!("agent-link-line-acquired-since"),
        "acquired_before" => tr!("agent-link-line-acquired-before"),
        "search_found" => tr!("agent-link-line-search-found"),
        "links" => tr!("agent-link-line-links"),
        "trash" => tr!("agent-link-line-trash"),
        "library" => tr!("agent-link-line-library"),
        "folder" => tr!("agent-link-line-folder"),
        "in_folders" => tr!("agent-link-line-in-folders"),
        "all_of" => tr!("agent-link-line-all-of"),
        "any_of" => tr!("agent-link-line-any-of"),
        "not" => tr!("agent-link-line-not"),
        "link" => tr!("agent-link-line-link"),
        "coalesced" => tr!("agent-link-line-coalesced"),
        "id" => tr!("agent-link-line-id"),
        "beside" => tr!("agent-link-line-beside"),
        "inside" => tr!("agent-link-line-inside"),
        "inside_directly" => tr!("agent-link-line-inside-directly"),
        "named_as_folder" => tr!("agent-link-line-named"),
        "in_set" => tr!("agent-link-line-in-set"),
        "left_already_worn" => tr!("agent-link-line-left-worn"),
        "left_not_worn" => tr!("agent-link-line-left-not-worn"),
        "left_tag_there" => tr!("agent-link-line-left-there"),
        "left_tagged" => tr!("agent-link-line-left-tagged"),
        "left_as_asked" => tr!("agent-link-line-left-as-asked"),
        "tag_and_under" => tr!("agent-link-line-tag-and-under"),
        "left_not_tagged" => tr!("agent-link-line-left-not-tagged"),
        "left_not_taggable" => tr!("agent-link-line-left-not-taggable"),
        "tag" => tr!("agent-link-line-tag"),
        "tagged" => tr!("agent-link-line-tagged"),
        // of a group of tools another part of the viewer added
        other => other,
    }
}

fn value_of(value: &'static str) -> &'static str {
    use crate::world::inventory_offers::kind_label;
    match value {
        "front" => tr!("agent-link-value-front"),
        "back" => tr!("agent-link-value-back"),
        "left" => tr!("agent-link-value-left"),
        "right" => tr!("agent-link-value-right"),
        "face" => tr!("agent-link-value-face"),
        "temporary" => tr!("agent-link-value-temporary"),
        "inside" => tr!("agent-link-value-inside"),
        "outside" => tr!("agent-link-value-outside"),
        "either" => tr!("agent-link-value-either"),
        "yes" => tr!("common-yes"),
        "no" => tr!("common-no"),
        "included" | "include" => tr!("agent-link-value-included"),
        "only" => tr!("agent-link-value-only"),
        "copy" => tr!("common-copy"),
        "modify" => tr!("common-modify"),
        "transfer" => tr!("common-transfer"),
        "texture" => kind_label(0),
        "sound" => kind_label(1),
        "calling_card" => kind_label(2),
        "landmark" => kind_label(3),
        "object" => kind_label(6),
        "notecard" => kind_label(7),
        "script" => kind_label(10),
        "snapshot" => tr!("inventory-kind-snapshot"),
        "wearable" => tr!("common-clothing"),
        "animation" => kind_label(20),
        "gesture" => kind_label(21),
        "mesh" => kind_label(49),
        "settings" => kind_label(56),
        "material" => kind_label(57),
        other => other,
    }
}

/// The work that runs, and the user's Undo: there whatever became of the
/// connection.
fn changes(ui: &mut egui::Ui, p: &Palette, view: &View<'_>, out: &mut Option<Action>) {
    let queue = view.queued > 0 && view.prompt.is_none();
    if view.running.is_none() && view.undo.is_none() && !view.undo_superseded && !queue {
        return;
    }
    widgets::divider(ui, p);
    if let Some(running) = view.running {
        let (done, total) = (running.done.min(running.total), running.total.max(1));
        let text = if running.waits {
            tr!("agent-link-running-waits", done = i64::from(done), total = i64::from(total))
        } else if running.pictures {
            tr!("agent-link-taking-pictures", done = i64::from(done), total = i64::from(total))
        } else {
            tr!("agent-link-changing", done = i64::from(done), total = i64::from(total))
        };
        let width = ui.available_width();
        widgets::progress(ui, p, "agent_link_running", done as f32 / total as f32, width, &text, None);
    }
    if view.prompt.is_none() && view.queued > 0 {
        // behind the change that runs: nothing of them is shown yet
        ui.horizontal_wrapped(|ui| {
            note(ui, p, &tr!("agent-link-more-requests", count = view.queued as i64));
            if view.queued > 1 && widgets::action_button(ui, p, "x", tr!("agent-link-decline-all"), ActionKind::Flat, BUTTON).clicked() {
                *out = Some(Action::DeclineAll);
            }
        });
    }
    if let Some(undo) = &view.undo {
        if widgets::action_button(ui, p, "arrow-back-up", &undo_label(undo), ActionKind::Flat, BUTTON).clicked() {
            *out = Some(Action::Undo);
        }
        note(ui, p, &tr!("agent-link-undo-scope", count = i64::from(undo.things)));
        if undo.failed {
            note(ui, p, tr!("agent-link-undo-failed-before"));
        }
    }
    if view.undo_superseded {
        note(ui, p, tr!("agent-link-undo-superseded"));
    }
}

/// One line of a request.
fn shown(ui: &mut egui::Ui, p: &Palette, line: &Line) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(label_of(line.label)).size(12.0).color(p.muted));
        value(ui, p, &line.value);
    });
}

/// The step of an outline, and the deepest one drawn: a tree is not deeper
/// than that, and a narrow window keeps room for the words.
const STEP: f32 = 14.0;
const DEEPEST: u8 = 10;

/// Where the things come from: the search as the viewer understood it. Its
/// heading says whose words the quoted ones are, for all of them.
fn outline(ui: &mut egui::Ui, p: &Palette, lines: &[Outline], names: &dyn Fn(Uuid) -> String) {
    let Some(first) = lines.first() else {
        return;
    };
    let heading = match first.line.label {
        "search_found" | "in_folders" => tr!("agent-link-chosen-by-assistant"),
        _ => tr!("agent-link-line-search"),
    };
    ui.label(RichText::new(heading).size(12.0).color(p.muted));
    for outline in lines {
        // a step in, and a long line goes on from there
        ui.horizontal_top(|ui| {
            // (rows of text, not of buttons: as close as the things above)
            ui.spacing_mut().interact_size.y = 0.0;
            ui.add_space(STEP * f32::from(outline.depth.saturating_add(1).min(DEEPEST)));
            ui.horizontal_wrapped(|ui| outline_line(ui, p, outline, names));
        });
    }
}

fn outline_line(ui: &mut egui::Ui, p: &Palette, outline: &Outline, names: &dyn Fn(Uuid) -> String) {
    let Outline { how, line, .. } = outline;
    match &line.value {
        Shown::FromAssistant { quoted, characters } => {
            compared(ui, p, line.label, how, quoted);
            longer(ui, p, quoted, *characters);
        }
        Shown::Bare if !how.is_empty() => {
            let text = tr!("inventory-smart-chip-bare", field = field_of(line.label), op = how_of(how));
            ui.label(RichText::new(text).size(12.0).color(p.muted));
        }
        Shown::Things { count, some } => {
            ui.label(RichText::new(label_of(line.label)).size(12.0).color(p.muted));
            ui.label(RichText::new(things(*count, some, names)).color(p.ink));
        }
        other => {
            ui.label(RichText::new(label_of(line.label)).size(12.0).color(p.muted));
            value(ui, p, other);
        }
    }
}

/// A field, how it is compared and the assistant's words, in the order of the
/// language, as the window's own rules say it: the words in their colour.
fn compared(ui: &mut egui::Ui, p: &Palette, field: &'static str, how: &'static str, words: &str) {
    const WORDS: char = '\u{1}';
    let text = tr!(
        "inventory-smart-chip",
        field = field_of(field),
        op = how_of(how),
        value = WORDS.to_string()
    );
    // (the marks around what was put in would be parted)
    let text = text.replace(['\u{2068}', '\u{2069}'], "");
    let (before, after) = text.split_once(WORDS).unwrap_or((&text, ""));
    ui.spacing_mut().item_spacing.x = 0.0;
    ui.label(RichText::new(before).size(12.0).color(p.muted));
    ui.label(RichText::new(words).italics().color(p.amber));
    ui.label(RichText::new(after).size(12.0).color(p.muted));
}

/// Things of the user's own: their name, or how many and a few of them.
fn things(count: usize, some: &[Uuid], names: &dyn Fn(Uuid) -> String) -> String {
    let few: Vec<String> = some.iter().map(|id| own_name(*id, names)).collect();
    let few = few.join(", ");
    if count <= some.len() {
        few
    } else {
        tr!("agent-link-things-among", count = count as i64, names = few)
    }
}

/// A text field of a search, as the window's own rules name it.
fn field_of(field: &'static str) -> &'static str {
    match field {
        "name" => tr!("inventory-smart-field-name"),
        "description" => tr!("inventory-smart-field-description"),
        "folder_name" => tr!("agent-link-line-folder-name"),
        "tag" => tr!("inventory-smart-field-tag"),
        other => other,
    }
}

fn how_of(how: &'static str) -> &'static str {
    match how {
        "contains" => tr!("inventory-smart-op-contains"),
        "word" => tr!("inventory-smart-op-is"),
        "starts_with" => tr!("inventory-smart-op-starts-with"),
        "ends_with" => tr!("inventory-smart-op-ends-with"),
        "pattern" => tr!("inventory-smart-op-pattern"),
        "ends_in_number" => tr!("inventory-smart-op-ends-in-number"),
        "has_version" => tr!("inventory-smart-op-has-version"),
        "branch" => tr!("inventory-smart-op-tag-under"),
        "own" => tr!("agent-link-op-tag-own"),
        other => other,
    }
}

/// Says that the assistant's words were cut.
fn longer(ui: &mut egui::Ui, p: &Palette, quoted: &str, characters: usize) {
    if characters > quoted.chars().count() {
        let text = tr!("agent-link-quoted-longer", count = characters as i64);
        ui.label(RichText::new(text).size(12.0).color(p.amber));
    }
}

/// A value of a request. The assistant's words are quoted, in another
/// colour, after a sentence that says whose they are.
fn value(ui: &mut egui::Ui, p: &Palette, value: &Shown) {
    match value {
        Shown::Label(value) => {
            ui.label(RichText::new(value_of(value)).color(p.ink));
        }
        Shown::Number(n) => {
            ui.label(RichText::new(n.to_string()).color(p.ink));
        }
        Shown::Day(time) => {
            ui.label(RichText::new(day(*time)).color(p.ink));
        }
        Shown::Name(name) => {
            ui.label(RichText::new(name).color(p.ink));
        }
        Shown::FromAssistant { quoted, characters } => {
            ui.label(RichText::new(tr!("agent-link-chosen-by-assistant")).size(12.0).color(p.muted));
            ui.label(
                RichText::new(tr!("agent-link-quoted", text = quoted.clone()))
                    .italics()
                    .color(p.amber),
            );
            longer(ui, p, quoted, *characters);
        }
        // only a search has them, which looks up the names itself (`outline`)
        Shown::Things { count, .. } => {
            ui.label(RichText::new(count.to_string()).color(p.ink));
        }
        Shown::Bare => {}
    }
}

/// The top of its list is returned.
fn activity(ui: &mut egui::Ui, p: &Palette, view: &View<'_>, out: &mut Option<Action>) -> f32 {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tr!("agent-link-activity")).strong().color(p.ink));
        if view.listening {
            if widgets::action_button(ui, p, "folder-open-filled", tr!("agent-link-open-log"), ActionKind::Flat, BUTTON).clicked() {
                *out = Some(Action::OpenLog);
            }
            if widgets::action_button(ui, p, "trash-filled", tr!("agent-link-clear-log"), ActionKind::Flat, BUTTON).clicked() {
                *out = Some(Action::ClearLog);
            }
        }
    });
    let top = ui.cursor().top();
    crate::ui::scroll_area::ScrollArea::vertical()
        .id_salt("agent-link-activity")
        .min_scrolled_height(ACTIVITY)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if view.activity.is_empty() {
                note(ui, p, tr!("agent-link-activity-none"));
            }
            for row in view.activity {
                ui.horizontal(|ui| {
                    let at = std::time::UNIX_EPOCH + Duration::from_secs(row.unix);
                    ui.label(RichText::new(crate::ui::chat::hhmm(at)).size(12.0).color(p.muted));
                    let color = if row.refused { p.amber } else { p.muted };
                    widgets::glyph(ui, row.icon, color, 13.0);
                    let ink = if row.refused { p.amber } else { p.ink };
                    ui.add(egui::Label::new(RichText::new(&row.text).size(12.0).color(ink)).wrap());
                });
                if !row.pictures.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for picture in &row.pictures {
                            seen(ui, p, picture);
                        }
                    });
                }
            }
        });
    top
}

/// A picture as it was sent, small, and the angle it was taken from.
fn seen(ui: &mut egui::Ui, p: &Palette, picture: &Seen) {
    let size = [picture.thumbnail.width as usize, picture.thumbnail.height as usize];
    if size[0] * size[1] * 4 != picture.thumbnail.rgba.len() {
        return;
    }
    let texture = picture.texture.get_or_init(|| {
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &picture.thumbnail.rgba);
        ui.ctx().load_texture("agent_link_picture", image, egui::TextureOptions::LINEAR)
    });
    ui.vertical(|ui| {
        ui.set_width(PICTURE);
        ui.add(egui::Image::new((texture.id(), Vec2::splat(PICTURE))).corner_radius(ui.visuals().window_corner_radius));
        ui.label(RichText::new(value_of(picture.name)).size(11.0).color(p.muted));
    });
}

/// The sign that an assistant is connected, whatever window is open. True
/// when clicked.
pub fn chip(ctx: &egui::Context, p: &Palette, asks: bool) -> bool {
    let (text, color) = if asks {
        (tr!("agent-link-chip-asks"), p.amber)
    } else {
        (tr!("agent-link-chip"), p.violet_light)
    };
    // under the pill of the link with the region (`link_health`)
    egui::Area::new(egui::Id::unique("agent_link_chip"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 98.0))
        .show(ctx, |ui| {
            let pill = widgets::overlay(ui, p, egui::Margin::symmetric(12, 6), |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    widgets::glyph(ui, ICON, color, 15.0);
                    ui.add(egui::Label::new(RichText::new(text).size(12.5).color(p.ink)).selectable(false));
                });
            });
            let rect = pill.response.rect;
            ui.interact(rect, egui::Id::unique("agent_link_chip_click"), egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
        })
        .inner
}

/// What the user reads before the first use. Some(true): turned on.
pub fn disclosure(ctx: &egui::Context, p: &Palette) -> Option<bool> {
    let mut answer = None;
    let response = widgets::Modal::new(egui::Id::unique("agent_link_disclosure")).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.label(RichText::new(tr!("agent-link-disclosure-title")).size(17.0).strong().color(p.ink));
        ui.add_space(6.0);
        for text in [
            tr!("agent-link-disclosure-reads"),
            tr!("agent-link-disclosure-provider"),
            tr!("agent-link-disclosure-changes-tags"),
            tr!("agent-link-disclosure-pictures"),
            tr!("agent-link-disclosure-never"),
            tr!("agent-link-disclosure-log-read"),
            tr!("agent-link-disclosure-scripted"),
        ] {
            widgets::dialog_text(ui, RichText::new(text).size(13.0).color(p.muted));
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            if widgets::action_button(ui, p, "check", tr!("agent-link-turn-on"), ActionKind::Primary, BUTTON).clicked() {
                answer = Some(true);
            }
            if widgets::action_button(ui, p, "x", tr!("common-cancel"), ActionKind::Flat, BUTTON).clicked() {
                answer = Some(false);
            }
        });
    });
    if response.should_close() {
        answer.get_or_insert(false);
    }
    answer
}

mod diff;
#[cfg(test)]
mod tests;
