//! The completion under a field that takes a tag's path: the values of the
//! smart search's Tag rules (rule builder and chip menu). Its parts (keys,
//! rows, overlay) are apart so another field, with rows of its own, uses them
//! too. Aurora's own feature, no Legacy Viewer source.

use super::Palette;
use super::smart::{self, Rule};
use crate::ui::{menu, widgets};
use crate::world::inventory::tags::Tags;
use egui::{Rect, Vec2};

/// The paths offered at most.
const SHOWN: usize = 8;
/// The list's width at least, in its overlay.
const LIST_WIDTH: f32 = 220.0;

/// Where the rows go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum List {
    /// In an overlay under the field.
    Popup,
    /// Right after the field: inside a menu, where an overlay of its own
    /// would count as outside and close it.
    Inline,
}

/// What the keys asked of a list this frame.
#[derive(Default)]
pub(super) struct Keys {
    /// Enter or Tab on the highlighted row.
    pub chosen: Option<usize>,
    /// Escape.
    pub escaped: bool,
}

/// Takes the list's keys, before the field is drawn (it would give up its
/// focus on Enter): Up and Down move `picked` among `rows` rows, Enter and
/// Tab choose it. With nothing highlighted (`None`) Enter stays the field's.
pub(super) fn keys(ui: &egui::Ui, rows: usize, picked: &mut Option<usize>) -> Keys {
    let mut keys = Keys::default();
    if rows == 0 {
        return keys;
    }
    ui.input_mut(|input| {
        let none = egui::Modifiers::NONE;
        if input.consume_key(none, egui::Key::ArrowDown) {
            *picked = Some(picked.map_or(0, |at| (at + 1) % rows));
        }
        if input.consume_key(none, egui::Key::ArrowUp) {
            *picked = Some(picked.map_or(rows - 1, |at| (at + rows - 1) % rows));
        }
        if let Some(at) = *picked
            && (input.consume_key(none, egui::Key::Enter) || input.consume_key(none, egui::Key::Tab))
        {
            keys.chosen = Some(at.min(rows - 1));
        }
        keys.escaped = input.consume_key(none, egui::Key::Escape);
    });
    keys
}

/// What the hover of a row says; empty for nothing.
pub(super) type About<'a> = &'a dyn Fn(usize) -> &'a str;

/// The rows where `ui` is; the one clicked.
fn rows(ui: &mut egui::Ui, p: &Palette, labels: &[&str], about: About, picked: Option<usize>) -> Option<usize> {
    let mut clicked = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, label) in labels.iter().enumerate() {
            let row = menu::suggestion_row(ui, p, "tags-filled", label, "", picked == Some(i));
            if row.clicked() {
                clicked = Some(i);
            }
            if !about(i).is_empty() {
                row.on_hover_text(about(i));
            }
        }
    });
    clicked
}

/// The rows in an overlay under `field`; the one clicked.
pub(super) fn popup(
    ui: &egui::Ui,
    p: &Palette,
    id: egui::Id,
    field: Rect,
    labels: &[&str],
    about: About,
    picked: Option<usize>,
) -> Option<usize> {
    let mut clicked = None;
    egui::Area::new(id)
        .fade_in(false)
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::LEFT_TOP)
        .fixed_pos(field.left_bottom() + Vec2::new(0.0, 4.0))
        .show(ui.ctx(), |ui| {
            widgets::overlay(ui, p, egui::Margin::same(4), |ui| {
                ui.set_min_width(field.width().max(LIST_WIDTH));
                clicked = rows(ui, p, labels, about, picked);
            });
        });
    clicked
}

/// The paths offered for what a rule's field holds: none for a pattern, which
/// a completion would replace, nor when the only one is what is typed.
fn candidates(tags: &Tags, typed: &str) -> Vec<String> {
    if typed.contains(['*', '?']) {
        return Vec::new();
    }
    let found: Vec<String> = tags
        .complete(typed, SHOWN)
        .into_iter()
        .map(|tag| tags.path(tag).as_str().to_owned())
        .collect();
    match found.as_slice() {
        [only] if only == typed => Vec::new(),
        _ => found,
    }
}

/// A rule's tag field, `size` large, with its completion while it has the
/// focus.
pub(super) fn value_field(
    ui: &mut egui::Ui,
    p: &Palette,
    tags: &Tags,
    text: &mut String,
    size: Vec2,
    hint: &str,
    list: List,
) -> egui::Response {
    let id = ui.make_persistent_id("tag_value");
    let focused = ui.memory(|m| m.has_focus(id));
    let mut picked: Option<usize> = ui.data(|d| d.get_temp(id)).unwrap_or(Some(0));
    let offered = if focused { candidates(tags, text) } else { Vec::new() };
    let pressed = keys(ui, offered.len(), &mut picked);
    let mut chosen = pressed.chosen.and_then(|i| offered.get(i).cloned());
    let field = ui.add_sized(
        size,
        egui::TextEdit::singleline(text)
            .id(id)
            .hint_text(hint)
            .align(egui::Align2::LEFT_CENTER),
    );
    if field.changed() {
        picked = Some(0);
    }
    let offered = if focused { candidates(tags, text) } else { Vec::new() };
    if !offered.is_empty() {
        let labels: Vec<&str> = offered.iter().map(String::as_str).collect();
        let clicked = match list {
            List::Popup => popup(ui, p, id.with("list"), field.rect, &labels, &|_| "", picked),
            List::Inline => rows(ui, p, &labels, &|_| "", picked),
        };
        chosen = chosen.or_else(|| clicked.and_then(|i| offered.get(i).cloned()));
    }
    if chosen.is_some() || pressed.escaped {
        ui.memory_mut(|m| m.surrender_focus(id));
    }
    let mut field = field;
    if let Some(path) = chosen {
        *text = path;
        picked = Some(0);
        field.mark_changed();
    }
    ui.data_mut(|d| d.insert_temp(id, picked));
    field
}

/// A tag rule's value as a chip or a summary shows it: one naming no tag
/// says so.
pub(super) fn shown_value(rule: &Rule, tags: &Tags) -> String {
    if smart::tag_unknown(rule, tags) {
        aurora_i18n::tr!("inventory-smart-tag-unknown", tag = rule.text.trim())
    } else {
        rule.text.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::inventory::tags::{Change, TagPath};

    fn tags() -> Tags {
        let mut tags = Tags::memory();
        for path in ["clothing", "clothing.shirt", "demo"] {
            let tag = TagPath::parse(path).unwrap();
            tags.apply(Change::Create { tag }).unwrap();
        }
        tags
    }

    #[test]
    fn candidates_leave_patterns_and_finished_paths_alone() {
        let tags = tags();
        assert_eq!(candidates(&tags, "clo"), ["clothing", "clothing.shirt"]);
        assert_eq!(candidates(&tags, "shi"), ["clothing.shirt"]);
        assert!(candidates(&tags, "demo").is_empty());
        assert!(candidates(&tags, "clothing.*").is_empty());
    }

    /// One frame of the field, focused from the first, with `events`.
    fn frame(ctx: &egui::Context, tags: &Tags, text: &mut String, list: List, events: Vec<egui::Event>) -> egui::FullOutput {
        let p = crate::theme::Theme::default().palette();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(400.0))),
            events,
            ..Default::default()
        };
        crate::ui::login::test_output(ctx.run_ui(input, |ui| {
            let field = value_field(ui, &p, tags, text, Vec2::new(200.0, 24.0), "", list);
            if ui.data(|d| d.get_temp::<bool>(egui::Id::unique("focused_once"))).is_none() {
                field.request_focus();
                ui.data_mut(|d| d.insert_temp(egui::Id::unique("focused_once"), true));
            }
        }))
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn enter_takes_the_highlighted_path() {
        let tags = tags();
        for list in [List::Popup, List::Inline] {
            let ctx = egui::Context::default();
            let mut text = "clo".to_owned();
            frame(&ctx, &tags, &mut text, list, Vec::new());
            frame(&ctx, &tags, &mut text, list, Vec::new());
            frame(&ctx, &tags, &mut text, list, vec![key(egui::Key::ArrowDown)]);
            frame(&ctx, &tags, &mut text, list, vec![key(egui::Key::Enter)]);
            assert_eq!(text, "clothing.shirt");
        }
    }

    /// The field gives up its focus on a click elsewhere: the list must still
    /// take the click on its row.
    #[test]
    fn a_click_on_a_row_takes_its_path() {
        let tags = tags();
        for list in [List::Popup, List::Inline] {
            let ctx = egui::Context::default();
            let mut text = "clo".to_owned();
            frame(&ctx, &tags, &mut text, list, Vec::new());
            frame(&ctx, &tags, &mut text, list, Vec::new());
            let shown = frame(&ctx, &tags, &mut text, list, Vec::new());
            let at = text_position(&shown, "clothing.shirt").expect("the row is drawn");
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(&ctx, &tags, &mut text, list, vec![egui::Event::PointerMoved(at), button(true)]);
            frame(&ctx, &tags, &mut text, list, vec![button(false)]);
            assert_eq!(text, "clothing.shirt");
        }
    }

    /// The middle of the text `wanted` among what the frame drew.
    fn text_position(output: &egui::FullOutput, wanted: &str) -> Option<egui::Pos2> {
        output.shapes.iter().find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == wanted => Some(text.pos + text.galley.size() / 2.0),
            _ => None,
        })
    }
}
