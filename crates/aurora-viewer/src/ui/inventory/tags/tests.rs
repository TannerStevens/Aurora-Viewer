use super::*;
use crate::ui::widgets::elide_tests::{Frames, Text};
use aurora_net::inventory::InvItem;
use egui::Key;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn path(tag: &str) -> TagPath {
    TagPath::parse(tag).unwrap()
}

/// The demo's inventory and its tags.
fn inventory() -> Inventory {
    let mut inv = Inventory {
        root: id(1),
        ..Default::default()
    };
    crate::world::inventory::demo::seed(&mut inv, id(2));
    crate::world::inventory::demo::seed_tags(&mut inv);
    inv
}

fn editor(inv: &Inventory, entries: &[u128]) -> (Editor, HashSet<Uuid>) {
    let selection = entries.iter().map(|n| id(*n)).collect();
    let mut editor = Editor::new(Target::Selection);
    editor.refresh(inv, &selection);
    (editor, selection)
}

fn tags_of(inv: &Inventory, item: u128) -> Vec<&str> {
    inv.tags.of(id(item)).iter().map(|tag| inv.tags.path(*tag).as_str()).collect()
}

fn counts(editor: &Editor) -> Vec<(&str, usize)> {
    editor.summary.tags.iter().map(|(tag, n)| (tag.as_str(), *n)).collect()
}

/// The window over an inventory window's selection, in real frames.
struct Window {
    frames: Frames,
    inv: Inventory,
    st: InventoryUi,
    prefs: InventoryPreferences,
}

impl Window {
    fn new(inv: Inventory, selected: &[u128]) -> Self {
        let mut st = InventoryUi {
            selection: selected.iter().map(|n| id(*n)).collect(),
            ..Default::default()
        };
        st.tag_editor = Some(Editor::new(Target::Selection));
        let frames = Frames::new();
        crate::theme::Theme::default().apply(&frames.ctx, 1.0);
        let mut window = Self {
            frames,
            inv,
            st,
            prefs: InventoryPreferences::default(),
        };
        for _ in 0..3 {
            window.frame(Vec::new());
        }
        window
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> Vec<Text> {
        let p = crate::theme::Theme::default().palette();
        let Self { frames, inv, st, prefs } = self;
        frames.run(events, |ui| show(ui.ctx(), &p, inv, st, prefs, &mut Vec::new()))
    }

    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.frame(Vec::new());
        }
    }

    fn key(&mut self, key: Key) {
        self.frame(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        self.frame(Vec::new());
    }

    fn write(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.into())]);
        self.frame(Vec::new());
    }

    fn at(&mut self, text: &str) -> egui::Pos2 {
        let texts = self.frame(Vec::new());
        texts
            .iter()
            .find(|t| t.source == text)
            .unwrap_or_else(|| panic!("{text:?} among {:?}", texts.iter().map(|t| &t.source).collect::<Vec<_>>()))
            .rect
            .center()
    }

    fn shows(&mut self, text: &str) -> bool {
        self.frame(Vec::new()).iter().any(|t| t.source == text)
    }

    fn click_at(&mut self, pos: egui::Pos2) {
        let p = crate::theme::Theme::default().palette();
        let Self { frames, inv, st, prefs } = self;
        frames.click(pos, |ui| show(ui.ctx(), &p, inv, st, prefs, &mut Vec::new()));
        self.frame(Vec::new());
    }

    fn click(&mut self, text: &str) {
        let at = self.at(text);
        self.click_at(at);
    }

    /// The row of a tag, under its pill if it has one.
    fn click_row(&mut self, tag: &str) {
        let texts = self.frame(Vec::new());
        let row = texts.iter().rfind(|t| t.source == tag).expect("the tag's row");
        self.click_at(row.rect.center());
    }

    fn focus_field(&mut self) {
        self.click(aurora_i18n::tr!("inventory-tags-add-hint"));
    }

    fn editor(&self) -> &Editor {
        self.st.tag_editor.as_ref().expect("the window is open")
    }
}

#[test]
fn the_summary_counts_each_item_once_and_leaves_folders_and_the_trash_out() {
    let mut inv = inventory();
    // 8113 is a link to 8100; 8000 a folder
    let (one, _) = editor(&inv, &[8100, 8113, 8000]);
    assert_eq!(one.summary.items.len(), 1);
    assert_eq!(one.summary.name.as_deref(), Some(rules::name(&inv, id(8100)).as_str()));
    assert_eq!(counts(&one), [("demo", 1), ("object.prim", 1)]);
    let (link, _) = editor(&inv, &[8113]);
    assert_eq!(link.summary.name, one.summary.name, "the item the link points to");

    let (many, _) = editor(&inv, &[8100, 8102, 8111]);
    assert_eq!(many.summary.name, None);
    assert_eq!(
        counts(&many),
        [("build.script", 1), ("clothing.shirt", 1), ("demo", 3), ("object.prim", 1)]
    );

    let trash = rules::system(&inv, 14).unwrap();
    inv.items.get_mut(&id(8102)).unwrap().parent = trash;
    inv.generation += 1;
    assert_eq!(taggable(&inv, id(8102)), None);
    let (without, _) = editor(&inv, &[8100, 8102, 8111]);
    assert_eq!(without.summary.items.len(), 2);
}

#[test]
fn the_summary_follows_the_selection_the_inventory_and_the_tags() {
    let mut inv = inventory();
    let (mut editor, mut selection) = editor(&inv, &[8100]);
    let key = editor.key;
    editor.refresh(&inv, &selection);
    assert_eq!(editor.key, key, "nothing changed: not read again");
    // another item, as many of them
    selection = HashSet::from([id(8104)]);
    editor.refresh(&inv, &selection);
    assert_eq!(counts(&editor), [("build.texture", 1)]);
    inv.tags
        .apply(Change::Unassign {
            items: vec![id(8104)],
            tag: path("build.texture"),
        })
        .unwrap();
    editor.refresh(&inv, &selection);
    assert!(counts(&editor).is_empty());
    let mut item: InvItem = inv.items[&id(8104)].clone();
    item.name = "Renamed".into();
    inv.add_items(vec![item]);
    editor.refresh(&inv, &selection);
    assert_eq!(editor.summary.name.as_deref(), Some("Renamed"));
}

#[test]
fn a_partial_tag_goes_to_all_and_undo_gives_back_only_what_it_took() {
    let mut inv = inventory();
    let (mut editor, selection) = editor(&inv, &[8100, 8102, 8111]);
    editor.perform(&mut inv, Ask::Give(path("object.prim")));
    editor.refresh(&inv, &selection);
    assert!(counts(&editor).contains(&("object.prim", 3)));
    editor.perform(&mut inv, Ask::Undo);
    editor.refresh(&inv, &selection);
    assert!(counts(&editor).contains(&("object.prim", 1)));
    assert_eq!(tags_of(&inv, 8100), ["demo", "object.prim"]);
    editor.perform(&mut inv, Ask::Take(path("demo")));
    editor.refresh(&inv, &selection);
    assert!(!counts(&editor).iter().any(|(tag, _)| *tag == "demo"));
    assert_eq!(tags_of(&inv, 8101), ["animation", "demo"], "not selected: kept");
}

/// A click on a partial pill, and on the cross of one, in the window.
#[test]
fn the_pills_answer_the_pointer() {
    let mut window = Window::new(inventory(), &[8100, 8102, 8111]);
    let partial = aurora_i18n::tr!("inventory-tags-partial", some = 1usize, all = 3usize);
    assert!(window.shows(&partial));
    window.click("object.prim");
    assert_eq!(tags_of(&window.inv, 8111), ["clothing.shirt", "demo", "object.prim"]);
    // on all of them: the pill itself does nothing more
    window.click("object.prim");
    assert_eq!(tags_of(&window.inv, 8111), ["clothing.shirt", "demo", "object.prim"]);
    let texts = window.frame(Vec::new());
    let label = texts.iter().find(|t| t.source == "object.prim").unwrap().rect;
    // (the cross: right after the label of a pill without a count)
    window.click_at(egui::pos2(label.right() + 12.0, label.center().y));
    assert_eq!(tags_of(&window.inv, 8100), ["demo"]);
    assert_eq!(tags_of(&window.inv, 8109), ["object.no-copy", "object.prim"], "not selected: kept");
}

#[test]
fn enter_gives_the_tag_typed_and_makes_it_when_it_is_new() {
    let mut window = Window::new(inventory(), &[8104]);
    window.focus_field();
    window.write("demo");
    window.key(Key::Enter);
    assert_eq!(tags_of(&window.inv, 8104), ["build.texture", "demo"]);
    assert!(window.editor().text.is_empty());

    // still in the field: a new one is made and given, in one step
    window.write("dmeo");
    window.key(Key::Enter);
    assert_eq!(tags_of(&window.inv, 8104), ["build.texture", "demo", "dmeo"]);
    assert!(window.editor().text.is_empty());
    assert!(window.inv.tags.undo());
    assert_eq!(window.inv.tags.find(&path("dmeo")), None);
    assert_eq!(tags_of(&window.inv, 8104), ["build.texture", "demo"]);
}

#[test]
fn without_an_item_enter_makes_the_tag_typed() {
    let mut window = Window::new(inventory(), &[]);
    window.focus_field();
    window.write("later");
    window.key(Key::Enter);
    let tag = window.inv.tags.find(&path("later")).expect("made");
    assert_eq!(window.inv.tags.branch_totals()[&tag], 0);
}

#[test]
fn a_row_of_the_list_can_be_clicked() {
    let mut window = Window::new(inventory(), &[8104]);
    window.focus_field();
    window.write("wear.hat");
    let create = aurora_i18n::tr!("inventory-tags-create", tag = "wear.hat");
    window.click(&create);
    assert_eq!(tags_of(&window.inv, 8104), ["build.texture", "wear.hat"]);
}

#[test]
fn tab_writes_the_path_out_and_the_field_keeps_the_keyboard() {
    let mut window = Window::new(inventory(), &[8104]);
    window.focus_field();
    window.write("cloth");
    window.key(Key::Tab);
    assert_eq!(window.editor().text, "clothing");
    window.write(".hat");
    assert_eq!(window.editor().text, "clothing.hat", "the caret is at the end");
    assert_eq!(tags_of(&window.inv, 8104), ["build.texture"], "nothing given yet");
}

/// Escape closes the list alone: egui takes the field's focus on that key
/// before the frame begins, and a dialog behind closes on any Escape left.
#[test]
fn escape_closes_the_list_and_nothing_else() {
    let mut window = Window::new(inventory(), &[8104]);
    window.focus_field();
    window.write("dem");
    assert!(window.editor().listed);
    let left = {
        let p = crate::theme::Theme::default().palette();
        let mut left = true;
        let escape = egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let Window { frames, inv, st, prefs } = &mut window;
        frames.run(vec![escape], |ui| {
            show(ui.ctx(), &p, inv, st, prefs, &mut Vec::new());
            left = ui.input(|i| i.key_pressed(Key::Escape));
        });
        left
    };
    assert!(!left, "the key is taken");
    window.frame(Vec::new());
    assert!(!window.editor().listed);
    window.write("o");
    assert_eq!(window.editor().text, "demo", "the field kept the keyboard");
    window.key(Key::Escape);
    window.key(Key::Escape);
    assert!(window.st.tag_editor.is_some(), "the window does not close on it");
}

/// Up, Down and Enter in the add field are not the list's of the inventory.
#[test]
fn the_field_takes_the_keyboard_from_the_list() {
    let mut window = Window::new(inventory(), &[8104]);
    let list = clipboard::focus_id(&window.st);
    window.frames.ctx.memory_mut(|m| m.request_focus(list));
    window.focus_field();
    assert!(!window.frames.ctx.memory(|m| m.has_focus(list)));
    assert!(window.frames.ctx.text_edit_focused());
}

#[test]
fn without_an_item_a_tag_can_still_be_made() {
    let mut window = Window::new(inventory(), &[]);
    assert!(window.shows(aurora_i18n::tr!("inventory-tags-select")));
    window.focus_field();
    window.write("later");
    window.key(Key::ArrowDown);
    window.key(Key::Enter);
    let tag = window.inv.tags.find(&path("later")).expect("made");
    assert_eq!(window.inv.tags.branch_totals()[&tag], 0);
}

#[test]
fn a_tag_is_renamed_in_its_row_and_a_refusal_is_said_there() {
    let mut window = Window::new(inventory(), &[8100]);
    let start = |window: &mut Window, tag: &str| {
        window.st.tag_editor.as_mut().unwrap().rename = Some(Rename {
            from: path(tag),
            text: tag.into(),
            focus: true,
            error: None,
        });
        window.frame(Vec::new());
        window.frame(Vec::new());
    };
    // the text is selected: what is typed replaces it
    start(&mut window, "object.prim");
    window.write("object.prim.inside");
    window.key(Key::Enter);
    let rename = window.editor().rename.as_ref().expect("still editing");
    assert_eq!(rename.error.as_deref(), Some(aurora_i18n::tr!("inventory-tags-error-inside")));
    // (selected again)
    window.write("thing.prim");
    window.key(Key::Enter);
    assert!(window.editor().rename.is_none());
    assert_eq!(tags_of(&window.inv, 8100), ["demo", "thing.prim"]);
    assert_eq!(window.inv.tags.take_renames(), [(path("object.prim"), path("thing.prim"))]);

    start(&mut window, "thing.prim");
    window.write("lost");
    window.key(Key::Escape);
    assert!(window.editor().rename.is_none());
    start(&mut window, "thing.prim");
    window.write("lost");
    window.focus_field();
    assert!(window.editor().rename.is_none(), "a click elsewhere gives up");
    assert_eq!(tags_of(&window.inv, 8100), ["demo", "thing.prim"]);
}

#[test]
fn a_rename_to_a_tag_that_exists_asks_to_merge() {
    let mut window = Window::new(inventory(), &[8111]);
    let rename = |window: &mut Window| {
        window.st.tag_editor.as_mut().unwrap().rename = Some(Rename {
            from: path("clothing.shirt"),
            text: "clothing.shirt".into(),
            focus: true,
            error: None,
        });
        window.frame(Vec::new());
        window.frame(Vec::new());
        window.write("demo");
        window.key(Key::Enter);
    };
    let question = aurora_i18n::tr!(
        "inventory-tags-merge-confirm",
        tag = "clothing.shirt",
        into = "demo",
        count = 1usize
    );
    rename(&mut window);
    assert!(window.editor().rename.is_none() && window.shows(&question));
    window.click(aurora_i18n::tr!("common-cancel"));
    assert!(!window.shows(&question));
    assert_eq!(tags_of(&window.inv, 8111), ["clothing.shirt", "demo"], "nothing changed");
    rename(&mut window);
    window.click(aurora_i18n::tr!("inventory-tags-merge"));
    assert!(!window.shows(&question));
    assert_eq!(tags_of(&window.inv, 8111), ["demo"]);
    assert_eq!(window.inv.tags.take_renames(), [(path("clothing.shirt"), path("demo"))]);
    window.click(aurora_i18n::tr!("inventory-undo"));
    assert_eq!(tags_of(&window.inv, 8111), ["clothing.shirt", "demo"]);
}

#[test]
fn a_search_of_two_tags_merged_keeps_one_rule() {
    use super::super::smart::{Field, Node, Op, Rule, SmartQuery};
    let mut query = SmartQuery::tagged_under(&path("a"));
    for tag in ["b", "a.c"] {
        query.root.nodes.push(Node::Rule(Rule::text(Field::Tag, Op::Is, tag)));
    }
    assert!(query.rename_tag(&path("b"), &path("a")));
    let mut expected = SmartQuery::tagged_under(&path("a"));
    expected.root.nodes.push(Node::Rule(Rule::text(Field::Tag, Op::Is, "a.c")));
    assert_eq!(query, expected);
}

#[test]
fn the_tree_counts_what_a_search_of_the_tag_finds() {
    let mut inv = inventory();
    let items = vec![snapshot(&inv, id(8100)).unwrap()];
    let tag = path("object.mesh");
    inv.tags.apply(Change::Assign { items, tag }).unwrap();
    let (editor, _) = editor(&inv, &[]);
    let shown = |tag: &str| editor.tree.iter().find(|node| node.path.as_str() == tag).unwrap().items;
    // 8100 has "object.prim" and "object.mesh", 8109 two of the branch: each once
    let under = inv.tags.subtree(inv.tags.find(&path("object")).unwrap());
    let held: Vec<Uuid> = inv
        .items
        .keys()
        .copied()
        .filter(|item| inv.tags.of(*item).iter().any(|tag| under.contains(tag)))
        .collect();
    assert!(held.contains(&id(8100)) && held.contains(&id(8109)));
    assert_eq!(shown("object"), held.len());
    assert_eq!(shown("clothing"), 2);
    assert_eq!(shown("clothing.shirt"), 1);
}

#[test]
fn deleting_asks_first_and_undo_brings_the_branch_back() {
    let mut window = Window::new(inventory(), &[8111]);
    window.st.tag_editor.as_mut().unwrap().delete = Some(path("clothing"));
    let question = aurora_i18n::tr!("inventory-tags-delete-branch", tag = "clothing", count = 2usize);
    assert!(window.shows(&question));
    window.click(aurora_i18n::tr!("common-delete"));
    assert_eq!(tags_of(&window.inv, 8111), ["demo"]);
    assert!(window.editor().delete.is_none());
    window.click(aurora_i18n::tr!("inventory-undo"));
    assert_eq!(tags_of(&window.inv, 8111), ["clothing.shirt", "demo"]);
}

#[test]
fn a_read_only_file_shows_its_tags_and_edits_none() {
    let mut inv = inventory();
    let folder = std::env::temp_dir().join(format!("aurora-tags-window-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join(crate::world::inventory::tags::FILE);
    std::fs::write(&file, r#"{"version":999,"tags":{"demo":[]}}"#).unwrap();
    inv.tags = Tags::open(file);
    let mut window = Window::new(inv, &[8100]);
    let started = std::time::Instant::now();
    while !window.inv.tags.poll() && started.elapsed().as_secs() < 10 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(window.inv.tags.read_only());
    assert!(window.shows(aurora_i18n::tr!("inventory-tags-read-only")));
    window.focus_field();
    window.write("demo");
    assert!(window.editor().text.is_empty());
    drop(window);
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn the_editor_follows_the_selection_or_keeps_to_its_item() {
    let mut st = InventoryUi {
        selection: HashSet::from([id(8100)]),
        ..Default::default()
    };
    let target = |st: &InventoryUi| st.tag_editor.as_ref().unwrap().target;
    open(&mut st, &[id(8100)]);
    assert_eq!(target(&st), Target::Selection);
    open(&mut st, &[id(8104)]);
    assert_eq!(target(&st), Target::Item(id(8104)));
    open_item(&mut st, id(8100));
    assert_eq!(target(&st), Target::Item(id(8100)));
    assert!(st.has_dialog(), "it outlives its closed window");
}

#[test]
fn a_browse_goes_to_the_main_window_when_this_one_shows_no_list() {
    let inv = inventory();
    let prefs = InventoryPreferences::default();
    let mut st = InventoryUi::default();
    let mut actions = Vec::new();
    browse_from(&inv, &mut st, &prefs, path("demo"), &mut actions);
    assert!(matches!(actions.as_slice(), [InvAction::SearchTag(tag)] if *tag == path("demo")));
    assert!(st.tag_view.is_none());
    actions.clear();
    st.was_open = true;
    browse_from(&inv, &mut st, &prefs, path("demo"), &mut actions);
    assert!(actions.is_empty());
    assert_eq!(st.tag_view, Some(path("demo")));
    // the listings panel is a host's list, without a search
    st.ui_id = listings::PANEL;
    browse_from(&inv, &mut st, &prefs, path("demo"), &mut actions);
    assert_eq!(actions.len(), 1);
}

#[test]
fn two_lines_of_pills_leave_a_place_for_the_count_of_the_rest() {
    assert_eq!(fitting(&[50.0, 40.0], 20.0, 100.0), 2);
    // two a line
    assert_eq!(fitting(&[45.0; 4], 20.0, 100.0), 4);
    // the fourth gives its place to the count
    assert_eq!(fitting(&[45.0; 9], 20.0, 100.0), 3);
    // each as wide as the row
    assert_eq!(fitting(&[100.0; 3], 20.0, 100.0), 1);
    assert_eq!(fitting(&[], 20.0, 100.0), 0);
}

/// The texts of the details' and the properties' row of an item.
fn row_texts(inv: &Inventory, prefs: &InventoryPreferences, item: Uuid) -> Vec<String> {
    let mut frames = Frames::new();
    crate::theme::Theme::default().apply(&frames.ctx, 1.0);
    let p = crate::theme::Theme::default().palette();
    let texts = frames.run(Vec::new(), |ui| {
        ui.set_max_width(276.0);
        assert_eq!(row(ui, &p, inv, prefs, item), None, "nothing clicked");
    });
    // (an icon without its texture is drawn as its name)
    texts.into_iter().map(|t| t.source).filter(|t| t != "pencil-filled").collect()
}

#[test]
fn the_row_shows_an_items_tags_and_nothing_where_there_are_none_to_give() {
    let mut inv = inventory();
    let prefs = InventoryPreferences::default();
    let title = aurora_i18n::tr!("inventory-tags");
    assert_eq!(row_texts(&inv, &prefs, id(8100)), [title, "demo", "object.prim"]);
    // its link shows the same
    assert_eq!(row_texts(&inv, &prefs, id(8113)), [title, "demo", "object.prim"]);
    assert_eq!(row_texts(&inv, &prefs, id(8105)), [title, aurora_i18n::tr!("inventory-tags-none")]);
    assert!(row_texts(&inv, &prefs, id(8000)).is_empty(), "a folder");
    let off = InventoryPreferences {
        tags_enabled: false,
        ..Default::default()
    };
    assert!(row_texts(&inv, &off, id(8100)).is_empty());
    for n in 0..12 {
        let items = vec![snapshot(&inv, id(8100)).unwrap()];
        let tag = path(&format!("a-longer-tag.number-{n}"));
        inv.tags.apply(Change::Assign { items, tag }).unwrap();
    }
    let shown = row_texts(&inv, &prefs, id(8100));
    assert!(shown.last().unwrap().starts_with('+') && shown.len() < 8, "{shown:?}");
    // an object's notecard: a one-item inventory without a root
    inv.root = Uuid::nil();
    assert!(row_texts(&inv, &prefs, id(8100)).is_empty());
}

#[test]
fn old_settings_load_with_the_tags_on() {
    let old: InventoryPreferences = serde_json::from_str("{}").expect("empty settings");
    assert!(old.tags_enabled);
}

#[test]
fn turning_the_tags_off_closes_the_window_and_keeps_the_tags() {
    let mut window = Window::new(inventory(), &[8100]);
    window.prefs.tags_enabled = false;
    window.frame(Vec::new());
    assert!(window.st.tag_editor.is_none());
    assert_eq!(tags_of(&window.inv, 8100), ["demo", "object.prim"]);
}

/// The window keeps its size with many tags, its note inside.
#[test]
fn the_window_keeps_its_size() {
    let ui_id = id(77);
    widgets::steady_tests::assert_window_steady(
        &window_id(ui_id),
        &[SIZE, Vec2::new(300.0, 320.0)],
        aurora_i18n::tr!("inventory-tags-private-export"),
        || {
            let mut inv = inventory();
            for n in 0..40 {
                let items = vec![snapshot(&inv, id(8100)).unwrap()];
                let tag = path(&format!("many.of-them.number-{n}"));
                inv.tags.apply(Change::Assign { items, tag }).unwrap();
            }
            let mut st = InventoryUi {
                ui_id,
                selection: HashSet::from([id(8100), id(8102)]),
                ..Default::default()
            };
            st.tag_editor = Some(Editor::new(Target::Selection));
            (inv, st, InventoryPreferences::default())
        },
        |(inv, st, prefs), ctx, p| show(ctx, p, inv, st, prefs, &mut Vec::new()),
    );
}

fn describe(inv: &mut Inventory, tag: &str, text: &str) {
    let text = text.into();
    inv.tags.apply(Change::Describe { tag: path(tag), text }).unwrap();
}

fn link_to(inv: &mut Inventory, tag: &str, notecard: u128) {
    let notecard = Some(id(notecard));
    inv.tags.apply(Change::Link { tag: path(tag), notecard }).unwrap();
}

fn said(window: &Window, tag: &str) -> (String, Option<u128>) {
    let tags = &window.inv.tags;
    let tag = tags.find(&path(tag)).expect("the tag");
    (tags.description(tag).to_owned(), tags.notecard(tag).map(|id| id.as_u128()))
}

impl Window {
    /// Opens the note row of a tag.
    fn annotate(&mut self, tag: &str) {
        let editor = self.st.tag_editor.as_mut().unwrap();
        let tree = std::mem::take(&mut editor.tree);
        editor.annotate(tree.iter().find(|node| node.path == path(tag)).expect("its row"));
        editor.tree = tree;
        self.frames(3);
    }
}

#[test]
fn a_description_is_written_under_its_tag() {
    let mut window = Window::new(inventory(), &[8100]);
    window.annotate("build");
    assert!(window.shows("build"), "its row stays");
    window.write("Things\nto  build");
    window.key(Key::Enter);
    assert_eq!(said(&window, "build").0, "Things to build");
    assert!(window.editor().note.is_none());
    // given up by Escape alone, not by a click elsewhere
    window.annotate("build");
    window.write(" more");
    window.click_row("demo");
    assert!(window.editor().note.is_some());
    assert!(tags_of(&window.inv, 8100).contains(&"demo"), "no click on the row");
    window.key(Key::Escape);
    assert!(window.editor().note.is_some(), "pressed elsewhere");
    window.click("Things to build more");
    window.key(Key::Escape);
    assert!(window.editor().note.is_none() && window.st.tag_editor.is_some());
    assert_eq!(said(&window, "build").0, "Things to build");
    // too long: said, and not saved
    window.annotate("build");
    window.write(&"x".repeat(MAX_DESCRIPTION));
    let long = aurora_i18n::tr!("inventory-tags-error-description-long", max = MAX_DESCRIPTION);
    assert!(window.shows(&long));
    window.key(Key::Enter);
    assert!(window.editor().note.is_some());
    // saved empty: none
    window.st.tag_editor.as_mut().unwrap().note.as_mut().unwrap().text.clear();
    window.click(aurora_i18n::tr!("common-save"));
    assert_eq!(said(&window, "build").0, "");
}

#[test]
fn a_tag_is_linked_to_the_one_notecard_selected() {
    // 8103 is a notecard
    let mut window = Window::new(inventory(), &[8100]);
    window.annotate("build.texture");
    let link = aurora_i18n::tr!("inventory-tags-notecard-link");
    window.write("kept");
    window.click(link);
    assert_eq!(said(&window, "build.texture").1, None, "an object is selected");
    window.st.selection = HashSet::from([id(8100), id(8103)]);
    window.click(link);
    assert_eq!(said(&window, "build.texture").1, None, "two items are");
    window.st.selection = HashSet::from([id(8103)]);
    window.click(link);
    assert_eq!(said(&window, "build.texture"), (String::new(), Some(8103)));
    assert_eq!(window.editor().note.as_ref().unwrap().text, "kept");
    assert!(window.shows(&rules::name(&window.inv, id(8103))));
    window.click(aurora_i18n::tr!("inventory-tags-notecard-unlink"));
    assert_eq!(said(&window, "build.texture").1, None);
}

#[test]
fn a_linked_notecard_opens_from_the_row_and_says_when_it_is_gone() {
    let mut inv = inventory();
    link_to(&mut inv, "demo", 8103);
    link_to(&mut inv, "build", 9999);
    for folder in inv.folders.values_mut() {
        folder.state = crate::world::inventory::FetchState::Fetched;
    }
    let mut window = Window::new(inv, &[8103]);
    window.annotate("demo");
    let open = window.at(aurora_i18n::tr!("inventory-tags-notecard-open"));
    let p = crate::theme::Theme::default().palette();
    let mut actions = Vec::new();
    let Window { frames, inv, st, prefs } = &mut window;
    frames.click(open, |ui| show(ui.ctx(), &p, inv, st, prefs, &mut actions));
    assert!(matches!(actions.as_slice(), [InvAction::Preview(item, _)] if *item == id(8103)));

    // not all read yet: no warning, nothing to unlink
    let unlink = aurora_i18n::tr!("inventory-tags-notecard-unlink");
    window.annotate("build");
    assert!(window.shows(aurora_i18n::tr!("inventory-tags-notecard-waiting")) && !window.shows(unlink));
    window.inv.set_background_idle(true);
    assert!(window.shows(aurora_i18n::tr!("inventory-tags-notecard-gone")) && window.shows(unlink));
    window.click(aurora_i18n::tr!("inventory-tags-notecard-link"));
    assert_eq!(said(&window, "build").1, Some(8103));
    // in the Trash
    let trash = rules::system(&window.inv, 14).unwrap();
    window.inv.items.get_mut(&id(8103)).unwrap().parent = trash;
    window.inv.generation += 1;
    assert!(window.shows(aurora_i18n::tr!("inventory-tags-notecard-gone")));
    window.click(unlink);
    assert_eq!(said(&window, "build").1, None);
}

#[test]
fn a_description_is_told_where_its_tag_is() {
    let mut inv = inventory();
    describe(&mut inv, "demo", "Shown to visitors");
    let mut window = Window::new(inv, &[8100]);
    let texts = window.frame(Vec::new());
    let places: Vec<_> = texts.iter().filter(|t| t.source == "demo").map(|t| t.rect.center()).collect();
    assert_eq!(places.len(), 2, "its pill and its row");
    let p = crate::theme::Theme::default().palette();
    for at in places {
        let Window { frames, inv, st, prefs } = &mut window;
        let texts = frames.hover(at, |ui| show(ui.ctx(), &p, inv, st, prefs, &mut Vec::new()));
        assert!(texts.iter().any(|t| t.source.contains("Shown to visitors")));
    }
}

#[test]
fn a_merge_says_when_it_drops_a_note() {
    let mut inv = inventory();
    let drops = |inv: &Inventory| inv.tags.merge_drops(&path("build"), &path("demo"));
    inv.tags.apply(Change::Create { tag: path("demo.script") }).unwrap();
    describe(&mut inv, "build.script", "one");
    link_to(&mut inv, "demo.script", 8103);
    assert!(!drops(&inv), "one each");
    describe(&mut inv, "demo.script", "one");
    assert!(!drops(&inv), "the same");
    describe(&mut inv, "demo.script", "two");
    assert!(drops(&inv), "under the tags merged");
    let mut window = Window::new(inv, &[]);
    window.st.tag_editor.as_mut().unwrap().merge = Some((path("build"), path("demo")));
    assert!(window.shows(aurora_i18n::tr!("inventory-tags-merge-drops")));
}

/// An inventory window that browses `tag`.
fn browsing(inv: &Inventory, tag: &str) -> InventoryUi {
    let mut st = InventoryUi::default();
    browse(inv, &mut st, &InventoryPreferences::default(), &path(tag));
    assert_eq!(st.tag_view, Some(path(tag)));
    st
}

/// What its list holds.
fn listed(inv: &Inventory, st: &mut InventoryUi) -> Vec<u128> {
    let facts = Facts::default();
    let prefs = InventoryPreferences::default();
    let mut view = std::mem::take(&mut st.view);
    view.search(
        inv,
        inv.root,
        &st.search,
        &prefs,
        &st.filters,
        st.tab,
        st.links_filter,
        st.clusters(),
        &facts,
        facts.agent,
        1000,
    );
    st.view = view;
    let mut ids: Vec<u128> = st.view.results.iter().map(|id| id.as_u128()).collect();
    ids.sort_unstable();
    ids
}

#[test]
fn a_tag_browsed_lists_its_items_and_their_links_under_the_other_filters() {
    let mut inv = inventory();
    let mut st = browsing(&inv, "object");
    // 8113 is a link to 8100
    assert_eq!(listed(&inv, &mut st), [8100, 8109, 8110, 8113]);
    st.tag_view = Some(path("object.prim"));
    assert_eq!(listed(&inv, &mut st), [8100, 8109, 8113]);
    st.filters.links = view::Links::Exclude;
    assert_eq!(listed(&inv, &mut st), [8100, 8109]);
    st.filters.always_folders = true;
    assert_eq!(listed(&inv, &mut st), [8100, 8109], "no folder of its own");
    st.search = rules::name(&inv, id(8109)).to_lowercase();
    assert_eq!(listed(&inv, &mut st), [8109]);
    st.search.clear();
    inv.tags
        .apply(Change::Unassign {
            items: vec![id(8109)],
            tag: path("object.prim"),
        })
        .unwrap();
    assert_eq!(listed(&inv, &mut st), [8100], "a change of the tags lists them again");
    inv.tags.apply(Change::Delete { tag: path("object.prim") }).unwrap();
    assert_eq!(listed(&inv, &mut st), [0u128; 0]);
}

#[test]
fn browsing_a_tag_leaves_the_search_the_rules_and_the_links_of_an_item() {
    let inv = inventory();
    let prefs = InventoryPreferences::default();
    // the text typed before the advanced search does not come back
    let mut st = InventoryUi {
        search: "hat".into(),
        ..Default::default()
    };
    controls::init_filters(&mut st, &prefs);
    st.enter_advanced(view::SearchField::Name);
    browse(&inv, &mut st, &prefs, &path("object"));
    assert!(!st.advanced && st.filters.smart.is_none() && st.search.is_empty());
    assert!(st.result_view());

    // the filters Find links set aside do
    let mut st = InventoryUi::default();
    controls::init_filters(&mut st, &prefs);
    st.filters.types = 1 << 6;
    st.find_links(id(8100));
    browse(&inv, &mut st, &prefs, &path("object"));
    assert!(st.links_filter.is_none() && st.saved_filters.is_none());
    assert_eq!((st.filters.links, st.filters.types), (view::Links::Include, 1 << 6));

    // from another tab: that one shows no tag
    let mut st = InventoryUi::default();
    set_tab(&mut st, &prefs, RECENT_TAB);
    st.search = "recent".into();
    browse(&inv, &mut st, &prefs, &path("object"));
    assert_eq!((st.tab, st.browse), (0, inv.root));
    set_tab(&mut st, &prefs, RECENT_TAB);
    assert!(st.tag_view.is_none());
    set_tab(&mut st, &prefs, 0);
    assert_eq!(st.tag_view, Some(path("object")), "as Find links, there on the way back");
}

#[test]
fn going_elsewhere_leaves_the_tag_browsed() {
    let inv = inventory();
    let prefs = InventoryPreferences::default();
    let ways: [(&str, &dyn Fn(&mut InventoryUi)); 7] = [
        ("a folder", &|st| aurora::browse(st, &prefs, id(8000))),
        ("a smart search", &|st| st.open_smart(None, Default::default())),
        ("find similar", &|st| st.find_similar(Default::default())),
        ("find links", &|st| st.find_links(id(8100))),
        ("show original", &|st| st.show_original(&inv, id(8100))),
        ("advanced search", &|st| st.enter_advanced(view::SearchField::Name)),
        ("the clear button", &|st| st.clear_search_field()),
    ];
    for (way, go) in ways {
        let mut st = browsing(&inv, "object");
        go(&mut st);
        assert!(st.tag_view.is_none(), "{way}");
    }
    // Find similar, then quick search: no tag comes back
    let mut st = browsing(&inv, "object");
    st.find_similar(Default::default());
    st.leave_advanced();
    assert!(st.tag_view.is_none());
}

#[test]
fn the_clear_button_takes_the_text_then_the_tag_then_the_filters() {
    let inv = inventory();
    let mut st = browsing(&inv, "object");
    st.search = "red".into();
    st.filters.types = 1 << 6;
    st.clear_search_field();
    assert!(st.search.is_empty() && st.tag_view.is_some());
    st.clear_search_field();
    assert!(st.tag_view.is_none() && st.filters.types == 1 << 6);
    st.clear_search_field();
    assert_eq!(st.filters.types, u32::MAX);
}

#[test]
fn the_tag_browsed_follows_a_rename_and_closes_once_gone() {
    let mut inv = inventory();
    let window = |tag: &str| {
        let mut st = browsing(&inv, tag);
        st.tab_filters[2].tag_view = Some(path(tag));
        st
    };
    let mut st = window("object.prim");
    st.windows.push(InventoryWindow {
        id: id(1),
        root: Uuid::nil(),
        additional: true,
        state: Box::new(window("object")),
        open: true,
    });
    inv.tags
        .apply(Change::Rename {
            tag: path("object"),
            to: path("thing"),
        })
        .unwrap();
    for (from, to) in inv.tags.take_renames() {
        st.rename_tag(&from, &to);
    }
    st.leave_lost_tags(&inv.tags, true);
    let views = |st: &InventoryUi| (st.tag_view.clone(), st.tab_filters[2].tag_view.clone());
    assert_eq!(views(&st), (Some(path("thing.prim")), Some(path("thing.prim"))));
    assert_eq!(views(&st.windows[0].state), (Some(path("thing")), Some(path("thing"))));

    // not while the tags are still read
    let unread = Tags::open(std::env::temp_dir().join(format!("aurora-tags-{}", Uuid::new_v4())));
    assert!(!unread.ready());
    st.leave_lost_tags(&unread, true);
    assert!(st.tag_view.is_some());
    inv.tags.apply(Change::Delete { tag: path("thing.prim") }).unwrap();
    st.leave_lost_tags(&inv.tags, true);
    assert_eq!(views(&st), (None, None));
    assert!(st.windows[0].state.tag_view.is_some(), "its own tag is still there");
    // the tags turned off
    st.leave_lost_tags(&inv.tags, false);
    assert_eq!(views(&st.windows[0].state), (None, None));
}

/// The rows of the tag browsed, indented by their depth: `+` or `-` and the
/// tag for a cluster (and its count), `*` before another row of an item.
fn rows(st: &InventoryUi) -> Vec<String> {
    let clusters = st.view.clusters.as_ref().expect("a tag is browsed");
    st.result_tree
        .rows
        .iter()
        .map(|row| {
            let text = match row.kind {
                view::RowKind::Cluster(index) => {
                    let cluster = clusters.get(index).unwrap();
                    format!("{}{} {}", if row.open { '-' } else { '+' }, cluster.label(), cluster.count)
                }
                view::RowKind::Entry => row.id.as_u128().to_string(),
                view::RowKind::Proxy(_) => format!("*{}", row.id.as_u128()),
            };
            format!("{}{text}", " ".repeat(row.depth))
        })
        .collect()
}

fn order(st: &InventoryUi) -> Vec<u128> {
    st.result_tree.order.iter().map(|id| id.as_u128()).collect()
}

fn list(inv: &Inventory, st: &mut InventoryUi) {
    listed(inv, st);
    prepare_result_tree(st, inv, inv.root);
}

fn assign(inv: &mut Inventory, items: &[u128], tag: &str) {
    let items = items.iter().filter_map(|n| tags::snapshot(inv, id(*n))).collect();
    inv.tags.apply(Change::Assign { items, tag: path(tag) }).unwrap();
}

/// A click on the header of a tag, "" for the results without one.
fn toggle(st: &mut InventoryUi, tag: &str) {
    let clusters = st.view.clusters.as_ref().expect("listed under tags");
    let index = (0..)
        .map_while(|index| clusters.get(index))
        .position(|cluster| cluster.key() == tag);
    st.toggle_cluster(index.unwrap_or_else(|| panic!("{tag} is listed")) as u32);
}

/// A few items named so that they sort by number, tagged under `a`.
fn clustered() -> (Inventory, InventoryUi) {
    let mut inv = Inventory {
        root: id(1),
        ..Default::default()
    };
    inv.created_folders(vec![aurora_net::inventory::InvFolder {
        id: id(1),
        type_default: 8,
        ..Default::default()
    }]);
    inv.add_items(
        (10..20)
            .map(|n| InvItem {
                id: id(n),
                parent: id(1),
                name: format!("item {n}"),
                asset_type: 6,
                inv_type: 6,
                ..Default::default()
            })
            .collect(),
    );
    assign(&mut inv, &[12, 11], "a.b");
    assign(&mut inv, &[11, 13], "a.b.deep");
    assign(&mut inv, &[12, 14], "a.c");
    assign(&mut inv, &[15, 11], "a");
    assign(&mut inv, &[16], "z");
    inv.tags.apply(Change::Create { tag: path("a.empty") }).unwrap();
    let mut st = browsing(&inv, "a");
    list(&inv, &mut st);
    (inv, st)
}

#[test]
fn a_tag_browsed_lists_its_tags_then_its_items_each_under_all_its_tags() {
    let (mut inv, mut st) = clustered();
    assert_eq!(
        rows(&st),
        [
            "-b 3", " -deep 2", "  11", "  13", " *11", " 12", "-c 2", " *12", " 14", "*11", "15"
        ]
    );
    assert_eq!(order(&st), [11, 13, 12, 14, 15], "each item once");
    assert_eq!(st.result_tree.row_of(id(14)), Some(8), "not its place in the order");
    assert_eq!(st.result_tree.row_of(Uuid::nil()), None, "a cluster has no id");
    assert!(!st.result_tree.folds(Uuid::nil()));

    // the search box still narrows it, and an empty cluster goes
    st.search = "14".into();
    list(&inv, &mut st);
    assert_eq!(rows(&st), ["-c 1", " 14"]);
    st.search.clear();
    // nothing browsed any more: the folders again
    st.tag_view = None;
    st.search = "14".into();
    list(&inv, &mut st);
    assert!(st.view.clusters.is_none());
    assert!(st.result_tree.rows.iter().all(|row| row.kind == view::RowKind::Entry));
    // a tag that is gone lists nothing
    st.tag_view = Some(path("a"));
    st.search.clear();
    inv.tags.apply(Change::Delete { tag: path("a") }).unwrap();
    list(&inv, &mut st);
    assert!(rows(&st).is_empty());
}

#[test]
fn closing_a_cluster_moves_an_items_place_to_the_next_one_in_sight() {
    let (inv, mut st) = clustered();
    st.selection = [11, 13].map(id).into();
    st.selected = Some(id(13));
    st.anchor = Some(id(13));
    toggle(&mut st, "a.b.deep");
    assert_eq!(rows(&st)[..4], ["-b 3", " +deep 2", " 11", " 12"]);
    assert_eq!(st.selection, HashSet::from([id(11)]), "13 has no row left");
    assert_eq!((st.selected, st.anchor), (None, None));
    toggle(&mut st, "a.b");
    assert_eq!(rows(&st), ["+b 3", "-c 2", " 12", " 14", "11", "15"]);
    assert_eq!(st.selection, HashSet::from([id(11)]));

    // a reveal opens the way to an item hidden, and to that one only
    st.reveal = Some(id(12));
    list(&inv, &mut st);
    assert_eq!(rows(&st)[0], "+b 3", "12 is in sight under c");
    st.reveal = Some(id(13));
    list(&inv, &mut st);
    assert_eq!(rows(&st)[..4], ["-b 3", " -deep 2", "  11", "  13"]);

    // Collapse all, Expand all
    st.reveal = None;
    st.selection = [11, 14].map(id).into();
    st.expand_all = Some(false);
    list(&inv, &mut st);
    assert_eq!(rows(&st), ["+b 3", "+c 2", "11", "15"]);
    assert_eq!(st.selection, HashSet::from([id(11)]));
    st.expand_all = Some(true);
    list(&inv, &mut st);
    assert_eq!(st.result_tree.rows.len(), 11);
}

#[test]
fn a_closed_cluster_follows_a_rename_and_another_tag_starts_at_the_top() {
    let (mut inv, mut st) = clustered();
    toggle(&mut st, "a.b");
    st.scroll_restore = None;
    inv.tags
        .apply(Change::Rename {
            tag: path("a"),
            to: path("n"),
        })
        .unwrap();
    st.rename_tag(&path("a"), &path("n"));
    list(&inv, &mut st);
    assert_eq!(rows(&st)[..2], ["+b 3", "-c 2"]);
    assert_eq!(st.scroll_restore, None, "the same tag keeps its place");
    st.tag_view = Some(path("n.b"));
    list(&inv, &mut st);
    assert!(st.scroll_restore.is_some());
    assert_eq!(rows(&st), ["-deep 2", " 11", " 13", "*11", "12"]);
}

#[test]
fn left_closes_the_cluster_and_goes_on_to_the_next_item() {
    let (_, mut st) = clustered();
    let select = |st: &mut InventoryUi, n| {
        st.selection = HashSet::from([id(n)]);
        st.selected = Some(id(n));
    };
    // 11 stays: it is listed under b too
    select(&mut st, 11);
    st.close_cluster_of(id(11));
    assert_eq!(rows(&st)[..3], ["-b 3", " +deep 2", " 11"]);
    assert_eq!(st.selected, Some(id(11)));
    // again: its place now is among the browsed tag's own items
    st.close_cluster_of(id(11));
    assert_eq!(rows(&st), ["+b 3", "-c 2", " 12", " 14", "11", "15"]);
    assert_eq!(st.selected, Some(id(11)));
    st.close_cluster_of(id(11));
    assert_eq!(st.result_tree.rows.len(), 6, "under no cluster: nothing to close");
    // 14 is hidden: the next one
    select(&mut st, 14);
    st.close_cluster_of(id(14));
    assert_eq!(rows(&st), ["+b 3", "+c 2", "11", "15"]);
    assert_eq!((st.selected, st.selection.len()), (Some(id(11)), 1));

    // nothing after: the one before, then nothing at all
    let (mut inv, _) = clustered();
    let own = [15, 11].map(id).to_vec();
    inv.tags
        .apply(Change::Unassign {
            items: own,
            tag: path("a"),
        })
        .unwrap();
    let mut st = browsing(&inv, "a");
    list(&inv, &mut st);
    select(&mut st, 14);
    st.close_cluster_of(id(14));
    assert_eq!(st.selected, Some(id(12)), "the last one above");
    st.close_cluster_of(id(12));
    assert_eq!((st.selected, st.selection.len()), (None, 0));
}

#[test]
fn a_page_and_a_sibling_count_the_rows_shown() {
    let (_, st) = clustered();
    let tree = &st.result_tree;
    // rows: b, deep, 11, 13, *11, 12, c, *12, 14, *11, 15
    assert_eq!(tree.page(id(11), 3, true), Some(id(12)));
    assert_eq!(tree.page(id(12), 1, true), Some(id(14)), "past the header and the other row");
    assert_eq!(tree.page(id(12), 99, true), Some(id(15)));
    assert_eq!(tree.page(id(15), 1, true), Some(id(15)));
    assert_eq!(tree.page(id(15), 6, false), Some(id(12)));
    assert_eq!(tree.page(id(15), 1, false), Some(id(14)));
    assert_eq!(tree.page(id(11), 9, false), Some(id(11)));
    let beside = |n, down| tree.sibling(tree.row_of(id(n)).unwrap(), down).map(|id| id.as_u128());
    assert_eq!((beside(11, true), beside(13, false)), (Some(13), Some(11)));
    assert_eq!((beside(13, true), beside(12, true), beside(14, false)), (None, None, None));
    assert_eq!(beside(15, false), None);
}

/// "All tags" shows a tag's items, in this window or, where it has no list,
/// in the main one.
#[test]
fn the_editor_shows_the_items_of_a_tag() {
    let mut window = Window::new(inventory(), &[]);
    window.st.was_open = true;
    // the first tag's row, its first button
    let at = window.at("animation");
    let right = window.at(aurora_i18n::tr!("inventory-tags-private-export"));
    window.frame(vec![egui::Event::PointerMoved(at)]);
    let mut x = at.x;
    while window.st.tag_view.is_none() && x < right.x + 400.0 {
        x += 12.0;
        if window
            .st
            .tag_editor
            .as_ref()
            .is_none_or(|editor| editor.delete.is_some() || editor.rename.is_some())
        {
            break;
        }
        window.click_at(egui::pos2(x, at.y));
    }
    assert_eq!(window.st.tag_view, Some(path("animation")));
    assert!(window.st.tag_editor.is_some(), "the window stays");
}

/// A name search with its results under their tags.
fn grouped() -> (Inventory, InventoryUi) {
    let (mut inv, _) = clustered();
    inv.created_folders(vec![aurora_net::inventory::InvFolder {
        id: id(2),
        parent: id(1),
        name: "item folder".into(),
        ..Default::default()
    }]);
    let mut st = InventoryUi {
        search: "item".into(),
        by_tag: true,
        ..Default::default()
    };
    list(&inv, &mut st);
    (inv, st)
}

#[test]
fn results_under_their_tags_start_closed_with_the_untagged_last() {
    let (inv, mut st) = grouped();
    let untagged = aurora_i18n::tr!("inventory-tags-untagged");
    let last = format!("+{untagged} 4");
    assert_eq!(rows(&st), ["+a 5", "+z 1", &last]);
    assert!(order(&st).is_empty());
    assert_eq!(st.view.results.len(), 10, "each item once, and no folder");
    assert!(st.view.lists(&inv, inv.root, id(17)) && !st.view.lists(&inv, inv.root, id(2)));

    toggle(&mut st, "a");
    assert_eq!(rows(&st), ["-a 5", " +b 3", " +c 2", " 11", " 15", "+z 1", &last]);
    toggle(&mut st, "");
    assert_eq!(rows(&st)[6..], [format!("-{untagged} 4").as_str(), " 10", " 17", " 18", " 19"]);
    // the search narrows them, and what is open stays so
    st.search = "item 1+9".into();
    list(&inv, &mut st);
    assert_eq!(rows(&st), [format!("-{untagged} 1").as_str(), " 19"]);
    st.search = "item".into();
    list(&inv, &mut st);
    assert_eq!(rows(&st)[0], "-a 5");

    // a reveal opens the way to an item, Expand all everything
    st.reveal = Some(id(13));
    list(&inv, &mut st);
    assert_eq!(rows(&st)[..5], ["-a 5", " -b 3", "  -deep 2", "   11", "   13"]);
    st.reveal = None;
    st.expand_all = Some(false);
    list(&inv, &mut st);
    assert_eq!(st.result_tree.rows.len(), 3);
    st.expand_all = Some(true);
    list(&inv, &mut st);
    assert_eq!(order(&st).len(), 10);
}

#[test]
fn grouping_and_browsing_a_tag_keep_their_own_closed_tags() {
    let (mut inv, mut st) = grouped();
    toggle(&mut st, "a");
    toggle(&mut st, "a.b");
    // browsing: open by default, whatever the groups are
    st.search.clear();
    st.tag_view = Some(path("a"));
    assert!(!st.groupable() && !st.grouped());
    list(&inv, &mut st);
    assert_eq!(rows(&st)[..2], ["-b 3", " -deep 2"]);
    toggle(&mut st, "a.b");
    st.tag_view = None;
    st.search = "item".into();
    list(&inv, &mut st);
    assert_eq!(rows(&st)[..3], ["-a 5", " -b 3", "  +deep 2"]);
    // the groups open follow a rename, and a change of the tags shows
    inv.tags
        .apply(Change::Rename {
            tag: path("a"),
            to: path("n"),
        })
        .unwrap();
    st.rename_tag(&path("a"), &path("n"));
    assign(&mut inv, &[17], "z");
    list(&inv, &mut st);
    assert_eq!(rows(&st)[..3], ["-n 5", " -b 3", "  +deep 2"]);
    assert!(rows(&st).contains(&"+z 2".to_owned()));
}

#[test]
fn grouping_stays_on_for_its_tab_and_only_touches_results() {
    let (mut inv, mut st) = grouped();
    assert!(st.clustered() && !st.takes_drops());
    // a folder browsed is as if it were off
    st.search.clear();
    assert!(st.by_tag && !st.groupable() && !st.clustered() && st.clusters().is_none());
    assert!(st.takes_drops());
    // each tab has its own
    st.switch_filter_tab(2);
    assert!(!st.by_tag && !st.clustered());
    st.switch_filter_tab(0);
    st.search = "item".into();
    list(&inv, &mut st);
    assert!(st.grouped() && st.view.clusters.is_some(), "the next search is grouped");
    // nothing to group by: the folders again, then back with the tags
    st.leave_lost_tags(&inv.tags, false);
    assert!(!st.groupable() && !st.grouped());
    list(&inv, &mut st);
    assert!(st.view.clusters.is_none());
    st.leave_lost_tags(&Tags::memory(), true);
    assert!(!st.groupable());
    st.leave_lost_tags(&inv.tags, true);
    assert!(st.grouped());
    // a link is listed under the tags of its item
    let link = InvItem {
        id: id(30),
        parent: id(1),
        name: "item link".into(),
        asset_type: 24,
        asset_id: id(16),
        ..Default::default()
    };
    inv.add_items(vec![link]);
    list(&inv, &mut st);
    assert!(rows(&st).contains(&"+z 2".to_owned()));
}

#[test]
fn turning_the_groups_on_opens_the_one_of_the_selected_item() {
    let (inv, mut st) = grouped();
    st.flip_by_tag();
    list(&inv, &mut st);
    assert!(st.view.clusters.is_none());
    st.reveal = None;
    st.selection = [10, 13, 14].map(id).into();
    st.selected = Some(id(13));
    st.flip_by_tag();
    list(&inv, &mut st);
    assert_eq!(rows(&st)[..5], ["-a 5", " -b 3", "  -deep 2", "   11", "   13"]);
    assert_eq!(st.selection, HashSet::from([id(13)]), "the others are hidden");
    assert_eq!((st.listed_count(), order(&st).len()), (10, 4), "the closed tags count too");

    // a folder has no place there
    st.flip_by_tag();
    list(&inv, &mut st);
    st.reveal = None;
    st.selection = HashSet::from([id(2)]);
    st.selected = Some(id(2));
    st.flip_by_tag();
    assert!(st.selection.is_empty() && st.selected.is_none() && st.reveal.is_none());
}

/// The demo's inventory, all of it read, and an item of `gone.away` and
/// `demo` that is no longer in it.
fn with_a_lost_item() -> Inventory {
    let mut inv = inventory();
    for folder in inv.folders.values_mut() {
        folder.state = FetchState::Fetched;
    }
    inv.set_background_idle(true);
    for tag in ["gone.away", "demo"] {
        let items = vec![(
            id(7777),
            Snapshot {
                name: "Old lamp".into(),
                ..Default::default()
            },
        )];
        inv.tags.apply(Change::Assign { items, tag: path(tag) }).unwrap();
    }
    inv
}

#[test]
fn a_lost_item_gives_its_tags_to_the_selected_ones_in_one_step() {
    let mut inv = with_a_lost_item();
    let (mut editor, selection) = editor(&inv, &[8104, 8000]);
    assert!(matches!(&editor.lost, Found::Items(lost) if lost.len() == 1 && lost[0].tags == [path("demo"), path("gone.away")]));
    editor.perform(&mut inv, Ask::Adopt(id(7777)));
    editor.refresh(&inv, &selection);
    assert!(matches!(&editor.lost, Found::Items(lost) if lost.is_empty()));
    assert_eq!(tags_of(&inv, 8104), ["build.texture", "demo", "gone.away"]);
    editor.perform(&mut inv, Ask::Undo);
    assert_eq!(tags_of(&inv, 8104), ["build.texture"]);
    assert_eq!(tags_of(&inv, 7777), ["demo", "gone.away"]);
    // forgotten, and back
    editor.perform(&mut inv, Ask::Forget(vec![id(7777)]));
    assert!(tags_of(&inv, 7777).is_empty() && editor.error.is_none());
    editor.perform(&mut inv, Ask::Undo);
    assert_eq!(tags_of(&inv, 7777), ["demo", "gone.away"]);
}

#[test]
fn the_lost_items_stay_at_the_bottom_and_only_when_there_are_some() {
    let title = aurora_i18n::tr!("inventory-tags-lost", count = 1usize);
    let mut window = Window::new(inventory(), &[]);
    assert!(!window.shows(&title));
    let mut window = Window::new(with_a_lost_item(), &[]);
    // in sight without a scroll, above the note, and closed at first
    let private = aurora_i18n::tr!("inventory-tags-private-export");
    let place = window.at(&title);
    assert!(place.y > window.at("animation").y && place.y < window.at(private).y);
    assert!(!window.shows("Old lamp"));
    window.click(&title);
    window.frames(20);
    assert!(window.shows("Old lamp") && window.shows("animation"));
    // Forget all asks first
    let all = aurora_i18n::tr!("inventory-tags-lost-forget-all");
    window.click(all);
    window.frames(2);
    assert_eq!(tags_of(&window.inv, 7777).len(), 2);
    assert!(window.shows(&aurora_i18n::tr!("inventory-tags-lost-forget-all-confirm", count = 1usize)));
    // and stays there with the tags closed
    window.click(aurora_i18n::tr!("inventory-tags-all"));
    window.frames(20);
    assert!(!window.shows("animation") && window.shows("Old lamp"));
    window.click(all);
    assert!(tags_of(&window.inv, 7777).is_empty());
    assert!(!window.shows(&title));
    // the inventory still loading: they cannot be told yet
    let mut inv = with_a_lost_item();
    inv.set_background_idle(false);
    let mut window = Window::new(inv, &[]);
    assert!(!window.shows(&title));
}

/// Many of them scroll in their own few rows: the tags keep their place. In
/// the smallest window the header does, to close them, and "Forget all" with
/// its question.
#[test]
fn many_lost_items_leave_room_for_the_tags() {
    let title = aurora_i18n::tr!("inventory-tags-lost", count = 31usize);
    for small in [false, true] {
        let mut inv = with_a_lost_item();
        for n in 0..30 {
            let snapshot = Snapshot {
                name: format!("Lost {n:02}"),
                ..Default::default()
            };
            let items = vec![(id(7800 + n), snapshot)];
            inv.tags.apply(Change::Assign { items, tag: path("demo") }).unwrap();
        }
        let mut window = Window::new(inv, &[]);
        if small {
            let id = window_id(window.st.ui_id);
            widgets::size_floater(&window.frames.ctx, &id, Vec2::new(280.0, 300.0));
            window.frames(3);
        }
        window.click(&title);
        window.frames(20);
        let texts = window.frame(Vec::new());
        let shown = texts.iter().filter(|t| t.source.starts_with("Lost ")).count();
        assert!((2..=6).contains(&shown), "{shown}");
        assert!(small || texts.iter().any(|t| t.source == "animation"));
        let all = aurora_i18n::tr!("inventory-tags-lost-forget-all");
        window.click(all);
        window.frames(3);
        let sure = aurora_i18n::tr!("inventory-tags-lost-forget-all-confirm", count = 31usize);
        for text in [&title, &sure, all] {
            assert!(window.shows(text), "{text} ({small})");
        }
        // (in the window, not cut)
        window.click(&title);
        window.frames(20);
        assert!(!window.shows(all) && window.shows("animation"), "{small}");
    }
}

#[test]
fn a_lost_name_is_searched_in_the_list() {
    let inv = with_a_lost_item();
    let mut st = browsing(&inv, "object");
    let mut prefs = InventoryPreferences {
        search_field: view::SearchField::Creator,
        ..Default::default()
    };
    let mut actions = Vec::new();
    // a window without a list of its own: the main one does it
    find_from(&inv, &mut st, &mut prefs, "Old lamp".into(), &mut actions);
    assert!(matches!(actions.as_slice(), [InvAction::SearchName(name)] if name == "Old lamp"));
    assert!(st.search.is_empty());
    st.was_open = true;
    find_from(&inv, &mut st, &mut prefs, "Old lamp".into(), &mut actions);
    assert_eq!((st.search.as_str(), actions.len()), ("Old lamp", 1));
    assert!(st.tag_view.is_none() && prefs.search_field == view::SearchField::Name);
}

fn ticks(editor: &Editor, tags: &[&str]) -> Vec<Tick> {
    tags.iter().map(|tag| editor.summary.tick(&path(tag))).collect()
}

#[test]
fn a_tag_is_ticked_as_the_selected_items_have_it_or_one_under_it() {
    use Tick::{All, Covered, None, Some};
    let inv = inventory();
    // 8113 is a link to 8100
    let (one, _) = editor(&inv, &[8113, 8100]);
    let tags = ["demo", "object", "object.prim", "wishlist"];
    assert_eq!(ticks(&one, &tags), [All, Covered, All, None]);
    let (two, _) = editor(&inv, &[8100, 8102]);
    assert_eq!(ticks(&two, &tags), [All, Covered, Some, None]);
    assert_eq!(ticks(&two, &["build", "build.script", "build.texture"]), [Covered, Some, None]);
    // two levels up, and an item with two tags of the branch is one
    let (item, _) = editor(&inv, &[8112]);
    assert_eq!(
        ticks(&item, &["clothing", "clothing.accessory", "clothing.shirt"]),
        [Covered, Covered, None]
    );
    let (item, _) = editor(&inv, &[8109]);
    assert_eq!(item.summary.click(&path("object")), Click::Nothing);
    // an item that has the tag itself, whatever another has under it
    let mut inv = inv;
    assign(&mut inv, &[8102], "object");
    let (two, _) = editor(&inv, &[8100, 8102]);
    assert_eq!(ticks(&two, &["object"]), [Some]);
}

/// Clicks on the row of `build` from there: what each says it does, what the
/// items have then, and one step to undo each.
#[test]
fn a_click_gives_a_tag_only_where_nothing_covers_it() {
    let has = |inv: &Inventory| [8100, 8102, 8104].map(|item| tags_of(inv, item).contains(&"build"));
    let mut inv = inventory();
    let tag = path("build");
    // 8113 is a link to 8100, untagged under build; the two others have
    // build.script and build.texture
    let (mut mixed, selection) = editor(&inv, &[8113, 8102, 8104]);
    assert_eq!(mixed.summary.tick(&tag), Tick::Covered);
    assert_eq!(mixed.summary.click(&tag), Click::Give(1));
    let help = mixed.summary.click_help(Tick::Covered, &tag);
    let covered = aurora_i18n::tr!("inventory-tags-row-covered-more", tag = "build.script", count = 1usize);
    let click = aurora_i18n::tr!("inventory-tags-row-give-rest", count = 1usize);
    assert_eq!(help, format!("{covered}\n{click}"));
    mixed.perform(&mut inv, Ask::Tick(tag.clone()));
    mixed.refresh(&inv, &selection);
    assert_eq!(has(&inv), [true, false, false]);
    // no one is left without it: off the one that has it
    assert_eq!(mixed.summary.tick(&tag), Tick::Some);
    assert_eq!(mixed.summary.click(&tag), Click::Take(1));
    mixed.perform(&mut inv, Ask::Tick(tag.clone()));
    assert_eq!(has(&inv), [false; 3]);
    inv.tags.undo();
    assert_eq!(has(&inv), [true, false, false]);
    inv.tags.undo();
    assert_eq!(has(&inv), [false; 3]);
    // all covered: nothing, and no step
    let (mut all, selection) = editor(&inv, &[8102, 8104]);
    let revision = inv.tags.revision();
    assert_eq!((all.summary.tick(&tag), all.summary.click(&tag)), (Tick::Covered, Click::Nothing));
    let help = all.summary.click_help(Tick::Covered, &tag);
    assert!(help.ends_with(aurora_i18n::tr!("inventory-tags-row-nothing")), "{help}");
    all.perform(&mut inv, Ask::Tick(tag.clone()));
    assert_eq!(inv.tags.revision(), revision);
    // typed, it is given all the same
    all.perform(&mut inv, Ask::Give(tag.clone()));
    all.refresh(&inv, &selection);
    assert_eq!(has(&inv), [false, true, true]);
    assert_eq!((all.summary.tick(&tag), all.summary.click(&tag)), (Tick::All, Click::Take(2)));
    all.perform(&mut inv, Ask::Tick(tag.clone()));
    assert_eq!(has(&inv), [false; 3]);
    // one tag covers it
    let (one, _) = editor(&inv, &[8104]);
    let help = one.summary.click_help(Tick::Covered, &tag);
    assert!(
        help.starts_with(&aurora_i18n::tr!("inventory-tags-row-covered", tag = "build.texture")),
        "{help}"
    );
}

#[test]
fn a_click_on_a_tag_gives_it_to_the_selected_items_or_takes_it_off() {
    let mut window = Window::new(inventory(), &[8101, 8113]);
    // what is being typed stays
    window.focus_field();
    window.write("some");
    window.key(Key::Escape);
    // (none has it, then one of the two)
    window.click_row("build");
    window.click_row("animation");
    for item in [8100, 8101] {
        let tags = tags_of(&window.inv, item);
        assert!(tags.contains(&"build") && tags.contains(&"animation"), "{tags:?}");
    }
    assert!(tags_of(&window.inv, 8113).is_empty(), "its item has them, not the link");
    assert_eq!(window.editor().text, "some");
    window.click_row("build");
    assert!(!tags_of(&window.inv, 8100).contains(&"build") && !tags_of(&window.inv, 8101).contains(&"build"));
    // one step each
    window.inv.tags.undo();
    window.inv.tags.undo();
    assert_eq!(tags_of(&window.inv, 8100), ["build", "demo", "object.prim"]);
    assert_eq!(tags_of(&window.inv, 8101), ["animation", "build", "demo"]);
}

#[test]
fn a_click_on_a_tag_does_nothing_without_items_or_while_a_row_asks() {
    let mut window = Window::new(inventory(), &[]);
    let revision = window.inv.tags.revision();
    window.click_row("build");
    assert_eq!(window.inv.tags.revision(), revision);
    // (untagged: nothing covers the tag)
    let mut window = Window::new(inventory(), &[8107]);
    let ask = |window: &mut Window, rename: bool| {
        let editor = window.st.tag_editor.as_mut().unwrap();
        if rename {
            editor.rename = Some(Rename {
                from: path("animation"),
                text: "animation".into(),
                focus: true,
                error: None,
            });
        } else {
            editor.delete = Some(path("animation"));
        }
        window.frames(2);
    };
    // the click that gives up a rename is no other
    ask(&mut window, true);
    window.click_row("build");
    assert!(window.editor().rename.is_none());
    assert!(tags_of(&window.inv, 8107).is_empty());
    ask(&mut window, false);
    window.click_row("build");
    assert!(tags_of(&window.inv, 8107).is_empty());
    window.st.tag_editor.as_mut().unwrap().delete = None;
    window.click_row("build");
    assert_eq!(tags_of(&window.inv, 8107), ["build"]);
}

#[test]
fn the_tags_of_an_item_taken_back_are_restored_if_nothing_changed() {
    let mut inv = with_a_lost_item();
    let untagged = 8107;
    assert!(tags_of(&inv, untagged).is_empty());
    let before = inv.tags.revision();
    // tagged since; in no inventory; the lost one is there after all
    restore(&mut inv, id(8104), id(7777));
    restore(&mut inv, id(4242), id(7777));
    restore(&mut inv, id(untagged), id(8104));
    assert_eq!(inv.tags.revision(), before);
    restore(&mut inv, id(untagged), id(7777));
    assert_eq!(tags_of(&inv, untagged), ["demo", "gone.away"]);
    assert!(tags_of(&inv, 7777).is_empty());
    // a second click on another question about it
    restore(&mut inv, id(8105), id(7777));
    assert!(tags_of(&inv, 8105).is_empty());
    inv.tags.undo();
    assert!(tags_of(&inv, untagged).is_empty());
    assert_eq!(tags_of(&inv, 7777), ["demo", "gone.away"]);
}
