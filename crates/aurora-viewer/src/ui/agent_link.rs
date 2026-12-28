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
use aurora_mcp::approval::{Also, Consequence, Kind, Line, Prompt, Shown};
use aurora_mcp::audit::{Answer, End, Event, Record};
use aurora_mcp::budget::SOFT_CAP;
use aurora_mcp::job::JobId;
use aurora_mcp::output::{Picture, Thumbnail};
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
const BUTTON: Vec2 = Vec2::new(0.0, 26.0);
/// The side of a picture in the activity: five are in a row.
const PICTURE: f32 = 72.0;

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
            Event::Refused { tool, why } => ("ban", tr!("agent-link-log-refused", tool = tool.clone(), reason = why.code()), true),
            Event::Asked { tool, count, .. } => (
                "help-circle-filled",
                tr!("agent-link-log-request", tool = *tool, count = *count as i64),
                false,
            ),
            Event::Unasked { tool, count, .. } => ("check", tr!("agent-link-log-unasked", tool = *tool, count = *count as i64), false),
            Event::Answered { answer, .. } => match answer {
                Answer::Approved => ("check", tr!("agent-link-log-request-approved").to_owned(), false),
                Answer::Declined => ("x", tr!("agent-link-log-request-declined").to_owned(), true),
                Answer::Expired => ("clock-filled", tr!("agent-link-log-request-expired").to_owned(), true),
            },
            Event::JobEnded { state, .. } => ("circle-check-filled", tr!("agent-link-log-request-ended", state = *state), false),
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
    pub prompt: Option<(JobId, &'a Prompt)>,
    pub running: Option<Progress>,
    /// The things Undo would put back, at most.
    pub undo: Option<u32>,
    /// The name of one of the user's own things.
    pub names: &'a dyn Fn(Uuid) -> String,
    pub activity: &'a VecDeque<Row>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Accept,
    /// Refuse the connection, or end the session.
    Disconnect,
    Choose(Choice, bool),
    Answer(JobId, bool),
    /// Put back what the assistant changed last.
    Undo,
    OpenLog,
    ClearLog,
    Preferences,
}

/// What is asked, to tell one request from the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Connection,
    Job(JobId),
}

#[derive(Debug, Default)]
pub struct AgentLinkUi {
    /// The user read what an assistant can do, and said no.
    pub turned_down: bool,
    /// Since when the request on screen is there.
    since: Option<(Asked, Instant)>,
}

impl AgentLinkUi {
    /// Whether a click may accept what is asked: it was on screen for a
    /// moment. Another request, or a window closed and opened, starts again.
    fn settled(&mut self, asked: Option<Asked>, now: Instant) -> bool {
        let Some(asked) = asked else {
            self.since = None;
            return false;
        };
        match self.since {
            Some((known, since)) if known == asked => now.saturating_duration_since(since) >= SETTLE,
            _ => {
                self.since = Some((asked, now));
                false
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, p: &Palette, open: &mut bool, view: &View<'_>, now: Instant) -> Option<Action> {
        if !*open {
            self.since = None;
            return None;
        }
        let asked = match (&view.session, &view.prompt) {
            (Some(session), _) if !session.accepted => Some(Asked::Connection),
            (_, Some((job, _))) => Some(Asked::Job(*job)),
            _ => None,
        };
        let settled = self.settled(asked, now);
        let mut action = None;
        Floater::new(
            WINDOW,
            tr!("agent-link-title"),
            ctx.content_rect().center() - Vec2::new(220.0, 280.0),
            Vec2::new(440.0, 560.0),
        )
        .show(ctx, p, open, |ui| {
            let out = &mut action;
            match (&view.session, view.prompt) {
                (Some(session), _) if !session.accepted => connection(ui, p, session.client, settled, out),
                // alone, so that nothing else is read or clicked before it
                (Some(_), Some((job, prompt))) => request(ui, p, job, prompt, view.names, settled, out),
                (Some(session), None) => connected(ui, p, session, out),
                (None, _) => nobody(ui, p, view.listening, out),
            }
            changes(ui, p, view, out);
            widgets::divider(ui, p);
            activity(ui, p, view, out);
        });
        action
    }
}

/// A click of the mouse button itself: a key, or a program driving the
/// interface, does not accept anything here.
fn accepted(button: &egui::Response, settled: bool) -> bool {
    settled && button.clicked_by(egui::PointerButton::Primary)
}

fn heading(ui: &mut egui::Ui, p: &Palette, icon: &str, text: &str) {
    ui.horizontal(|ui| {
        widgets::glyph(ui, icon, p.violet_light, 18.0);
        ui.add(egui::Label::new(RichText::new(text).size(14.0).strong().color(p.ink)).wrap());
    });
}

fn note(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p.muted)).wrap());
}

fn connection(ui: &mut egui::Ui, p: &Palette, client: &str, settled: bool, out: &mut Option<Action>) {
    heading(ui, p, ICON, tr!("agent-link-asks"));
    ui.add(egui::Label::new(RichText::new(tr!("agent-link-calls-itself", client = client)).color(p.ink)).wrap());
    note(ui, p, tr!("agent-link-claim"));
    note(ui, p, tr!("agent-link-accept-means"));
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let allow = widgets::action_button_if(ui, p, "check", tr!("agent-link-allow"), ActionKind::Primary, BUTTON, settled);
        if accepted(&allow, settled) {
            *out = Some(Action::Accept);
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
    ui.add(egui::Label::new(RichText::new(tr!("agent-link-calls-itself", client = session.client)).color(p.ink)).wrap());
    ui.add_space(2.0);
    note(ui, p, tr!("agent-link-session-only"));
    let small = tr!("agent-link-small-changes-scope", cap = i64::from(SOFT_CAP));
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
/// it.
fn request(
    ui: &mut egui::Ui,
    p: &Palette,
    job: JobId,
    prompt: &Prompt,
    names: &dyn Fn(Uuid) -> String,
    settled: bool,
    out: &mut Option<Action>,
) {
    let look = prompt.kind == Kind::Look;
    let (icon, title, count) = if look {
        (
            "camera-filled",
            tr!("agent-link-look"),
            tr!("agent-link-look-count", count = prompt.count as i64),
        )
    } else {
        (
            "help-circle-filled",
            tr!("agent-link-change"),
            tr!("agent-link-change-things", count = prompt.count as i64),
        )
    };
    heading(ui, p, icon, title);
    ui.add(egui::Label::new(RichText::new(count).strong().color(p.ink)).wrap());
    if let Some(given) = prompt.given.filter(|given| *given != prompt.count) {
        note(ui, p, &tr!("agent-link-change-given", count = given as i64));
    }
    for line in prompt.lines.iter().chain(&prompt.query) {
        shown(ui, p, line);
    }
    if look {
        note(ui, p, tr!("agent-link-look-shows"));
    }
    if !prompt.samples.is_empty() {
        note(ui, p, &tr!("agent-link-change-among", names = prompt.samples.join(", ")));
    }
    if let Some(ids) = prompt.ids.as_deref().filter(|ids| ids.len() > prompt.samples.len()) {
        widgets::collapsing(ui, p, ("agent_link_all", job.0), tr!("agent-link-change-all"), false, |ui| {
            all_of(ui, p, ids, names);
        });
    }
    for (what, title) in [
        (Also::ComesOff, tr!("agent-link-comes-off")),
        (Also::Moves, tr!("agent-link-moves")),
    ] {
        effects(ui, p, prompt.also.iter().filter(|also| also.what == what), title);
    }
    if prompt.irreversible {
        ui.add(egui::Label::new(RichText::new(tr!("agent-link-change-irreversible")).color(p.danger)).wrap());
    }
    ui.horizontal_wrapped(|ui| {
        let approve = widgets::action_button_if(ui, p, "check", tr!("agent-link-approve"), ActionKind::Primary, BUTTON, settled);
        if accepted(&approve, settled) {
            *out = Some(Action::Answer(job, true));
        }
        if widgets::action_button(ui, p, "x", tr!("agent-link-decline"), ActionKind::Flat, BUTTON).clicked() {
            *out = Some(Action::Answer(job, false));
        }
        // the link can always be cut: the request ends with it, as declined
        if widgets::action_button(ui, p, "unlink", tr!("agent-link-disconnect"), ActionKind::Danger, BUTTON).clicked() {
            *out = Some(Action::Disconnect);
        }
    });
    // it ends by itself, and its button wakes up
    ui.ctx().request_repaint_after(SETTLE);
}

/// The names of all that would change, however many.
fn all_of(ui: &mut egui::Ui, p: &Palette, ids: &[Uuid], names: &dyn Fn(Uuid) -> String) {
    crate::ui::scroll_area::ScrollArea::vertical()
        .id_salt("agent-link-all")
        .max_height(140.0)
        .auto_shrink([false, true])
        .show_rows(ui, 16.0, ids.len(), |ui, rows| {
            for id in ids.get(rows).unwrap_or_default() {
                let name = aurora_mcp::one_line(&names(*id), 80);
                ui.add(egui::Label::new(RichText::new(name).size(12.0).color(p.ink)).truncate());
            }
        });
}

/// What else the change does, all of it, in sight without a click: the
/// assistant did not name it, and the user must not miss it. The window
/// scrolls when it is long.
fn effects<'a>(ui: &mut egui::Ui, p: &Palette, list: impl Iterator<Item = &'a Consequence>, title: &str) {
    let mut list = list.peekable();
    if list.peek().is_none() {
        return;
    }
    ui.add(egui::Label::new(RichText::new(title).strong().color(p.ink)).wrap());
    for also in list {
        ui.add(egui::Label::new(RichText::new(&also.name).size(12.0).color(p.ink)).wrap());
    }
}

/// What a line of a request says, by the tools' own words.
fn label_of(label: &'static str) -> &'static str {
    match label {
        "operation" => tr!("agent-link-line-operation"),
        "angle" => tr!("agent-link-line-angle"),
        "destination" => tr!("agent-link-line-destination"),
        "new_folder" => tr!("agent-link-line-new-folder"),
        "made_in" => tr!("agent-link-line-made-in"),
        "with_contents" => tr!("agent-link-line-with-contents"),
        "left_already_there" => tr!("agent-link-line-left-there"),
        "left_protected" => tr!("agent-link-line-left-protected"),
        "left_unknown" => tr!("agent-link-line-left-unknown"),
        "left_wrong_kind" => tr!("agent-link-line-left-kind"),
        "left_inside" => tr!("agent-link-line-left-inside"),
        "text" => tr!("agent-link-line-text"),
        "type" => tr!("agent-link-line-type"),
        "right" => tr!("agent-link-line-right"),
        "worn" => tr!("agent-link-line-worn"),
        "newer_than_days" => tr!("agent-link-line-newer"),
        "older_than_days" => tr!("agent-link-line-older"),
        "links" => tr!("agent-link-line-links"),
        "trash" => tr!("agent-link-line-trash"),
        "library" => tr!("agent-link-line-library"),
        "folder" => tr!("agent-link-line-folder"),
        "attach_to" => tr!("agent-link-line-attach-to"),
        "left_already_worn" => tr!("agent-link-line-left-worn"),
        "left_not_worn" => tr!("agent-link-line-left-not-worn"),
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
        "move_items" => tr!("agent-link-value-move-items"),
        "move_folders" => tr!("agent-link-value-move-folders"),
        "create_folder" => tr!("agent-link-value-create-folder"),
        "wear" => tr!("agent-link-value-wear"),
        "wear_replacing" => tr!("agent-link-value-wear-replacing"),
        "take_off" => tr!("agent-link-value-take-off"),
        "undo" => tr!("agent-link-value-undo"),
        "not_loaded" => tr!("agent-link-value-not-loaded"),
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
    if view.running.is_none() && view.undo.is_none() {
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
    if let Some(things) = view.undo {
        ui.horizontal_wrapped(|ui| {
            if widgets::action_button(ui, p, "arrow-back-up", tr!("agent-link-undo"), ActionKind::Flat, BUTTON).clicked() {
                *out = Some(Action::Undo);
            }
            note(ui, p, &tr!("agent-link-undo-scope", count = i64::from(things)));
        });
    }
}

/// One line of a request. The assistant's words are quoted, in another
/// colour, under a sentence that says whose they are.
fn shown(ui: &mut egui::Ui, p: &Palette, line: &Line) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(label_of(line.label)).size(12.0).color(p.muted));
        match &line.value {
            Shown::Label(value) => {
                ui.label(RichText::new(value_of(value)).color(p.ink));
            }
            Shown::Number(n) => {
                ui.label(RichText::new(n.to_string()).color(p.ink));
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
                if *characters > quoted.chars().count() {
                    ui.label(
                        RichText::new(tr!("agent-link-quoted-longer", count = *characters as i64))
                            .size(12.0)
                            .color(p.amber),
                    );
                }
            }
        }
    });
}

fn activity(ui: &mut egui::Ui, p: &Palette, view: &View<'_>, out: &mut Option<Action>) {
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
    crate::ui::scroll_area::ScrollArea::vertical()
        .id_salt("agent-link-activity")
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
            tr!("agent-link-disclosure-what"),
            tr!("agent-link-disclosure-provider"),
            tr!("agent-link-disclosure-can-change"),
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

#[cfg(test)]
mod tests;
