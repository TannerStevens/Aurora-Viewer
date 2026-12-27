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
use aurora_mcp::approval::{Line, Prompt, Shown};
use aurora_mcp::audit::{Answer, End, Event, Record};
use aurora_mcp::job::JobId;
use aurora_mcp::session::Choice;
use egui::{RichText, Vec2};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const WINDOW: &str = "agent_link";
/// The assistant, wherever the interface names it.
pub const ICON: &str = "robot";
/// How long a request is on screen before it can be accepted.
const SETTLE: Duration = Duration::from_millis(700);
const BUTTON: Vec2 = Vec2::new(0.0, 26.0);

/// One line of the activity.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    unix: u64,
    icon: &'static str,
    text: String,
    refused: bool,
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
            Event::Sent { tool, body } => {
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
                tr!("agent-link-log-asked", tool = *tool, count = *count as i64),
                false,
            ),
            Event::Answered { answer, .. } => match answer {
                Answer::Approved => ("check", tr!("agent-link-log-approved").to_owned(), false),
                Answer::Declined => ("x", tr!("agent-link-log-declined").to_owned(), true),
                Answer::Expired => ("clock-filled", tr!("agent-link-log-expired").to_owned(), true),
            },
            Event::JobEnded { state, .. } => ("circle-check-filled", tr!("agent-link-log-job", state = *state), false),
            Event::Undone { .. } => ("arrow-back-up", tr!("agent-link-log-undone").to_owned(), false),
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
        Row {
            unix: record.unix,
            icon,
            text,
            refused,
        }
    }
}

fn choice_label(name: &str) -> String {
    match name {
        "world_read" => tr!("agent-link-world-read").to_owned(),
        "texts_of_others" => tr!("agent-link-texts-of-others").to_owned(),
        "friends_and_places" => tr!("agent-link-friends-and-places").to_owned(),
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
}

pub struct View<'a> {
    pub listening: bool,
    pub session: Option<SessionView<'a>>,
    pub prompt: Option<(JobId, &'a Prompt)>,
    pub activity: &'a VecDeque<Row>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Accept,
    /// Refuse the connection, or end the session.
    Disconnect,
    Choose(Choice, bool),
    Answer(JobId, bool),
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
            ctx.content_rect().center() - Vec2::new(220.0, 240.0),
            Vec2::new(440.0, 480.0),
        )
        .show(ctx, p, open, |ui| {
            let out = &mut action;
            match &view.session {
                Some(session) if !session.accepted => connection(ui, p, session.client, settled, out),
                Some(session) => connected(ui, p, session, out),
                None => nobody(ui, p, view.listening, out),
            }
            if let Some((job, prompt)) = view.prompt {
                widgets::divider(ui, p);
                request(ui, p, job, prompt, settled, out);
            }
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
    ] {
        let mut value = on;
        widgets::switch_labeled_wrapped(ui, p, &mut value, label);
        note(ui, p, hint);
        if value != on {
            *out = Some(Action::Choose(choice, value));
        }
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

/// A change to approve: what the viewer understood of it.
fn request(ui: &mut egui::Ui, p: &Palette, job: JobId, prompt: &Prompt, settled: bool, out: &mut Option<Action>) {
    heading(ui, p, "help-circle-filled", tr!("agent-link-change"));
    ui.label(RichText::new(tr!("agent-link-change-count", tool = prompt.tool, count = prompt.count as i64)).color(p.ink));
    for line in prompt.lines.iter().chain(&prompt.query) {
        shown(ui, p, line);
    }
    if !prompt.samples.is_empty() {
        note(ui, p, &tr!("agent-link-change-among", names = prompt.samples.join(", ")));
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
    });
    // it ends by itself, and its button wakes up
    ui.ctx().request_repaint_after(SETTLE);
}

/// One line of a request. The assistant's words are quoted, in another
/// colour, under a sentence that says whose they are.
fn shown(ui: &mut egui::Ui, p: &Palette, line: &Line) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(line.label).size(12.0).color(p.muted));
        match &line.value {
            Shown::Label(label) => {
                ui.label(RichText::new(*label).color(p.ink));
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
            }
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
            tr!("agent-link-disclosure-never"),
            tr!("agent-link-disclosure-log"),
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
