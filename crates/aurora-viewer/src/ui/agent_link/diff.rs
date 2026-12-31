//! What a request would change, as text, by place: these leave here, those
//! arrive there. The drawing every tool that changes something gets for its
//! `aurora_mcp::diff`, without a word of its own.

use super::{LIST, View, own_name, quoted, value};
use crate::theme::Palette;
use crate::ui::widgets;
use aurora_i18n::tr;
use aurora_mcp::approval::{Prompt, Shown};
use aurora_mcp::diff::{At, Becomes, Delta, Holds, Place, TagChange, TagPlace, Thing, Worn};
use aurora_mcp::job::JobId;
use egui::{RichText, Vec2};

/// The things in sight, shared by the places; the rest is one click away.
const THINGS: usize = 12;
/// The most of them one side of a place takes.
const SIDE: usize = 6;
/// The places in sight that gain things. As many that only lose some: past
/// that, they are one line, "From 312 folders".
const PLACES: usize = 6;
/// The height of a row.
const ROW: f32 = 18.0;
/// How far the things stand from the edge of their place.
const INDENT: f32 = 22.0;
/// The folders to make stand under the one that holds them, up to this many
/// deep; further, they say which one it is.
const DEEP: usize = 6;
/// The room for a count after the name of a place.
const COUNT: f32 = 44.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Leaves,
    Arrives,
}

impl Side {
    const ALL: [Side; 2] = [Side::Leaves, Side::Arrives];

    fn of(self, at: &At) -> &[usize] {
        match self {
            Side::Leaves => &at.leaves,
            Side::Arrives => &at.arrives,
        }
    }

    fn sign(self) -> (&'static str, char) {
        match self {
            Side::Leaves => ("minus", '\u{2212}'),
            Side::Arrives => ("plus", '+'),
        }
    }

    fn glyph(self, p: &Palette) -> (&'static str, egui::Color32) {
        (self.sign().0, self.color(p))
    }

    fn color(self, p: &Palette) -> egui::Color32 {
        match self {
            Side::Leaves => p.danger,
            Side::Arrives => p.success,
        }
    }
}

/// A row of the places out of sight.
#[derive(Debug, Clone, Copy)]
enum Row {
    Place(usize),
    Thing(usize, Side),
    /// A folder of `Prompt::sources`, and a thing that stays in it.
    Source(usize),
    Stays(usize),
}

/// Places under one line that opens.
#[derive(Debug, Default)]
pub(super) struct Folded {
    pub places: usize,
    /// Each place, then its things.
    rows: Vec<Row>,
}

impl Folded {
    fn push(&mut self, number: usize, at: &At) {
        self.places += 1;
        self.rows.push(Row::Place(number));
        for side in Side::ALL {
            self.rows.extend(side.of(at).iter().map(|n| Row::Thing(*n, side)));
        }
    }
}

/// What of a request is in sight, and where the rest is. Made once for a
/// request: a thousand things from hundreds of folders are not gone through
/// again at each frame.
#[derive(Debug, Default)]
pub(super) struct Layout {
    /// The places that only lose things, by their numbers.
    pub lose: Vec<usize>,
    pub more_lose: Folded,
    /// Those that gain some.
    pub gain: Vec<usize>,
    pub more_gain: Folded,
    /// The folders the things are in and stay in.
    pub sources: Folded,
    /// The sides in sight that have things.
    sides: usize,
    /// The places that lose things are all folders.
    from_folders: bool,
    /// What the folders that move hold, together; None: no folder moves.
    pub holds: Option<Holds>,
}

/// How many of `all` are in sight when there is room for `room`: never a
/// single one left out, whose place the line that says so would take.
fn in_sight(all: usize, room: usize) -> usize {
    if all <= room + 1 { all } else { room }
}

impl Layout {
    /// A folder to make is always in sight, for its name, and so are a tag,
    /// which is what the request is about, and the place of what must be.
    pub(super) fn of(prompt: &Prompt) -> Layout {
        let kept = |at: &At| {
            let mut things = at.leaves.iter().chain(&at.arrives);
            at.place.is_new() || matches!(at.place, Place::Tag(_)) || things.any(|n| prompt.diff[*n].in_sight())
        };
        let lose = prompt.places.iter().take_while(|at| at.only_loses()).count();
        let mut layout = Layout {
            from_folders: prompt.places[..lose].iter().all(|at| matches!(at.place, Place::Folder(_))),
            ..Layout::default()
        };
        // a few of hundreds of folders tell nothing: all of them, or a line;
        // and things that go to several folders read by where they go
        let sorted = layout.from_folders && prompt.places.len() - lose > 1;
        let room = if in_sight(lose, PLACES) == lose && !sorted { lose } else { 0 };
        for (n, at) in prompt.places[..lose].iter().enumerate() {
            if n < room || kept(at) {
                layout.lose.push(n);
            } else {
                layout.more_lose.push(n, at);
            }
        }
        let room = in_sight(prompt.places.len() - lose, PLACES);
        for (n, at) in prompt.places.iter().enumerate().skip(lose) {
            if n - lose < room || kept(at) {
                layout.gain.push(n);
            } else {
                layout.more_gain.push(n, at);
            }
        }
        let seen = layout.lose.iter().chain(&layout.gain);
        let sides = seen.flat_map(|at| Side::ALL.map(|side| side.of(&prompt.places[*at])));
        layout.sides = sides.filter(|side| !side.is_empty()).count();
        for (n, source) in prompt.sources.iter().enumerate() {
            layout.sources.places += 1;
            layout.sources.rows.push(Row::Source(n));
            layout.sources.rows.extend(source.things.iter().map(|n| Row::Stays(*n)));
        }
        for holds in prompt.diff.iter().filter_map(|delta| delta.holds) {
            *layout.holds.get_or_insert_default() += holds;
        }
        layout
    }
}

/// The things in sight on one side of a place: those that must be are first,
/// and all of them are there.
fn things_in_sight(diff: &[Delta], side: &[usize], sides: usize) -> usize {
    let kept = side.iter().take_while(|n| diff[**n].in_sight()).count();
    in_sight(side.len(), (THINGS / sides.max(1)).clamp(1, SIDE).max(kept))
}

/// What a folder holds: "10 items, 1 folder inside".
pub(super) fn holds_text(holds: Holds) -> String {
    if holds.partly {
        return tr!("agent-link-value-not-loaded").to_owned();
    }
    let items = tr!("agent-link-holds-items", count = holds.items as i64);
    let folders = tr!("agent-link-holds-folders", count = holds.folders as i64);
    match (holds.items, holds.folders) {
        (0, 0) => tr!("agent-link-holds-nothing").to_owned(),
        (_, 0) => items,
        (0, _) => folders,
        _ => tr!("agent-link-holds-both", items = items, folders = folders),
    }
}

/// Every tag that changes whole, each with what becomes of it: all of them,
/// as none of them can be known from the others.
fn whole_tags(ui: &mut egui::Ui, p: &Palette, changes: &[TagChange]) {
    for change in changes {
        let (under, items) = (change.under as i64, change.items as i64);
        let (under_shown, items_shown) = (aurora_i18n::integer(under), aurora_i18n::integer(items));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (icon, color) = match change.becomes {
                Becomes::Gone => Side::Leaves.glyph(p),
                Becomes::Renamed(_) | Becomes::Merged(_) => ("tag-filled", p.violet_light),
            };
            widgets::glyph(ui, icon, color, 15.0);
            pill(ui, p, &change.tag);
            if let Becomes::Renamed(to) | Becomes::Merged(to) = &change.becomes {
                widgets::glyph(ui, "arrow-right", p.muted, 15.0);
                tag_path(ui, p, to);
            }
        });
        let mut notes: Vec<String> = Vec::new();
        match &change.becomes {
            Becomes::Gone => {
                notes.push(tr!("agent-link-tag-items-lose", count = items, shown = items_shown));
                if under > 0 {
                    notes.push(tr!("agent-link-tag-under-deleted", count = under, shown = under_shown));
                }
            }
            Becomes::Renamed(_) => {
                if under > 0 {
                    notes.push(tr!("agent-link-tag-under-moves", count = under, shown = under_shown));
                }
            }
            Becomes::Merged(into) => {
                notes.push(if under > 0 {
                    tr!(
                        "agent-link-tag-items-go-under",
                        count = items,
                        shown = items_shown,
                        into = into.path()
                    )
                } else {
                    tr!("agent-link-tag-items-go", count = items, shown = items_shown, into = into.path())
                });
                notes.push(tr!(
                    "agent-link-tag-merged-gone",
                    count = under,
                    shown = under_shown,
                    tag = &*change.tag
                ));
                notes.push(tr!("agent-link-tag-merged-searches").to_owned());
            }
        }
        for text in notes {
            ui.horizontal(|ui| {
                ui.add_space(INDENT);
                super::note(ui, p, &text);
            });
        }
        ui.add_space(4.0);
    }
}

pub(super) fn show(ui: &mut egui::Ui, p: &Palette, job: JobId, prompt: &Prompt, layout: &Layout, view: &View<'_>) {
    whole_tags(ui, p, &prompt.tags);
    if prompt.places.is_empty() {
        return;
    }
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let title = match &prompt.sources[..] {
            [one] => {
                let name = aurora_mcp::one_line(&(view.places)(&Place::Folder(one.folder)), 120);
                tr!("agent-link-diff-from-folder", place = name)
            }
            all => {
                let count = all.len() as i64;
                tr!("agent-link-tags-in-folders", count = count, shown = aurora_i18n::integer(count))
            }
        };
        folded(ui, p, ("agent_link_stays", job.0), title, prompt, &layout.sources, view);
        for number in &layout.lose {
            one_place(ui, p, job, prompt, layout, *number, view);
        }
        let count = layout.more_lose.places as i64;
        let title = match (layout.lose.is_empty(), layout.from_folders) {
            (true, true) if count == 1 => {
                let name = aurora_mcp::one_line(&(view.places)(&prompt.places[0].place), 120);
                tr!("agent-link-diff-from-folder", place = name)
            }
            (false, _) => tr!("agent-link-diff-more-places", count = count),
            (true, true) => tr!("agent-link-diff-from-folders", count = count),
            (true, false) => tr!("agent-link-diff-from-places", count = count),
        };
        folded(ui, p, ("agent_link_from", job.0), title, prompt, &layout.more_lose, view);
        for number in &layout.gain {
            one_place(ui, p, job, prompt, layout, *number, view);
        }
        let title = tr!("agent-link-diff-more-places", count = layout.more_gain.places as i64);
        folded(ui, p, ("agent_link_more_places", job.0), title, prompt, &layout.more_gain, view);
    });
}

/// A place in sight, and the first of its things: a folder to make in another
/// one stands under it.
fn one_place(ui: &mut egui::Ui, p: &Palette, job: JobId, prompt: &Prompt, layout: &Layout, number: usize, view: &View<'_>) {
    let depth = prompt.places[number].place.depth().min(DEEP);
    let mut rect = ui.available_rect_before_wrap();
    rect.min.x += INDENT * depth as f32;
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        place_and_things(ui, p, job, prompt, layout, number, view);
    });
}

fn place_and_things(ui: &mut egui::Ui, p: &Palette, job: JobId, prompt: &Prompt, layout: &Layout, number: usize, view: &View<'_>) {
    let at = &prompt.places[number];
    let cut = |side: Side| {
        let all = side.of(at);
        all.split_at(things_in_sight(&prompt.diff, all, layout.sides))
    };
    // how many there are, once they are not all there to count
    place(ui, p, at, Side::ALL.into_iter().filter(|side| !cut(*side).1.is_empty()), view);
    for side in Side::ALL {
        let (first, others) = cut(side);
        for n in first {
            thing(ui, p, &prompt.diff[*n], Some(side), view);
        }
        if others.is_empty() {
            continue;
        }
        let more = tr!("agent-link-diff-more", count = others.len() as i64);
        widgets::collapsing(ui, p, ("agent_link_more", job.0, number, side == Side::Leaves), more, false, |ui| {
            list(ui, others.len(), &mut |ui, n| {
                thing(ui, p, &prompt.diff[others[n]], Some(side), view)
            });
        });
    }
    ui.add_space(4.0);
}

/// Places under a line that says how many they are, and opens.
fn folded(ui: &mut egui::Ui, p: &Palette, id: (&str, u64), title: String, prompt: &Prompt, folded: &Folded, view: &View<'_>) {
    if folded.places == 0 {
        return;
    }
    widgets::collapsing(ui, p, id, title, false, |ui| {
        list(ui, folded.rows.len(), &mut |ui, n| match folded.rows[n] {
            Row::Place(at) => place(ui, p, &prompt.places[at], Side::ALL.into_iter(), view),
            Row::Thing(n, side) => thing(ui, p, &prompt.diff[n], Some(side), view),
            Row::Source(n) => source(ui, p, prompt.sources[n].folder, view),
            Row::Stays(n) => thing(ui, p, &prompt.diff[n], None, view),
        });
    });
    ui.add_space(4.0);
}

/// A long list: it scrolls, and draws what is in sight of it only.
fn list(ui: &mut egui::Ui, count: usize, row: &mut dyn FnMut(&mut egui::Ui, usize)) {
    crate::ui::scroll_area::ScrollArea::vertical()
        .id_salt("agent-link-diff")
        .max_height(LIST)
        .auto_shrink([false, true])
        .show_rows(ui, ROW, count, |ui, rows| rows.for_each(|n| row(ui, n)));
}

/// One line, of a height that does not change.
fn row(ui: &mut egui::Ui, content: &mut dyn FnMut(&mut egui::Ui)) {
    let size = Vec2::new(ui.available_width(), ROW);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(size);
        ui.spacing_mut().item_spacing.x = 6.0;
        content(ui);
    });
}

fn tag(ui: &mut egui::Ui, p: &Palette, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(widgets::row_tag_width(ui, text), ROW), egui::Sense::hover());
    widgets::paint_row_tag(ui, p, text, false, rect.left(), rect.center().y);
}

/// How many things leave a place, or arrive there: "+987".
fn count(ui: &mut egui::Ui, p: &Palette, side: Side, at: &At) {
    let count = side.of(at).len();
    if count > 0 {
        let text = format!("{}{count}", side.sign().1);
        ui.add(egui::Label::new(RichText::new(text).size(12.0).strong().color(side.color(p))).extend());
    }
}

/// The name of a place, above its things, and how many they are on `sides`.
fn place(ui: &mut egui::Ui, p: &Palette, at: &At, sides: impl Iterator<Item = Side>, view: &View<'_>) {
    let place = &at.place;
    let icon = match place {
        Place::Nowhere => return,
        Place::Folder(_) => "folder-filled",
        Place::NewFolder { .. } => "folder-plus",
        Place::Worn(Worn::Point(_) | Worn::WhereLast) => "paperclip",
        Place::Worn(Worn::Layer(_)) => "shirt-filled",
        Place::Tag(tag) => return tag_place(ui, p, tag, at, sides),
    };
    let name = aurora_mcp::one_line(&(view.places)(place), 120);
    if let Place::NewFolder { name: new, within } = place {
        let within = match &**within {
            Place::NewFolder { name: parent, .. } => (place.depth() > DEEP).then(|| quoted(parent)),
            _ => Some(name),
        };
        // (all of the name, on two lines if it must)
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            widgets::glyph(ui, icon, p.violet_light, 15.0);
            tag(ui, p, tr!("agent-link-diff-new"));
            value(ui, p, new);
            within_and_count(ui, p, within, sides.map(|side| (side, side.of(at).len())));
        });
        return;
    }
    let sides: Vec<Side> = sides.filter(|side| !side.of(at).is_empty()).collect();
    row(ui, &mut |ui| {
        widgets::glyph(ui, icon, p.violet_light, 15.0);
        let room = COUNT * sides.len() as f32;
        cut_name(ui, RichText::new(name.as_str()).strong().color(p.ink), room);
        sides.iter().for_each(|side| count(ui, p, *side, at));
    });
}

/// A tag, as the viewer draws one wherever it shows it.
fn pill(ui: &mut egui::Ui, p: &Palette, label: &str) {
    let pill = widgets::TagPill {
        label,
        max_width: ui.max_rect().width() - COUNT,
        ..widgets::TagPill::default()
    };
    widgets::tag_pill(ui, p, &pill);
}

/// A tag; what of it is new is the assistant's, and is quoted whole.
fn tag_path(ui: &mut egui::Ui, p: &Palette, place: &TagPlace) {
    let (known, new) = place.parts();
    if place.is_new() {
        tag(ui, p, tr!("agent-link-diff-new"));
    }
    if !known.is_empty() {
        pill(ui, p, known);
    }
    if place.is_new() {
        // the dot says that it goes on
        let text = if known.is_empty() { new.to_owned() } else { format!(".{new}") };
        let characters = text.chars().count();
        value(ui, p, &Shown::FromAssistant { quoted: text, characters });
    }
}

/// A tag that things get or lose, and how many of them.
fn tag_place(ui: &mut egui::Ui, p: &Palette, place: &TagPlace, at: &At, sides: impl Iterator<Item = Side>) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        widgets::glyph(ui, "tag-filled", p.violet_light, 15.0);
        tag_path(ui, p, place);
        for side in sides {
            let count = side.of(at).len();
            if count > 0 {
                let text = format!("{}{}", side.sign().1, aurora_i18n::integer(count as i64));
                ui.add(egui::Label::new(RichText::new(text).size(12.0).strong().color(side.color(p))).extend());
            }
        }
    });
}

/// A folder the things stay in.
fn source(ui: &mut egui::Ui, p: &Palette, folder: uuid::Uuid, view: &View<'_>) {
    let name = aurora_mcp::one_line(&(view.places)(&Place::Folder(folder)), 120);
    row(ui, &mut |ui| {
        widgets::glyph(ui, "folder-filled", p.violet_light, 15.0);
        cut_name(ui, RichText::new(name.as_str()).strong().color(p.ink), 0.0);
    });
}

/// Where a folder is made and how many things go in it, in one piece: the
/// count never starts a line alone.
fn within_and_count(ui: &mut egui::Ui, p: &Palette, within: Option<String>, sides: impl Iterator<Item = (Side, usize)>) {
    let mut job = egui::text::LayoutJob::default();
    let mut add = |text: RichText| {
        text.size(12.0)
            .append_to(&mut job, ui.style(), egui::FontSelection::Default, egui::Align::Center);
    };
    let mut gap = "";
    if let Some(place) = within {
        add(RichText::new(tr!("agent-link-diff-within", place = place)).color(p.muted));
        // (a line does not end here)
        gap = "\u{a0}\u{a0}";
    }
    for (side, count) in sides.filter(|(_, count)| *count > 0) {
        add(RichText::new(format!("{gap}{}{count}", side.sign().1))
            .strong()
            .color(side.color(p)));
        gap = "\u{a0}\u{a0}";
    }
    if !job.is_empty() {
        job.wrap.max_width = ui.max_rect().width();
        let galley = ui.painter().layout_job(job);
        ui.label(galley);
    }
}

/// A name on the line, cut to leave `room` after it.
fn cut_name(ui: &mut egui::Ui, name: RichText, room: f32) {
    ui.scope(|ui| {
        ui.set_max_width((ui.available_width() - room).max(0.0));
        ui.add(egui::Label::new(name).truncate());
    });
}

/// `side`: it leaves the place above it, or arrives there; None: it stays.
fn thing(ui: &mut egui::Ui, p: &Palette, delta: &Delta, side: Option<Side>, view: &View<'_>) {
    let sign = |ui: &mut egui::Ui| {
        if let Some(side) = side {
            widgets::glyph(ui, side.sign().0, side.color(p), 13.0);
        }
    };
    // what the call did not name says so
    let too = match (delta.along, &delta.to) {
        (false, _) => None,
        (true, Place::Nowhere) => Some(tr!("agent-link-diff-comes-off-too")),
        (true, _) => Some(tr!("agent-link-diff-moves-too")),
    };
    let id = match &delta.thing {
        Thing::Own(id) => *id,
        // (never in a long list, whose rows are of one height)
        Thing::Other(name) => {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_space(INDENT);
                sign(ui);
                if let (Place::Nowhere, Place::Folder(_)) = (&delta.from, &delta.to) {
                    tag(ui, p, tr!("agent-link-diff-new"));
                }
                value(ui, p, name);
                if let Some(too) = too {
                    tag(ui, p, too);
                }
            });
            return;
        }
    };
    row(ui, &mut |ui| {
        ui.add_space(INDENT);
        sign(ui);
        let name = RichText::new(own_name(id, view.names)).size(12.5).color(p.ink);
        let gap = ui.spacing().item_spacing.x;
        let holds = delta.holds.map(|holds| {
            let font = egui::FontId::proportional(12.0);
            ui.painter().layout_no_wrap(holds_text(holds), font, p.muted)
        });
        let room = too.map_or(0.0, |too| widgets::row_tag_width(ui, too) + gap) + holds.as_ref().map_or(0.0, |text| text.size().x + gap);
        cut_name(ui, name, room);
        if let Some(holds) = holds {
            ui.label(holds);
        }
        if let Some(too) = too {
            tag(ui, p, too);
        }
    });
}
