//! The windows of the user's own tags (`world::inventory::tags`): the "Tags"
//! editor, which gives tags to the selected items and manages all of them,
//! and the row of tags of the details pane and of the properties. Aurora's
//! own feature: no reference viewer has one. Nothing here is sent anywhere.
//!
//! What a frame keeps names tags by their path: an id can go (a deleted tag
//! an undo brings back has another).

pub(crate) mod file;

use super::tag_complete;
use super::*;
use crate::ui::scroll_area::ScrollArea;
use crate::ui::widgets::{self, ActionKind, Floater, TagPill};
use crate::world::inventory::tags::lost::{Found, Lost, lost, whole};
use crate::world::inventory::tags::{
    Change, MAX_DESCRIPTION, MAX_PATH, MAX_SEGMENT, MAX_SEGMENTS, PathError, Refused, Snapshot, TagPath, Tags, described, snapshot,
    taggable,
};
use egui::Sense;
use std::collections::{BTreeMap, HashMap};

/// The paths offered under the add field, "Create" apart.
const OFFERED: usize = 8;
const SIZE: Vec2 = Vec2::new(380.0, 460.0);
/// The tags of the selection scroll past three lines of pills.
const PILLS: f32 = 3.0 * widgets::TAG_PILL + 2.0 * GAP;
const GAP: f32 = 4.0;
const ROW: f32 = 24.0;
/// The marks of a tag that has a description or a notecard, after its count.
const GLYPH: f32 = 18.0;
const DESCRIPTION: &str = "info-circle-filled";
const NOTECARD: &str = "file-text-filled";
/// The lost items in sight, the others being scrolled to.
const LOST_ROWS: f32 = 5.0;
/// The lines of pills of the details and the properties.
const LINES: usize = 2;

/// Browses `tag` in this window: the items tagged it or under it, in place
/// of the search typed, the advanced search or an item's links. The types,
/// rights and other quick filters stay.
pub(crate) fn browse(inv: &Inventory, st: &mut InventoryUi, prefs: &InventoryPreferences, tag: &TagPath) {
    // first: the search to leave is the main tab's
    aurora::browse(st, prefs, aurora::base(inv, st));
    enter(st, prefs, tag.clone());
    // (after: leaving the advanced search puts back the text typed before)
    st.search.clear();
}

/// Searches the inventory of this window for `name`, in place of what it was
/// searched for. The quick filters stay.
pub(crate) fn find_name(inv: &Inventory, st: &mut InventoryUi, prefs: &mut InventoryPreferences, name: &str) {
    aurora::browse(st, prefs, aurora::base(inv, st));
    leave_search(st, prefs);
    st.tag_view = None;
    prefs.search_field = view::SearchField::Name;
    st.search = name.to_owned();
    st.fetch_all = true;
    st.view_changed();
}

/// Out of the advanced search and an item's links.
fn leave_search(st: &mut InventoryUi, prefs: &InventoryPreferences) {
    controls::init_filters(st, prefs);
    st.leave_advanced();
    if st.links_filter.take().is_some() {
        st.restore_saved_filters();
    }
}

/// `tag` shown in the main tab, out of the advanced search and an item's
/// links; the text typed narrows it.
pub(super) fn enter(st: &mut InventoryUi, prefs: &InventoryPreferences, tag: TagPath) {
    leave_search(st, prefs);
    st.tag_view = Some(tag);
    st.fetch_all = true;
}

/// [`browse`] asked from a dialog: its window may have no list of its own (a
/// host's, one opened for the dialog alone) or be closed, and the main one
/// then shows the items.
pub(super) fn browse_from(inv: &Inventory, st: &mut InventoryUi, prefs: &InventoryPreferences, tag: TagPath, actions: &mut Vec<InvAction>) {
    if hosted_panel(st.ui_id) || !st.was_open {
        actions.push(InvAction::SearchTag(tag));
    } else {
        browse(inv, st, prefs, &tag);
    }
}

fn find_from(inv: &Inventory, st: &mut InventoryUi, prefs: &mut InventoryPreferences, name: String, actions: &mut Vec<InvAction>) {
    if hosted_panel(st.ui_id) || !st.was_open {
        actions.push(InvAction::SearchName(name));
    } else {
        find_name(inv, st, prefs, &name);
    }
}

/// Opens the editor on `ids`: it follows the selection they are of. An entry
/// that is not selected keeps it to itself.
pub(super) fn open(st: &mut InventoryUi, ids: &[Uuid]) {
    let target = match ids {
        [id] if !st.selection.contains(id) => Target::Item(*id),
        _ => Target::Selection,
    };
    st.tag_editor = Some(Editor::new(target));
}

/// Opens the editor on this item, whatever is selected (its properties).
pub(super) fn open_item(st: &mut InventoryUi, id: Uuid) {
    st.tag_editor = Some(Editor::new(Target::Item(id)));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Selection,
    Item(Uuid),
}

/// What the summary was made of: the target, its entries (how many, and the
/// sum of their ids, which no order changes), the inventory and the tags.
type Key = (Target, usize, u128, u64, u64);

/// The editor's items and their tags.
#[derive(Default)]
struct Summary {
    /// The name of the one item.
    name: Option<String>,
    /// Each item once: an entry that shows it (a link or itself), and its id.
    items: Vec<(Uuid, Uuid)>,
    /// The one item, when it is a notecard: what a tag can be linked to.
    notecard: Option<Uuid>,
    /// The tags some of them have, by path, and how many have it.
    tags: Vec<(TagPath, usize)>,
    /// These and the ones above them, by path, and how many items have it or
    /// one under it.
    covered: Vec<(TagPath, usize)>,
}

/// Which of the selected items have a tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tick {
    /// None, nor one under it.
    None,
    /// None has it itself, but some have one under it, which says as much.
    Covered,
    /// Some have it itself.
    Some,
    /// All have it itself.
    All,
}

/// What a click on the row of a tag does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Click {
    /// Gives it to these many: the items that have neither it nor one under
    /// it, for which it would say nothing new.
    Give(usize),
    /// There is none of those: takes it off these many, which have it itself.
    Take(usize),
    /// Every item has one under it.
    Nothing,
}

fn count_of(counts: &[(TagPath, usize)], tag: &TagPath) -> usize {
    counts.binary_search_by(|(other, _)| other.cmp(tag)).map_or(0, |at| counts[at].1)
}

impl Summary {
    fn tick(&self, tag: &TagPath) -> Tick {
        match count_of(&self.tags, tag) {
            0 if count_of(&self.covered, tag) > 0 => Tick::Covered,
            0 => Tick::None,
            some if some < self.items.len() => Tick::Some,
            _ => Tick::All,
        }
    }

    fn click(&self, tag: &TagPath) -> Click {
        match (self.items.len() - count_of(&self.covered, tag), count_of(&self.tags, tag)) {
            (0, 0) => Click::Nothing,
            (0, some) => Click::Take(some),
            (left, _) => Click::Give(left),
        }
    }

    /// `tag` off the items that have it.
    fn unassign(&self, tag: TagPath) -> Change {
        Change::Unassign {
            items: self.items.iter().map(|(_, item)| *item).collect(),
            tag,
        }
    }

    /// What a click on the row of `tag` does, after what covers the tag.
    fn click_help(&self, tick: Tick, tag: &TagPath) -> String {
        let all = self.items.len();
        let click = match self.click(tag) {
            Click::Give(left) if left == all => aurora_i18n::tr!("inventory-tags-row-give").to_owned(),
            Click::Give(left) => aurora_i18n::tr!("inventory-tags-row-give-rest", count = left),
            Click::Take(some) if some == all => aurora_i18n::tr!("inventory-tags-row-take").to_owned(),
            Click::Take(some) => aurora_i18n::tr!("inventory-tags-row-take-some", count = some),
            Click::Nothing => aurora_i18n::tr!("inventory-tags-row-nothing").to_owned(),
        };
        let mut under = self.under(tag);
        let Some(first) = under.next().filter(|_| tick == Tick::Covered) else {
            return click;
        };
        let covered = match under.count() {
            0 => aurora_i18n::tr!("inventory-tags-row-covered", tag = first.as_str()),
            more => aurora_i18n::tr!("inventory-tags-row-covered-more", tag = first.as_str(), count = more),
        };
        format!("{covered}\n{click}")
    }

    /// The tags the items have under `tag`.
    fn under<'a>(&'a self, tag: &'a TagPath) -> impl Iterator<Item = &'a TagPath> {
        self.tags
            .iter()
            .map(|(other, _)| other)
            .filter(move |other| *other != tag && other.is_or_under(tag))
    }
}

/// A row of "All tags", and of the tags of Aurora's column.
pub(super) struct Node {
    pub(super) path: TagPath,
    pub(super) depth: usize,
    /// The items that have it or a tag under it, each once: what a search of
    /// the tag finds, and what deleting it asks about.
    pub(super) items: usize,
    /// It has tags under it.
    pub(super) branch: bool,
    pub(super) description: String,
    /// The item of the notecard linked to it.
    notecard: Option<Uuid>,
}

/// A notecard linked to a tag.
#[derive(Clone, Debug, PartialEq)]
enum Card {
    /// In the inventory, under this name.
    There(String),
    /// Not there, but the inventory is not all read yet.
    Unknown,
    /// Gone, or in the Trash.
    Gone,
}

fn card(inv: &Inventory, id: Uuid) -> Card {
    match inv.items.get(&id) {
        Some(item) if item.asset_type == 7 && taggable(inv, id) == Some(id) => Card::There(rules::name(inv, id)),
        None if !whole(inv) => Card::Unknown,
        _ => Card::Gone,
    }
}

struct Rename {
    from: TagPath,
    text: String,
    /// The field takes the keyboard this frame.
    focus: bool,
    error: Option<String>,
}

/// The description of a tag being written, under its row.
struct Note {
    tag: TagPath,
    text: String,
    /// The field takes the keyboard this frame.
    focus: bool,
    /// It had it at the last one.
    focused: bool,
    error: Option<String>,
}

/// The state of the "Tags" window of an inventory window.
pub(super) struct Editor {
    target: Target,
    /// Opened just now: comes to the front once shown.
    raise: bool,
    key: Option<Key>,
    summary: Summary,
    /// The revision `tree` shows.
    tree_of: u64,
    tree: Vec<Node>,
    /// The notecards linked to the tags.
    cards: HashMap<Uuid, Card>,
    /// The tagged items that are gone, and what they were looked for in: the
    /// tags' revision and the inventory's state.
    lost: Found,
    lost_of: Option<(u64, u64, usize, usize)>,
    lost_open: bool,
    /// "Forget all" asks.
    forget_all: bool,
    /// The add field: its text, the row of its list highlighted, whether the
    /// list is wanted and whether it was drawn last frame.
    text: String,
    picked: Option<usize>,
    listing: bool,
    listed: bool,
    error: Option<String>,
    rename: Option<Rename>,
    note: Option<Note>,
    delete: Option<TagPath>,
    /// A tag and the one it was renamed to, which exists: asks to merge.
    merge: Option<(TagPath, TagPath)>,
    /// The question just asked comes in sight, whole.
    asked: bool,
}

/// What the window asked for, done once it is drawn.
#[derive(Debug, PartialEq)]
enum Ask {
    Give(TagPath),
    /// A click on the tag's row ([`Click`]), which leaves the text of the add
    /// field.
    Tick(TagPath),
    Take(TagPath),
    Create(TagPath),
    Rename(TagPath, TagPath),
    Merge(TagPath, TagPath),
    Delete(TagPath),
    Describe(TagPath, String),
    /// Links the tag to this notecard, or to none.
    Link(TagPath, Option<Uuid>),
    /// The window of a notecard, not a change.
    Open(Uuid),
    Undo,
    /// Takes every tag off these items, which are gone.
    Forget(Vec<Uuid>),
    /// Gives the selected items the tags of this one, which is gone.
    Adopt(Uuid),
    /// To a file, or from one: the application's dialogs.
    Export,
    Import,
    /// Searches the list for this name, not a change.
    Find(String),
    /// Its items in the list, not a change.
    Show(TagPath),
}

impl Editor {
    fn new(target: Target) -> Self {
        Self {
            target,
            raise: true,
            key: None,
            summary: Summary::default(),
            tree_of: 0,
            tree: Vec::new(),
            cards: HashMap::new(),
            lost: Found::Items(Vec::new()),
            lost_of: None,
            lost_open: false,
            forget_all: false,
            text: String::new(),
            picked: None,
            listing: false,
            listed: false,
            error: None,
            rename: None,
            note: None,
            delete: None,
            merge: None,
            asked: false,
        }
    }

    /// Follows the selection and the tags. The entries are read again only
    /// when one of them, the inventory or a tag changed: a selection can be
    /// tens of thousands of items.
    fn refresh(&mut self, inv: &Inventory, selection: &HashSet<Uuid>) {
        let one;
        let entries = match self.target {
            Target::Selection => selection,
            Target::Item(id) => {
                one = HashSet::from([id]);
                &one
            }
        };
        let sum = entries.iter().fold(0u128, |sum, id| sum.wrapping_add(id.as_u128()));
        let revision = inv.tags.revision();
        let key = (self.target, entries.len(), sum, inv.generation, revision);
        if self.key != Some(key) {
            self.key = Some(key);
            self.summary = summary(inv, entries);
        }
        let lost_of = Some((revision, inv.generation, inv.too_big.len(), inv.retrying_folders.len()));
        let moved = self.lost_of != lost_of;
        if moved {
            self.lost_of = lost_of;
            let count = |found: &Found| match found {
                Found::Items(lost) => lost.len(),
                Found::Unknown => 0,
            };
            let before = count(&self.lost);
            self.lost = lost(inv);
            // what it asks about is no longer the same
            self.forget_all &= count(&self.lost) == before;
        }
        if self.tree_of != revision {
            self.tree_of = revision;
            self.tree = tree(&inv.tags);
            let gone = |tag: &TagPath| inv.tags.find(tag).is_none();
            if self.rename.as_ref().is_some_and(|rename| gone(&rename.from)) {
                self.rename = None;
            }
            if self.note.as_ref().is_some_and(|note| gone(&note.tag)) {
                self.note = None;
            }
            if self.delete.as_ref().is_some_and(gone) {
                self.delete = None;
            }
            if self.merge.as_ref().is_some_and(|(from, to)| gone(from) || gone(to)) {
                self.merge = None;
            }
        }
        if moved {
            let linked = self.tree.iter().filter_map(|node| node.notecard);
            self.cards = linked.map(|id| (id, card(inv, id))).collect();
        }
    }

    /// One question at a time: those under the rows are given up.
    fn give_up(&mut self) {
        self.rename = None;
        self.note = None;
        self.delete = None;
        self.merge = None;
    }

    /// Opens the description and the notecard of the tag, under its row.
    fn annotate(&mut self, node: &Node) {
        self.give_up();
        self.note = Some(Note {
            tag: node.path.clone(),
            text: node.description.clone(),
            focus: true,
            focused: false,
            error: None,
        });
        self.asked = true;
    }

    /// Does what the window asked for; a refusal is said where it was asked.
    fn perform(&mut self, inv: &mut Inventory, ask: Ask) {
        self.error = None;
        let typed = matches!(ask, Ask::Give(_) | Ask::Create(_));
        let change = match ask {
            Ask::Undo => {
                inv.tags.undo();
                return;
            }
            Ask::Show(_) | Ask::Find(_) | Ask::Open(_) | Ask::Export | Ask::Import => return,
            Ask::Forget(items) => {
                self.error = step(inv, &items, None);
                return;
            }
            Ask::Adopt(item) => {
                let selected = self.summary.items.iter().filter_map(|(entry, _)| snapshot(inv, *entry)).collect();
                self.error = step(inv, &[item], Some(selected));
                return;
            }
            Ask::Merge(from, to) => {
                self.merge = None;
                self.error = inv.tags.merge(&from, &to).err().map(|refused| refusal(refused, &to));
                return;
            }
            Ask::Give(tag) => Change::Assign {
                items: self.summary.items.iter().filter_map(|(entry, _)| snapshot(inv, *entry)).collect(),
                tag,
            },
            Ask::Take(tag) => self.summary.unassign(tag),
            Ask::Tick(tag) => match self.summary.click(&tag) {
                Click::Nothing => return,
                Click::Take(_) => self.summary.unassign(tag),
                Click::Give(_) => {
                    let has = |item: Uuid| inv.tags.of(item).iter().any(|other| inv.tags.path(*other).is_or_under(&tag));
                    let left = self.summary.items.iter().filter(|(_, item)| !has(*item));
                    Change::Assign {
                        items: left.filter_map(|(entry, _)| snapshot(inv, *entry)).collect(),
                        tag,
                    }
                }
            },
            Ask::Create(tag) => Change::Create { tag },
            Ask::Rename(tag, to) => Change::Rename { tag, to },
            Ask::Delete(tag) => Change::Delete { tag },
            Ask::Describe(tag, text) => Change::Describe { tag, text },
            Ask::Link(tag, notecard) => Change::Link { tag, notecard },
        };
        let named = match &change {
            Change::Rename { to, .. } => to.clone(),
            Change::Assign { tag, .. } | Change::Unassign { tag, .. } | Change::Create { tag } | Change::Delete { tag } => tag.clone(),
            Change::Describe { tag, .. } | Change::Link { tag, .. } => tag.clone(),
        };
        let renames = matches!(change, Change::Rename { .. });
        let describes = matches!(change, Change::Describe { .. });
        // (what is typed in the description stays)
        let links = matches!(change, Change::Link { .. });
        match inv.tags.apply(change) {
            Ok(_) if renames => self.rename = None,
            Ok(_) if describes => self.note = None,
            // (one row more or less: the buttons stay in sight)
            Ok(_) if links => self.asked = true,
            Ok(_) => {
                self.delete = None;
                self.merge = None;
                if typed {
                    self.text.clear();
                    self.listing = false;
                    self.picked = None;
                }
            }
            Err(refused) => {
                let reason = refusal(refused, &named);
                if renames
                    && refused == Refused::Exists
                    && let Some(rename) = self.rename.take()
                {
                    self.delete = None;
                    self.merge = Some((rename.from, named));
                    self.asked = true;
                    return;
                }
                match &mut self.rename {
                    Some(rename) if renames => {
                        rename.error = Some(reason);
                        rename.focus = true;
                    }
                    _ => match &mut self.note {
                        Some(note) if describes || links => note.error = Some(reason),
                        _ => self.error = Some(reason),
                    },
                }
            }
        }
    }
}

/// Takes their tags off the `gone` items, and gives them to `heirs`, as one
/// step to undo; why it was refused.
fn step(inv: &mut Inventory, gone: &[Uuid], heirs: Option<Vec<(Uuid, Snapshot)>>) -> Option<String> {
    let mut tagged: BTreeMap<TagPath, Vec<Uuid>> = BTreeMap::new();
    for item in gone {
        for tag in inv.tags.of(*item) {
            tagged.entry(inv.tags.path(*tag).clone()).or_default().push(*item);
        }
    }
    let named = tagged.keys().next()?.clone();
    let mut changes = Vec::new();
    for (tag, items) in tagged {
        if let Some(heirs) = &heirs {
            changes.push(Change::Assign {
                items: heirs.clone(),
                tag: tag.clone(),
            });
        }
        changes.push(Change::Unassign { items, tag });
    }
    inv.tags.step(changes, true).err().map(|refused| refusal(refused, &named))
}

/// Gives the tags of `lost`, which is gone, to `item`, which came in its
/// place, and forgets them, as one step to undo. Not when one of them changed
/// since that was asked.
pub(crate) fn restore(inv: &mut Inventory, item: Uuid, lost: Uuid) {
    if inv.items.contains_key(&lost) || taggable(inv, item) != Some(item) || !inv.tags.of(item).is_empty() {
        return;
    }
    let Some(heir) = snapshot(inv, item) else { return };
    if let Some(reason) = step(inv, &[lost], Some(vec![heir])) {
        log::warn!("the tags of an item taken back were not restored: {reason}");
    }
}

fn summary(inv: &Inventory, entries: &HashSet<Uuid>) -> Summary {
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    let mut counts = std::collections::HashMap::new();
    let mut covered = std::collections::HashMap::new();
    let mut branch = HashSet::new();
    // (in an order of their own: a set's changes from one run to the next)
    let mut entries: Vec<Uuid> = entries.iter().copied().collect();
    entries.sort_unstable();
    for entry in entries {
        // a link and its item, both selected, are one
        let Some(item) = taggable(inv, entry).filter(|item| seen.insert(*item)) else {
            continue;
        };
        items.push((entry, item));
        for tag in inv.tags.of(item) {
            *counts.entry(*tag).or_insert(0usize) += 1;
            // (a tag met twice was met with all those above it)
            let above = std::iter::successors(Some(*tag), |tag| inv.tags.parent(*tag));
            branch.extend(above.take_while(|tag| !branch.contains(tag)).collect::<Vec<_>>());
        }
        for tag in branch.drain() {
            *covered.entry(tag).or_insert(0usize) += 1;
        }
    }
    let by_path = |counts: std::collections::HashMap<_, usize>| {
        let mut counts: Vec<(TagPath, usize)> = counts.into_iter().map(|(tag, n)| (inv.tags.path(tag).clone(), n)).collect();
        counts.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        counts
    };
    let (tags, covered) = (by_path(counts), by_path(covered));
    let name = match items.as_slice() {
        // the item that takes the tags, not the link selected to it
        [(entry, item)] => Some(rules::name(inv, if inv.items.contains_key(item) { *item } else { *entry })),
        _ => None,
    };
    let notecard = match items.as_slice() {
        [(_, item)] => inv.items.get(item).filter(|it| it.asset_type == 7).map(|it| it.id),
        _ => None,
    };
    Summary {
        name,
        items,
        notecard,
        tags,
        covered,
    }
}

/// Every tag, each right before what is under it.
pub(super) fn tree(tags: &Tags) -> Vec<Node> {
    let mut rows = Vec::new();
    let totals = tags.branch_totals();
    // (a stack: the next one is its last)
    let mut left: Vec<_> = tags.roots().iter().rev().map(|tag| (*tag, 0)).collect();
    while let Some((tag, depth)) = left.pop() {
        let children = tags.children(tag);
        rows.push(Node {
            path: tags.path(tag).clone(),
            depth,
            items: totals.get(&tag).copied().unwrap_or(0),
            branch: !children.is_empty(),
            description: tags.description(tag).to_owned(),
            notecard: tags.notecard(tag),
        });
        left.extend(children.iter().rev().map(|child| (*child, depth + 1)));
    }
    rows
}

/// Why what is typed is no tag; nothing yet for an empty field.
fn invalid(error: PathError) -> Option<String> {
    Some(match error {
        PathError::Empty => return None,
        PathError::EmptySegment => aurora_i18n::tr!("inventory-tags-error-empty").to_owned(),
        PathError::BadChar(c) => aurora_i18n::tr!("inventory-tags-error-character", character = c.to_string()),
        PathError::SegmentTooLong => aurora_i18n::tr!("inventory-tags-error-long", max = MAX_SEGMENT),
        PathError::TooDeep => aurora_i18n::tr!("inventory-tags-error-deep", max = MAX_SEGMENTS),
        PathError::TooLong => aurora_i18n::tr!("inventory-tags-error-path-long", max = MAX_PATH),
    })
}

pub(super) fn refusal(refused: Refused, tag: &TagPath) -> String {
    match refused {
        Refused::NotReady => aurora_i18n::tr!("inventory-tags-loading").to_owned(),
        Refused::ReadOnly => aurora_i18n::tr!("inventory-tags-read-only").to_owned(),
        Refused::UnknownTag => aurora_i18n::tr!("inventory-tags-error-gone").to_owned(),
        Refused::Exists => aurora_i18n::tr!("inventory-tags-error-taken", tag = tag.as_str()),
        Refused::IntoItself => aurora_i18n::tr!("inventory-tags-error-inside").to_owned(),
        Refused::TooDeep => aurora_i18n::tr!("inventory-tags-error-deep", max = MAX_SEGMENTS),
        Refused::TooLong => aurora_i18n::tr!("inventory-tags-error-path-long", max = MAX_PATH),
        Refused::DescriptionTooLong => aurora_i18n::tr!("inventory-tags-error-description-long", max = MAX_DESCRIPTION),
    }
}

fn window_id(ui_id: Uuid) -> String {
    format!("inventory_tags_{ui_id}")
}

/// The "Tags" window of this inventory window, while it is open.
pub(super) fn show(
    ctx: &egui::Context,
    p: &Palette,
    inv: &mut Inventory,
    st: &mut InventoryUi,
    prefs: &mut InventoryPreferences,
    actions: &mut Vec<InvAction>,
) {
    let Some(mut editor) = st.tag_editor.take().filter(|_| prefs.tags_enabled) else {
        return;
    };
    editor.refresh(inv, &st.selection);
    let id = window_id(st.ui_id);
    let mut open = true;
    let mut ask = None;
    let mut floater = Floater::new(
        &id,
        aurora_i18n::tr!("inventory-tags"),
        ctx.content_rect().center() - SIZE / 2.0,
        SIZE,
    );
    floater.min_size = Vec2::new(280.0, 300.0);
    floater.show(ctx, p, &mut open, |ui| ask = editor.body(ui, p, &inv.tags));
    if std::mem::take(&mut editor.raise) {
        widgets::bring_floater_front(ctx, &id);
    }
    match ask {
        Some(Ask::Show(tag)) => browse_from(inv, st, prefs, tag, actions),
        Some(Ask::Export) => actions.push(InvAction::ExportTags),
        Some(Ask::Import) => actions.push(InvAction::ImportTags),
        Some(Ask::Open(id)) => actions.push(InvAction::Preview(id, Some(clipboard::focus_id(st)))),
        Some(Ask::Find(name)) => find_from(inv, st, prefs, name, actions),
        Some(ask) => editor.perform(inv, ask),
        None => {}
    }
    if open {
        st.tag_editor = Some(editor);
    }
}

fn note(ui: &mut egui::Ui, text: impl Into<String>, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
}

/// What the tag `path` is for, if the user said it.
fn about<'a>(tags: &'a Tags, path: &TagPath) -> Option<&'a str> {
    tags.find(path).map(|tag| tags.description(tag)).filter(|text| !text.is_empty())
}

impl Editor {
    fn body(&mut self, ui: &mut egui::Ui, p: &Palette, tags: &Tags) -> Option<Ask> {
        ui.spacing_mut().item_spacing.y = 6.0;
        let editable = tags.ready() && !tags.read_only();
        let mut ask = None;
        let room = ui.available_height();
        let (mut above, footer) = widgets::above_footer(ui);
        self.heading(&mut above, p);
        if !tags.ready() {
            note(&mut above, aurora_i18n::tr!("inventory-tags-loading"), p.muted);
        } else {
            let ui = &mut above;
            if tags.read_only() {
                note(ui, aurora_i18n::tr!("inventory-tags-read-only"), p.warn);
            }
            ask = self.pills(ui, p, tags, editable);
            ask = self.add_field(ui, p, tags, editable).or(ask);
            ask = self.all_tags(ui, p, tags, editable).or(ask);
        }
        let any = !self.tree.is_empty();
        footer.show(ui, |ui| {
            ask = self.lost_items(ui, p, editable, room).or(ask.take());
            note(ui, aurora_i18n::tr!("inventory-tags-private-export"), p.muted);
            ui.horizontal(|ui| {
                let size = Vec2::new(0.0, ROW);
                let export = aurora_i18n::tr!("inventory-tags-export");
                if widgets::action_button_if(ui, p, "", export, ActionKind::Flat, size, any).clicked() {
                    ask = Some(Ask::Export);
                }
                let import = aurora_i18n::tr!("inventory-tags-import");
                if widgets::action_button_if(ui, p, "", import, ActionKind::Flat, size, editable).clicked() {
                    ask = Some(Ask::Import);
                }
            });
        });
        ask
    }

    /// The items a tag goes on, so a selection changed since is no surprise.
    fn heading(&self, ui: &mut egui::Ui, p: &Palette) {
        let (text, color) = match (self.summary.items.len(), &self.summary.name) {
            (0, _) => (aurora_i18n::tr!("inventory-tags-select").to_owned(), p.muted),
            (_, Some(name)) => (name.clone(), p.ink),
            (n, None) => (aurora_i18n::tr!("inventory-tags-items", count = n), p.ink),
        };
        ui.add(egui::Label::new(RichText::new(text).strong().color(color)).truncate());
    }

    /// The tags of the items. One that only some have says how many; a click
    /// gives it to the others, its cross takes it off those that have it.
    fn pills(&self, ui: &mut egui::Ui, p: &Palette, tags: &Tags, editable: bool) -> Option<Ask> {
        let all = self.summary.items.len();
        if all == 0 {
            return None;
        }
        if self.summary.tags.is_empty() {
            note(ui, aurora_i18n::tr!("inventory-tags-none"), p.muted);
            return None;
        }
        let mut ask = None;
        ScrollArea::vertical()
            .id_salt("inventory_tags_pills")
            .max_height(PILLS)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let max_width = ui.available_width();
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(GAP);
                    ui.spacing_mut().interact_size.y = widgets::TAG_PILL;
                    for (tag, some) in &self.summary.tags {
                        let partial = *some < all;
                        let count = partial.then(|| aurora_i18n::tr!("inventory-tags-partial", some = *some, all = all));
                        let pill = TagPill {
                            label: tag.as_str(),
                            note: count.as_deref(),
                            dim: partial,
                            click: (partial && editable).then(|| aurora_i18n::tr!("inventory-tags-give-all")),
                            about: about(tags, tag),
                            remove: editable.then(|| aurora_i18n::tr!("inventory-tags-remove")),
                            max_width,
                        };
                        let (response, removed) = widgets::tag_pill(ui, p, &pill);
                        if removed {
                            ask = Some(Ask::Take(tag.clone()));
                        } else if partial && response.clicked() {
                            ask = Some(Ask::Give(tag.clone()));
                        }
                    }
                });
            });
        ask
    }

    /// The field that adds a tag, with Undo beside it and its list under it.
    /// Enter takes the row highlighted, or else the tag typed: given to the
    /// items, and made when it does not exist, as its "Create" row does. A
    /// typing slip is one Undo away.
    fn add_field(&mut self, ui: &mut egui::Ui, p: &Palette, tags: &Tags, editable: bool) -> Option<Ask> {
        let any = !self.summary.items.is_empty();
        let id = ui.make_persistent_id("inventory_tags_add");
        let mut ask = None;
        // (egui took the focus on Escape before this frame began)
        let escape = self.listed && ui.input(|i| i.key_pressed(egui::Key::Escape));
        let focused = editable && (ui.memory(|m| m.has_focus(id)) || escape);
        if !focused {
            self.listing = false;
            self.picked = None;
        }
        let mut keep_focus = false;
        let mut to_end = false;
        if focused {
            let none = egui::Modifiers::NONE;
            let offered = self.offered(tags, any);
            if offered.is_empty() {
                // the arrow opens the list of an empty field
                self.listing |= ui.input_mut(|i| i.consume_key(none, egui::Key::ArrowDown));
            } else if ui.input_mut(|i| i.consume_key(none, egui::Key::Tab)) {
                // Tab writes the path out, to go on from there
                if let Some(offer) = offered.get(self.picked.unwrap_or(0)) {
                    self.text = offer.tag.as_str().to_owned();
                    self.picked = None;
                    to_end = true;
                }
                keep_focus = true;
            } else {
                let keys = tag_complete::keys(ui, offered.len(), &mut self.picked);
                if keys.escaped {
                    self.listing = false;
                    self.picked = None;
                    keep_focus = true;
                }
                ask = keys.chosen.and_then(|row| offered.get(row)).map(Offer::ask);
            }
        }
        if keep_focus {
            // the key was the list's: the field keeps the keyboard, and egui
            // does not move it on at the end of the frame
            ui.memory_mut(|m| {
                m.request_focus(id);
                m.move_focus(egui::FocusDirection::None);
            });
        }
        if to_end {
            caret(ui.ctx(), id, &self.text, false);
        }
        let height = 26.0;
        let field = ui
            .allocate_ui_with_layout(
                Vec2::new(ui.available_width(), height),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let undo = aurora_i18n::tr!("inventory-undo");
                    if widgets::action_button_if(
                        ui,
                        p,
                        "arrow-back-up",
                        undo,
                        ActionKind::Flat,
                        Vec2::new(0.0, height),
                        tags.can_undo(),
                    )
                    .clicked()
                    {
                        ask = Some(Ask::Undo);
                    }
                    ui.add_enabled_ui(editable, |ui| {
                        ui.add_sized(
                            [ui.available_width(), height],
                            egui::TextEdit::singleline(&mut self.text)
                                .id(id)
                                .hint_text(aurora_i18n::tr!("inventory-tags-add-hint"))
                                .align(egui::Align2::LEFT_CENTER),
                        )
                    })
                    .inner
                },
            )
            .inner;
        if field.changed() {
            self.error = None;
            self.picked = None;
            self.listing = !self.text.trim().is_empty();
        }
        let typed = TagPath::parse(&self.text);
        if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            match &typed {
                // (giving it makes it)
                Ok(tag) if any => ask = Some(Ask::Give(tag.clone())),
                Ok(tag) if tags.find(tag).is_none() => ask = Some(Ask::Create(tag.clone())),
                // there already, and no item to give it to
                Ok(_) => self.listing = true,
                Err(_) => {}
            }
            field.request_focus();
        }
        let offered = if focused { self.offered(tags, any) } else { Vec::new() };
        self.listed = !offered.is_empty();
        if self.listed {
            let labels: Vec<&str> = offered.iter().map(|offer| offer.label.as_str()).collect();
            let tip = |row: usize| offered.get(row).and_then(|offer| about(tags, &offer.tag)).unwrap_or_default();
            let clicked = tag_complete::popup(ui, p, id.with("list"), field.rect, &labels, &tip, self.picked);
            if let Some(offer) = clicked.and_then(|row| offered.get(row)) {
                ask = Some(offer.ask());
                field.request_focus();
            }
        }
        let reason = self.error.clone().or_else(|| typed.err().and_then(invalid));
        if let Some(reason) = reason {
            note(ui, reason, p.warn);
        }
        ask
    }

    /// The rows under the add field: the tags the text may become (none
    /// without an item to give them to), then the one it would make.
    fn offered(&self, tags: &Tags, any: bool) -> Vec<Offer> {
        if !self.listing {
            return Vec::new();
        }
        let mut offered = Vec::new();
        if any {
            offered.extend(tags.complete(&self.text, OFFERED).into_iter().map(|tag| {
                let tag = tags.path(tag).clone();
                Offer {
                    label: tag.as_str().to_owned(),
                    tag,
                    create: None,
                }
            }));
        }
        if let Ok(tag) = TagPath::parse(&self.text)
            && tags.find(&tag).is_none()
        {
            offered.push(Offer {
                label: aurora_i18n::tr!("inventory-tags-create", tag = tag.as_str()),
                tag,
                create: Some(any),
            });
        }
        offered
    }

    /// The tagged items that are gone, if any: what they were called and their
    /// tags, to give to the item that took their place or to forget. At the
    /// bottom of the window, closed at first: they can wait, and are found
    /// without a scroll. `room` is what the window has for everything.
    fn lost_items(&mut self, ui: &mut egui::Ui, p: &Palette, editable: bool, room: f32) -> Option<Ask> {
        // (nothing either while some may just not be loaded)
        let Found::Items(lost) = &self.lost else { return None };
        if lost.is_empty() {
            return None;
        }
        let mut ask = None;
        let mut forget_all = self.forget_all;
        let any = !self.summary.items.is_empty();
        let title = aurora_i18n::tr!("inventory-tags-lost", count = lost.len());
        let section = widgets::collapsing(ui, p, "inventory_tags_lost", title, self.lost_open, |ui| {
            // (in a small window, the header stays in sight, to close it)
            let rows = (room * 0.25).clamp(2.0 * ROW, LOST_ROWS * ROW);
            ScrollArea::vertical()
                .id_salt("inventory_tags_lost_rows")
                .max_height(rows)
                // (the footer gives no height to fill)
                .min_scrolled_height(rows)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for item in lost {
                        ask = lost_row(ui, p, item, editable, any).or(ask.take());
                    }
                });
            if !editable {
                return;
            }
            let size = Vec2::new(0.0, ROW);
            if !forget_all {
                let label = aurora_i18n::tr!("inventory-tags-lost-forget-all");
                forget_all = widgets::action_button(ui, p, "", label, ActionKind::Flat, size).clicked();
                return;
            }
            note(
                ui,
                aurora_i18n::tr!("inventory-tags-lost-forget-all-confirm", count = lost.len()),
                p.ink,
            );
            ui.horizontal(|ui| {
                let label = aurora_i18n::tr!("inventory-tags-lost-forget-all");
                if widgets::action_button(ui, p, "", label, ActionKind::Danger, size).clicked() {
                    ask = Some(Ask::Forget(lost.iter().map(|item| item.id).collect()));
                    forget_all = false;
                }
                if widgets::action_button(ui, p, "", aurora_i18n::tr!("common-cancel"), ActionKind::Flat, size).clicked() {
                    forget_all = false;
                }
            });
        });
        section.header.on_hover_text(aurora_i18n::tr!("inventory-tags-lost-help"));
        if forget_all && !self.forget_all {
            self.give_up();
        }
        self.forget_all = forget_all;
        ask
    }

    /// Every tag, to give it, show its items, rename and delete it.
    fn all_tags(&mut self, ui: &mut egui::Ui, p: &Palette, tags: &Tags, editable: bool) -> Option<Ask> {
        let mut ask = None;
        widgets::collapsing(ui, p, "inventory_tags_all", aurora_i18n::tr!("inventory-tags-all"), true, |ui| {
            if self.tree.is_empty() {
                note(ui, aurora_i18n::tr!("inventory-tags-none"), p.muted);
                return;
            }
            ScrollArea::vertical()
                .id_salt("inventory_tags_tree")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let tree = std::mem::take(&mut self.tree);
                    // (read before the rows: the press that gives up a rename
                    // is no click on the row under it)
                    let asking = self.rename.is_some() || self.note.is_some() || self.delete.is_some() || self.merge.is_some();
                    let ticks = editable && !self.summary.items.is_empty();
                    for node in &tree {
                        let top = ui.cursor().min;
                        if self.rename.as_ref().is_some_and(|rename| rename.from == node.path) {
                            ask = self.rename_row(ui, p).or(ask.take());
                        } else if self.delete.as_ref().is_some_and(|tag| *tag == node.path) {
                            ask = self.delete_row(ui, p, node).or(ask.take());
                        } else if self.merge.as_ref().is_some_and(|(from, _)| *from == node.path) {
                            ask = self.merge_row(ui, p, tags, node).or(ask.take());
                        } else {
                            let tick = ticks.then(|| self.summary.tick(&node.path));
                            ask = self.node_row(ui, p, node, editable, tick, asking).or(ask.take());
                            if self.note.as_ref().is_none_or(|note| note.tag != node.path) {
                                continue;
                            }
                            ask = self.note_row(ui, p, node, editable).or(ask.take());
                        }
                        // (its buttons could be under the last row in sight)
                        if self.rename.is_none() && std::mem::take(&mut self.asked) {
                            let row = egui::Rect::from_min_max(top, egui::pos2(top.x, ui.cursor().top()));
                            ui.scroll_to_rect_animation(row, None, egui::style::ScrollAnimation::none());
                        }
                    }
                    self.tree = tree;
                });
        });
        ask
    }

    /// A tag, its number of items, and its buttons under the pointer. With
    /// items selected, `tick` tells which of them have it, and a click on the
    /// row gives it or takes it off ([`Click`]), but not while another row
    /// asks something.
    fn node_row(&mut self, ui: &mut egui::Ui, p: &Palette, node: &Node, editable: bool, tick: Option<Tick>, asking: bool) -> Option<Ask> {
        let (_, rect) = ui.allocate_space(Vec2::new(ui.available_width(), ROW));
        // (without its buttons it counts for as many ids: what follows keeps
        // its own when the pointer leaves the row, or it scrolls away)
        if !ui.is_rect_visible(rect) {
            ui.skip_ahead_auto_ids(1);
            return None;
        }
        // (its buttons come after it, and take their own clicks)
        let sense = if tick.is_some() && !asking {
            Sense::click()
        } else {
            Sense::hover()
        };
        let mut response = ui.interact(rect, ui.make_persistent_id(("inventory_tags_row", node.path.as_str())), sense);
        let mut ask = None;
        if let Some(tick) = tick {
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, !asking, tick == Tick::All, node.path.as_str()));
            if response.clicked() {
                ask = Some(Ask::Tick(node.path.clone()));
            }
        }
        let hot = ui.rect_contains_pointer(rect);
        if hot || response.has_focus() {
            ui.painter().rect_filled(rect, ui.visuals().window_corner_radius, p.raised);
        }
        // (showing the items changes nothing: read-only tags have it too)
        let buttons = match (hot, editable) {
            (false, _) => 0.0,
            (true, false) => 28.0,
            (true, true) => 100.0,
        };
        let mut x = rect.left() + 12.0 + node.depth as f32 * 14.0;
        if let Some(tick) = tick {
            let side = ui.spacing().icon_width;
            let square = egui::Rect::from_center_size(egui::pos2(rect.left() + 4.0 + side / 2.0, rect.center().y), Vec2::splat(side));
            let hot = response.hovered() || response.has_focus();
            let check = match tick {
                Tick::None => widgets::Check::Off,
                Tick::Covered => widgets::Check::Covered,
                Tick::Some => widgets::Check::Mixed,
                Tick::All => widgets::Check::On,
            };
            widgets::paint_check(ui, p, square, check, hot && !asking);
            x += side + 4.0;
        }
        widgets::paint_glyph(ui.painter(), "tags-filled", egui::pos2(x, rect.center().y), 13.0, p.muted);
        x += 12.0;
        let font = egui::FontId::proportional(13.0);
        let count = ui
            .painter()
            .layout_no_wrap(aurora_i18n::integer(node.items as i64), egui::FontId::proportional(12.0), p.muted);
        let glyphs = [!node.description.is_empty(), node.notecard.is_some()];
        let noted = glyphs.iter().filter(|shown| **shown).count() as f32 * GLYPH;
        let room = rect.right() - buttons - 6.0 - x - count.size().x - 8.0 - noted;
        let name = widgets::elided_galley(ui, RichText::new(node.path.leaf()).font(font).color(p.ink), room);
        let cut = name.elided;
        let width = name.size().x;
        widgets::paint_row_text(ui.painter(), name, x, rect.center().y, p.ink);
        let mut after = x + width + 8.0 + count.size().x + 2.0;
        widgets::paint_row_text(ui.painter(), count, x + width + 8.0, rect.center().y, p.muted);
        if glyphs[0] {
            let center = egui::pos2(after + GLYPH / 2.0, rect.center().y);
            widgets::paint_glyph(ui.painter(), DESCRIPTION, center, 12.0, p.muted);
            after += GLYPH;
        }
        if let Some(id) = node.notecard {
            let place = egui::Rect::from_min_size(egui::pos2(after, rect.top()), Vec2::new(GLYPH, ROW));
            let missing = self.cards.get(&id) == Some(&Card::Gone);
            let there = matches!(self.cards.get(&id), Some(Card::There(_)));
            // (over the row: it takes its own clicks)
            let glyph = ui.interact(
                place,
                ui.make_persistent_id(("inventory_tags_card", node.path.as_str())),
                Sense::click(),
            );
            let ink = match glyph.hovered() {
                _ if missing => p.warn,
                true => p.ink,
                false => p.muted,
            };
            widgets::paint_glyph(ui.painter(), NOTECARD, place.center(), 12.0, ink);
            if glyph.clicked() {
                if there {
                    ask = Some(Ask::Open(id));
                } else if editable {
                    self.annotate(node);
                }
            }
            glyph.on_hover_text(match self.cards.get(&id) {
                Some(Card::There(name)) => format!("{name}\n{}", aurora_i18n::tr!("inventory-tags-notecard-open")),
                Some(Card::Gone) => aurora_i18n::tr!("inventory-tags-notecard-gone").to_owned(),
                _ => aurora_i18n::tr!("inventory-tags-notecard-waiting").to_owned(),
            });
        }
        if cut || node.depth > 0 {
            response = response.on_hover_text(node.path.as_str());
        }
        if !node.description.is_empty() {
            response = response.on_hover_text(&node.description);
        }
        if let Some(tick) = tick.filter(|_| !asking) {
            response.on_hover_ui(|ui| {
                ui.label(self.summary.click_help(tick, &node.path));
            });
        }
        if buttons == 0.0 {
            ui.skip_ahead_auto_ids(1);
            return ask;
        }
        let place = egui::Rect::from_min_max(egui::pos2(rect.right() - buttons, rect.top()), rect.max).shrink2(Vec2::new(4.0, 0.0));
        let mut ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("inventory_tags_buttons", node.path.as_str()))
                .max_rect(place)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        ui.spacing_mut().item_spacing.x = GAP;
        if editable && widgets::icon_button(&mut ui, p, "trash-filled", aurora_i18n::tr!("common-delete"), true) {
            if node.items == 0 && !node.branch {
                ask = Some(Ask::Delete(node.path.clone()));
            } else {
                self.give_up();
                self.delete = Some(node.path.clone());
                self.asked = true;
            }
        }
        if editable && widgets::icon_button(&mut ui, p, "pencil-filled", aurora_i18n::tr!("common-rename"), true) {
            self.give_up();
            self.rename = Some(Rename {
                from: node.path.clone(),
                text: node.path.as_str().to_owned(),
                focus: true,
                error: None,
            });
        }
        if editable && widgets::icon_button(&mut ui, p, DESCRIPTION, aurora_i18n::tr!("inventory-tags-note"), true) {
            self.annotate(node);
        }
        if widgets::icon_button(&mut ui, p, "search-filled", aurora_i18n::tr!("inventory-tags-search"), true) {
            ask = Some(Ask::Show(node.path.clone()));
        }
        ask
    }

    /// The whole path is edited, so that a tag can also move under another.
    /// Enter renames; Escape or a click elsewhere gives up.
    fn rename_row(&mut self, ui: &mut egui::Ui, p: &Palette) -> Option<Ask> {
        let rename = self.rename.as_mut()?;
        // taken: the key is the field's alone, no dialog behind closes on it
        let escape = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let id = ui.make_persistent_id("inventory_tags_rename");
        let field = ui.add_sized(
            [ui.available_width(), ROW],
            egui::TextEdit::singleline(&mut rename.text).id(id).align(egui::Align2::LEFT_CENTER),
        );
        if field.changed() {
            rename.error = None;
        }
        let mut ask = None;
        let mut done = false;
        if escape {
            field.surrender_focus();
            done = true;
        } else if std::mem::take(&mut rename.focus) {
            field.request_focus();
            caret(ui.ctx(), id, &rename.text, true);
        } else if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            match TagPath::parse(&rename.text) {
                Ok(to) if to == rename.from => done = true,
                Ok(to) => ask = Some(Ask::Rename(rename.from.clone(), to)),
                Err(error) => {
                    rename.error = invalid(error);
                    rename.focus = true;
                }
            }
        } else if !field.has_focus() {
            done = true;
        }
        if let Some(error) = &rename.error {
            note(ui, error, p.warn);
        }
        if done {
            self.rename = None;
        }
        ask
    }

    /// What the tag is for, and its notecard. Unlike a rename it is not given
    /// up by a click elsewhere: the notecard to link is selected in the
    /// inventory meanwhile.
    fn note_row(&mut self, ui: &mut egui::Ui, p: &Palette, node: &Node, editable: bool) -> Option<Ask> {
        let note = self.note.as_mut()?;
        let id = ui.make_persistent_id("inventory_tags_description");
        let focused = ui.memory(|m| m.has_focus(id));
        // taken before the field is drawn: Enter is no line of it, and no
        // dialog behind closes on Escape (egui took the focus on it already).
        // An Escape pressed in the inventory meanwhile is not for the field.
        let escape = note.focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let enter = focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        ui.add_space(GAP);
        let field = ui.add(
            egui::TextEdit::multiline(&mut note.text)
                .id(id)
                .return_key(None)
                .desired_rows(3)
                .desired_width(ui.available_width())
                .hint_text(aurora_i18n::tr!("inventory-tags-description-hint")),
        );
        if field.changed() {
            note.error = None;
        }
        if std::mem::take(&mut note.focus) {
            field.request_focus();
            caret(ui.ctx(), id, &note.text, false);
        }
        note.focused = field.has_focus();
        let used = described(&note.text).chars().count();
        let fits = used <= MAX_DESCRIPTION;
        let size = Vec2::new(0.0, ROW);
        let (mut ask, mut done) = (None, escape);
        ui.add_space(GAP);
        ui.horizontal(|ui| {
            let save = aurora_i18n::tr!("common-save");
            let save = widgets::action_button_if(ui, p, "", save, ActionKind::Primary, size, editable && fits).clicked();
            if save || enter && editable && fits {
                ask = Some(Ask::Describe(note.tag.clone(), note.text.clone()));
            }
            done |= widgets::action_button(ui, p, "", aurora_i18n::tr!("common-cancel"), ActionKind::Flat, size).clicked();
            if fits {
                let left = aurora_i18n::tr!("inventory-tags-description-left", count = MAX_DESCRIPTION - used);
                ui.label(RichText::new(left).size(12.0).color(p.muted));
            }
        });
        if !fits {
            note_over(ui, p);
        }
        if let Some(error) = &note.error {
            self::note(ui, error, p.warn);
        }
        ui.add_space(GAP);
        ask = self.notecard_part(ui, p, node, editable).or(ask);
        ui.add_space(GAP);
        if done {
            self.note = None;
        }
        ask
    }

    /// The notecard linked to the tag, to open or to unlink, or the one
    /// selected in the inventory, to link.
    fn notecard_part(&self, ui: &mut egui::Ui, p: &Palette, node: &Node, editable: bool) -> Option<Ask> {
        let size = Vec2::new(0.0, ROW);
        let help = aurora_i18n::tr!("inventory-tags-notecard-help");
        let mut ask = None;
        let link = |ui: &mut egui::Ui, label: &str| {
            let selected = self.summary.notecard;
            let button = widgets::action_button_if(ui, p, NOTECARD, label, ActionKind::Flat, size, editable && selected.is_some());
            let clicked = button.clicked();
            if selected.is_some() {
                button.on_hover_text(help);
            } else {
                button.on_hover_text(format!("{}\n{help}", aurora_i18n::tr!("inventory-tags-notecard-select")));
            }
            selected.filter(|_| clicked)
        };
        let Some(id) = node.notecard else {
            let chosen = link(ui, aurora_i18n::tr!("inventory-tags-notecard-link"))?;
            return Some(Ask::Link(node.path.clone(), Some(chosen)));
        };
        let card = self.cards.get(&id).unwrap_or(&Card::Unknown);
        match card {
            Card::There(name) => {
                ui.horizontal(|ui| {
                    let (_, place) = ui.allocate_space(Vec2::splat(14.0));
                    widgets::paint_glyph(ui.painter(), NOTECARD, place.center(), 13.0, p.muted);
                    let name = egui::Label::new(RichText::new(name).size(13.0).color(p.ink)).truncate();
                    ui.add(name).on_hover_text(help);
                });
            }
            Card::Unknown => note(ui, aurora_i18n::tr!("inventory-tags-notecard-waiting"), p.muted),
            Card::Gone => note(ui, aurora_i18n::tr!("inventory-tags-notecard-gone"), p.warn),
        }
        if *card == Card::Unknown {
            return None;
        }
        ui.horizontal_wrapped(|ui| {
            if *card == Card::Gone {
                if let Some(chosen) = link(ui, aurora_i18n::tr!("inventory-tags-notecard-link")) {
                    ask = Some(Ask::Link(node.path.clone(), Some(chosen)));
                }
            } else {
                let open = aurora_i18n::tr!("inventory-tags-notecard-open");
                if widgets::action_button(ui, p, "", open, ActionKind::Flat, size).clicked() {
                    ask = Some(Ask::Open(id));
                }
            }
            let unlink = aurora_i18n::tr!("inventory-tags-notecard-unlink");
            if widgets::action_button_if(ui, p, "", unlink, ActionKind::Flat, size, editable).clicked() {
                ask = Some(Ask::Link(node.path.clone(), None));
            }
        });
        ask
    }

    /// The tag was given the name of another: they become one, or nothing
    /// changes.
    fn merge_row(&mut self, ui: &mut egui::Ui, p: &Palette, tags: &Tags, node: &Node) -> Option<Ask> {
        let (from, to) = self.merge.clone()?;
        let question = aurora_i18n::tr!(
            "inventory-tags-merge-confirm",
            tag = from.as_str(),
            into = to.as_str(),
            count = node.items
        );
        let (mut ask, mut cancel) = (None, false);
        ui.add_space(GAP);
        note(ui, question, p.ink);
        if tags.merge_drops(&from, &to) {
            note(ui, aurora_i18n::tr!("inventory-tags-merge-drops"), p.warn);
        }
        ui.add_space(GAP);
        ui.horizontal(|ui| {
            let size = Vec2::new(0.0, ROW);
            // (Undo takes it back: no danger button)
            if widgets::action_button(ui, p, "", aurora_i18n::tr!("inventory-tags-merge"), ActionKind::Primary, size).clicked() {
                ask = Some(Ask::Merge(from, to));
            }
            cancel = widgets::action_button(ui, p, "", aurora_i18n::tr!("common-cancel"), ActionKind::Flat, size).clicked();
        });
        ui.add_space(GAP);
        if cancel {
            self.merge = None;
        }
        ask
    }

    fn delete_row(&mut self, ui: &mut egui::Ui, p: &Palette, node: &Node) -> Option<Ask> {
        let (tag, count) = (node.path.as_str(), node.items);
        let question = if node.branch {
            aurora_i18n::tr!("inventory-tags-delete-branch", tag = tag, count = count)
        } else {
            aurora_i18n::tr!("inventory-tags-delete-confirm", tag = tag, count = count)
        };
        let (mut ask, mut cancel) = (None, false);
        ui.add_space(GAP);
        note(ui, question, p.ink);
        ui.add_space(GAP);
        ui.horizontal(|ui| {
            let size = Vec2::new(0.0, ROW);
            if widgets::action_button(ui, p, "", aurora_i18n::tr!("common-delete"), ActionKind::Danger, size).clicked() {
                ask = Some(Ask::Delete(node.path.clone()));
            }
            cancel = widgets::action_button(ui, p, "", aurora_i18n::tr!("common-cancel"), ActionKind::Flat, size).clicked();
        });
        ui.add_space(GAP);
        if cancel {
            self.delete = None;
        }
        ask
    }
}

/// The description typed is too long to be saved.
fn note_over(ui: &mut egui::Ui, p: &Palette) {
    let reason = aurora_i18n::tr!("inventory-tags-error-description-long", max = MAX_DESCRIPTION);
    note(ui, reason, p.warn);
}

/// An item that is gone, its tags after its name, and its buttons.
fn lost_row(ui: &mut egui::Ui, p: &Palette, item: &Lost, editable: bool, any: bool) -> Option<Ask> {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW), Sense::hover());
    if !ui.is_rect_visible(rect) {
        ui.skip_ahead_auto_ids(1);
        return None;
    }
    if ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(rect, ui.visuals().window_corner_radius, p.raised);
    }
    let buttons = if editable { 76.0 } else { 28.0 };
    let x = rect.left() + 6.0;
    let room = rect.right() - buttons - 6.0 - x;
    let tags = item.tags.iter().map(TagPath::as_str).collect::<Vec<_>>().join(", ");
    // the tags keep a part of the line, whatever the length of the name
    let wide = widgets::elided_galley(ui, RichText::new(&tags).size(12.0).color(p.muted), room * 0.5);
    let name = widgets::elided_galley(ui, RichText::new(&item.name).size(13.0).color(p.ink), room - wide.size().x - 8.0);
    let after = x + name.size().x + 8.0;
    widgets::paint_row_text(ui.painter(), name, x, rect.center().y, p.ink);
    widgets::paint_row_text(ui.painter(), wide, after, rect.center().y, p.muted);
    response.on_hover_text(format!("{}\n{tags}", item.name));
    let place = egui::Rect::from_min_max(egui::pos2(rect.right() - buttons, rect.top()), rect.max).shrink2(Vec2::new(4.0, 0.0));
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("inventory_tags_lost_buttons", item.id))
            .max_rect(place)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    ui.spacing_mut().item_spacing.x = GAP;
    let mut ask = None;
    if editable {
        if widgets::icon_button(&mut ui, p, "trash-filled", aurora_i18n::tr!("inventory-tags-lost-forget"), true) {
            ask = Some(Ask::Forget(vec![item.id]));
        }
        if widgets::icon_button(&mut ui, p, "tag-filled", aurora_i18n::tr!("inventory-tags-lost-give"), any) {
            ask = Some(Ask::Adopt(item.id));
        }
    }
    if widgets::icon_button(&mut ui, p, "search-filled", aurora_i18n::tr!("inventory-tags-lost-find"), true) {
        ask = Some(Ask::Find(item.name.clone()));
    }
    ask
}

/// Puts the caret of the field `id` after its text, or selects all of it.
fn caret(ctx: &egui::Context, id: egui::Id, text: &str, all: bool) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let end = egui::text::CCursor::new(text.chars().count());
    let start = if all { egui::text::CCursor::new(0) } else { end };
    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(start, end)));
    state.store(ctx, id);
}

/// A row of the add field's list.
struct Offer {
    tag: TagPath,
    label: String,
    /// "Create": on the items, or, with none selected, for later.
    create: Option<bool>,
}

impl Offer {
    fn ask(&self) -> Ask {
        match self.create {
            // (giving it makes it)
            None | Some(true) => Ask::Give(self.tag.clone()),
            Some(false) => Ask::Create(self.tag.clone()),
        }
    }
}

/// What a click in [`row`] asks for.
#[derive(Debug, PartialEq)]
pub(crate) enum Asked {
    Search(TagPath),
    Edit,
}

/// The tags of the item `id` in the details and the properties: a pill each,
/// on two lines at most ("+3" for the rest), and the pencil that opens the
/// editor. Nothing for what has no tags of the user's: a folder, the Trash,
/// an inventory without a root (the one-item inventory an object's notecard
/// is shown with).
pub(super) fn row(ui: &mut egui::Ui, p: &Palette, inv: &Inventory, prefs: &InventoryPreferences, id: Uuid) -> Option<Asked> {
    if !prefs.tags_enabled || inv.root.is_nil() || !inv.tags.ready() {
        return None;
    }
    let tags = inv.tags.of(taggable(inv, id)?);
    let mut asked = None;
    ui.horizontal(|ui| {
        ui.set_min_height(22.0);
        ui.label(RichText::new(aurora_i18n::tr!("inventory-tags")).size(12.5).color(p.muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::icon_button(ui, p, "pencil-filled", aurora_i18n::tr!("inventory-tags-edit"), true) {
                asked = Some(Asked::Edit);
            }
            if tags.is_empty() {
                ui.label(RichText::new(aurora_i18n::tr!("inventory-tags-none")).size(12.5).color(p.muted));
            }
        });
    });
    if tags.is_empty() {
        return asked;
    }
    let room = ui.available_width();
    fn pill<'a>(label: &'a str, about: Option<&'a str>, click: &'a str, max_width: f32) -> TagPill<'a> {
        TagPill {
            label,
            about,
            click: Some(click),
            max_width,
            ..Default::default()
        }
    }
    let find = aurora_i18n::tr!("inventory-tags-search");
    let edit = aurora_i18n::tr!("inventory-tags-edit");
    let widths: Vec<f32> = tags
        .iter()
        .map(|tag| pill(inv.tags.path(*tag).as_str(), None, find, room).width(ui))
        .collect();
    let shown = fitting(&widths, pill(&format!("+{}", tags.len()), None, edit, room).width(ui), room);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(GAP);
        ui.spacing_mut().interact_size.y = widgets::TAG_PILL;
        for tag in &tags[..shown] {
            let tag = inv.tags.path(*tag);
            if widgets::tag_pill(ui, p, &pill(tag.as_str(), about(&inv.tags, tag), find, room))
                .0
                .clicked()
            {
                asked = Some(Asked::Search(tag.clone()));
            }
        }
        if shown < tags.len()
            && widgets::tag_pill(ui, p, &pill(&format!("+{}", tags.len() - shown), None, edit, room))
                .0
                .clicked()
        {
            asked = Some(Asked::Edit);
        }
    });
    asked
}

/// How many pills of these widths fit [`LINES`] lines of `room`: all, or as
/// many as leave a place for the one, `more` wide, that counts the others.
fn fitting(widths: &[f32], more: f32, room: f32) -> usize {
    let lines = |widths: &mut dyn Iterator<Item = f32>| {
        let (mut lines, mut x) = (1, 0.0);
        for width in widths {
            if x > 0.0 && x + width > room {
                lines += 1;
                x = 0.0;
            }
            x += width + GAP;
        }
        lines
    };
    if lines(&mut widths.iter().copied()) <= LINES {
        return widths.len();
    }
    (0..widths.len())
        .rev()
        .find(|n| lines(&mut widths[..*n].iter().copied().chain([more])) <= LINES)
        .unwrap_or(0)
}

/// The demo of the tags, when it is one.
fn demo_mode() -> Option<String> {
    std::env::var("AURORA_DEMO_INVENTORY")
        .ok()
        .filter(|mode| mode == "tags" || mode.starts_with("aurora-tags") || mode == "tags-grouped" || mode.contains("tag-view"))
}

/// `AURORA_DEMO_INVENTORY=tags|aurora-tags`: the editor open, over the tags
/// of `demo::seed_tags`.
pub fn demo(st: &mut InventoryUi) {
    let mut editor = Editor::new(Target::Selection);
    editor.lost_open = !matches!(
        demo_mode().as_deref(),
        Some("aurora-tags-takeback" | "aurora-tags-contents" | "aurora-tags-take")
    );
    st.tag_editor = Some(editor);
}

/// The frames of the tag demos, after the demo's own start-up selection:
/// - 600: the demo object selected (`tags`: its properties open too).
///   Capture 620: its two tags in the editor, and in the details or the
///   properties;
/// - 700: with the shirt and the script. Capture 750: "demo" on the three,
///   the others "1 of 3".
///
/// `tags-grouped|aurora-tags-grouped`: at 600, "demo" searched and grouped by
/// tag, the tag `demo` opened by the item selected. Capture 620.
///
/// `aurora-tags-lost`: at 600, the editor on the shirt, its list of the items
/// no longer in the inventory open. Capture 620.
///
/// `aurora-tags-takeback`: the same with that list closed, and the HUD of it
/// back in the inventory (`world::inventory::demo::taken_back`), which asks
/// whether it gets its tags. Capture 660. `aurora-tags-contents`: it comes
/// back from an object's contents instead (`demo::from_contents`).
/// `aurora-tags-take`: the no-copy object rezzed, renamed and taken instead
/// (`demo::take_step`), done at 630. Capture 690.
///
/// `aurora-tags-note`: at 600, the description and the notecard of
/// `build.script` open under its row, that notecard selected. Capture 620.
///
/// `tag-view|aurora-tag-view|aurora-tag-view-medium`: at 600, `object` browsed, open in Aurora's
/// column, and the item under two of its tags selected. Capture 620.
pub fn demo_frame(ctx: &egui::Context, inv: &Inventory, st: &mut InventoryUi, prefs: &InventoryPreferences, frame: u64) {
    let selected: &[u128] = match frame {
        600 => &[8100],
        700 => &[8100, 8102, 8111],
        _ => return,
    };
    let Some(mode) = demo_mode() else { return };
    if mode.contains("tag-view") {
        if frame == 600
            && let Ok(tag) = TagPath::parse("object")
        {
            browse(inv, st, prefs, &tag);
            st.side.open_tag(&tag);
            st.selected = Some(Uuid::from_u128(8109));
            st.selection = st.selected.into_iter().collect();
        }
        return;
    }
    if mode.ends_with("tags-grouped") {
        if frame == 600 {
            st.selection.clear();
            st.selected = None;
            // (the word the demo's items share, in this language)
            let (object, animation) = (rules::name(inv, Uuid::from_u128(8100)), rules::name(inv, Uuid::from_u128(8101)));
            let shared = object
                .split(' ')
                .filter(|word| animation.contains(word))
                .max_by_key(|word| word.len());
            st.search = shared.unwrap_or(&object).to_owned();
            st.by_tag = true;
            if let Ok(tag) = TagPath::parse("demo") {
                st.result_tree.open_group(&tag);
            }
        }
        return;
    }
    let lost = matches!(
        mode.as_str(),
        "aurora-tags-lost" | "aurora-tags-takeback" | "aurora-tags-contents" | "aurora-tags-take"
    );
    let noted = mode == "aurora-tags-note";
    if (lost || noted) && frame != 600 {
        return;
    }
    let (first, selected) = match (lost, noted) {
        (true, _) => (8111, &[8111][..]),
        (_, true) => (8103, &[8103][..]),
        _ => (8100, selected),
    };
    st.selection = selected.iter().map(|id| Uuid::from_u128(*id)).collect();
    st.selected = Some(Uuid::from_u128(first));
    if noted && let Some(editor) = &mut st.tag_editor {
        let tree = std::mem::take(&mut editor.tree);
        if let Some(node) = tree.iter().find(|node| node.path.as_str() == "build.script") {
            editor.annotate(node);
        }
        editor.tree = tree;
    }
    if frame != 600 {
        return;
    }
    // (once the size of the screen is known: right of the Aurora inventory,
    // left of the properties)
    let x = if mode == "tags" {
        230.0
    } else {
        ctx.content_rect().right() - SIZE.x - 8.0
    };
    widgets::place_floater(ctx, &window_id(st.ui_id), egui::pos2(x, 90.0), SIZE + Vec2::new(0.0, 180.0));
    if mode == "tags" {
        st.dialog = Some(EditDialog::Properties(Uuid::from_u128(8100)));
    }
}

#[cfg(test)]
mod tests;
