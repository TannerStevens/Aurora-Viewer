//! A tag browsed, in real frames: its clusters, the rows of an item under
//! several tags, and what they answer to.

use super::*;
use crate::world::inventory::tags::{Change, TagPath, snapshot};

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn path(tag: &str) -> TagPath {
    TagPath::parse(tag).unwrap()
}

/// The inventory `width` wide on the demo's tag `object`: 8109 is under
/// `object.no-copy`, then again under `object.prim`.
fn browsing(width: f32) -> Harness {
    let mut h = Harness::new(width);
    crate::world::inventory::demo::seed_tags(&mut h.inv);
    h.frames(2);
    tags::browse(&h.inv, &mut h.st, &h.prefs, &path("object"));
    h.frames(4);
    h
}

fn cluster(h: &Harness, tag: &str) -> Rect {
    let key = egui::Id::unique(("inventory_tag_cluster", tag.to_owned()));
    h.ctx.data(|data| data.get_temp(key)).unwrap_or_else(|| panic!("{tag} is drawn"))
}

/// Where the second row of `item` is drawn.
fn proxy(h: &Harness, item: u128) -> Rect {
    let tree = &h.st.result_tree;
    let at = |row: usize| tree.rows[row].id;
    let entry = tree.row_of(id(item)).expect("listed");
    let second = (entry + 1..tree.rows.len()).find(|row| at(*row) == id(item)).expect("a second row");
    let first = h.row(item);
    // the rows are one height apart, whatever they are
    let header = cluster(h, "object.no-copy");
    let pitch = first.top() - header.top();
    first.translate(egui::vec2(0.0, pitch * (second - entry) as f32))
}

/// Over a row's name, which carries it and is clicked at every width.
fn name(row: Rect) -> egui::Pos2 {
    egui::pos2(row.left() + 40.0, row.center().y)
}

#[test]
fn a_cluster_opens_and_closes_by_its_header() {
    for width in [420.0, 800.0, WIDE_SIZE] {
        let mut h = browsing(width);
        let rows = h.st.result_tree.rows.len();
        let entry = h.row(8109);
        let second = proxy(&h, 8109);
        assert!(second.top() > entry.bottom());
        let header = cluster(&h, "object.no-copy");
        h.click(header.center(), Default::default());
        assert_eq!(h.st.result_tree.rows.len(), rows - 1, "at {width} px");
        assert_eq!(
            h.st.result_tree.row_of(id(8109)).map(|row| h.st.result_tree.rows[row].depth),
            Some(1)
        );
        assert!(
            h.row(8109).top() > cluster(&h, "object.prim").top(),
            "its place is under its other tag"
        );
        let header = cluster(&h, "object.no-copy");
        h.click(header.center(), Default::default());
        assert_eq!(h.st.result_tree.rows.len(), rows);
    }
}

#[test]
fn a_second_row_of_an_item_acts_on_the_item() {
    for width in [420.0, WIDE_SIZE] {
        let mut h = browsing(width);
        let second = name(proxy(&h, 8109));
        h.click(second, Default::default());
        assert_eq!((h.st.selected, h.st.selection.len()), (Some(id(8109)), 1), "at {width} px");
        // Shift does as Ctrl: no range from a row with no place in the order
        let other = name(h.row(8110));
        h.click(other, Default::default());
        h.click(second, egui::Modifiers::SHIFT);
        assert_eq!(h.st.selection, HashSet::from([id(8109), id(8110)]));
        h.click(second, egui::Modifiers::SHIFT);
        assert_eq!(h.st.selection, HashSet::from([id(8110)]));
        // it is carried like the first
        h.click(second, Default::default());
        assert!(press_and_move(&mut h, second, second - egui::vec2(0.0, 30.0)));
    }
}

/// Renaming from a second row, or with F2, happens in the item's first row,
/// brought in sight.
#[test]
fn a_rename_from_a_second_row_is_in_the_first_one() {
    let mut h = browsing(WIDE_SIZE);
    // enough items between the two for the first to leave the view
    let mut items = Vec::new();
    for n in 0..60u128 {
        let mut item = h.inv.items[&id(8109)].clone();
        item.id = id(9_000 + n);
        item.name = format!("Between {n:02}");
        items.push(item);
    }
    h.inv.add_items(items);
    let items = (0..60).filter_map(|n| snapshot(&h.inv, id(9_000 + n))).collect();
    h.inv
        .tags
        .apply(Change::Assign {
            items,
            tag: path("object.no-transfer"),
        })
        .unwrap();
    h.frames(3);
    let pitch = h.row(8109).top() - cluster(&h, "object.no-copy").top();
    h.run(vec![
        egui::Event::PointerMoved(h.row(8109).center()),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -pitch * 30.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Default::default(),
        },
    ]);
    h.frames(60);
    assert!(!h.st.visible.contains(&id(8109)), "its first row is out of sight");
    // as a click on the second row, then F2
    h.st.selected = Some(id(8109));
    h.st.selection = [id(8109)].into();
    clipboard::return_focus(&h.ctx, &mut h.st);
    h.frames(4);
    h.run(vec![egui::Event::Key {
        key: egui::Key::F2,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }]);
    // (the scroll to it is animated)
    h.frames(60);
    assert_eq!(h.st.rename.as_ref().map(|edit| edit.id), Some(id(8109)));
    let (offset, _) = h.st.list_viewport.unwrap();
    assert!(offset < pitch * 3.0, "brought in sight: {offset}");
}

fn press(h: &mut Harness, key: egui::Key, modifiers: egui::Modifiers) {
    h.modifiers = modifiers;
    h.run(vec![egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }]);
    h.modifiers = Default::default();
    h.frames(2);
}

#[test]
fn the_keys_follow_the_items_and_stay_in_their_cluster_with_shift() {
    let mut h = browsing(WIDE_SIZE);
    let first = name(h.row(8109));
    h.click(first, Default::default());
    press(&mut h, egui::Key::ArrowDown, egui::Modifiers::SHIFT);
    assert_eq!(h.st.selection, HashSet::from([id(8109)]), "alone in its cluster");
    press(&mut h, egui::Key::ArrowDown, Default::default());
    assert_eq!(h.st.selected, Some(id(8110)), "over the next header");
    press(&mut h, egui::Key::ArrowDown, Default::default());
    let prim = h.st.selected.expect("an item of object.prim");
    press(&mut h, egui::Key::ArrowDown, egui::Modifiers::SHIFT);
    assert_eq!(h.st.selection.len(), 2, "a cluster-mate, from another folder or not");
    assert!(h.st.selection.contains(&prim));
    press(&mut h, egui::Key::PageUp, Default::default());
    assert_eq!(h.st.selected, Some(id(8109)));
    press(&mut h, egui::Key::ArrowRight, Default::default());
    assert_eq!(h.st.selected, Some(id(8109)));
    press(&mut h, egui::Key::ArrowLeft, Default::default());
    assert_eq!(h.st.selected, Some(id(8109)), "listed under object.prim still");
    assert!(h.row(8109).top() > cluster(&h, "object.prim").top());
}

/// No row of a tag browsed, nor the space under them, stands for a folder.
#[test]
fn a_tag_browsed_takes_no_drop() {
    for width in [420.0, 800.0, WIDE_SIZE] {
        let mut h = browsing(width);
        // an item of another folder, so that a drop here would move something
        let mut item = h.inv.items[&id(8109)].clone();
        item.id = id(9_000);
        item.name = "Elsewhere".into();
        item.parent = id(8001);
        h.inv.add_items(vec![item]);
        let items = snapshot(&h.inv, id(9_000)).into_iter().collect();
        h.inv
            .tags
            .apply(Change::Assign {
                items,
                tag: path("object"),
            })
            .unwrap();
        h.frames(3);
        let from = name(h.row(9_000));
        let onto = name(h.row(8109));
        assert!(press_and_move(&mut h, from, onto), "carried at {width} px");
        let below = egui::pos2(from.x, from.y + 60.0);
        assert!(press_and_move(&mut h, from, below));
        assert!(!dropped(&h), "nothing moves at {width} px");
        // the same drop in a plain search does
        h.st.tag_view = None;
        h.st.search = "e".into();
        h.frames(4);
        assert!(h.st.takes_drops());
    }
}

fn side_tag(h: &Harness, tag: &str) -> Option<Rect> {
    h.ctx
        .data(|data| data.get_temp(egui::Id::unique(("aurora_side_tag", tag.to_owned()))))
}

fn tags_of(h: &Harness, item: u128) -> Vec<&str> {
    let tags = &h.inv.tags;
    tags.of(id(item)).iter().map(|tag| tags.path(*tag).as_str()).collect()
}

#[test]
fn the_column_lists_the_tags_and_browses_one() {
    for width in [800.0, WIDE_SIZE] {
        let mut h = Harness::new(width);
        h.frames(2);
        assert!(side_tag(&h, "object").is_none(), "no tag, no section");
        crate::world::inventory::demo::seed_tags(&mut h.inv);
        h.frames(3);
        assert!(side_tag(&h, "object.prim").is_none(), "closed at first");
        let row = side_tag(&h, "object").expect("the tag's row");
        h.click(egui::pos2(row.left() + 10.0, row.center().y), Default::default());
        assert!(h.st.tag_view.is_none(), "the caret only opens it");
        let row = side_tag(&h, "object.prim").expect("opened");
        h.click(row.center(), Default::default());
        assert_eq!(h.st.tag_view, Some(path("object.prim")), "at {width} px");
        assert_eq!(h.st.result_tree.order.len(), 3);
        // the open tag follows a rename
        let (tag, to) = (path("object"), path("thing"));
        h.st.rename_tag(&tag, &to);
        h.inv.tags.apply(Change::Rename { tag, to }).unwrap();
        h.frames(2);
        assert!(side_tag(&h, "thing.prim").is_some());
    }
    // turned off, or in a folder's own window
    let mut h = Harness::new(WIDE_SIZE);
    crate::world::inventory::demo::seed_tags(&mut h.inv);
    h.prefs.tags_enabled = false;
    h.frames(3);
    assert!(side_tag(&h, "object").is_none());
}

#[test]
fn items_dropped_on_a_tag_of_the_column_take_it() {
    let mut h = explorer();
    crate::world::inventory::demo::seed_tags(&mut h.inv);
    h.frames(3);
    let wishlist = side_tag(&h, "wishlist").expect("the tag's row").center();
    // a selection, its folder left out
    let from = name(h.row(8103));
    h.click(from, Default::default());
    for other in [8104, 8001] {
        let at = name(h.row(other));
        h.click(at, egui::Modifiers::COMMAND);
    }
    assert_eq!(h.st.selection.len(), 3);
    assert!(press_and_move(&mut h, from, wishlist));
    assert!(tags_of(&h, 8103).contains(&"wishlist"));
    assert!(tags_of(&h, 8104).contains(&"wishlist"));
    assert!(tags_of(&h, 8001).is_empty());
    assert!(!dropped(&h) && h.st.tag_view.is_none(), "neither moved nor browsed");
    assert!(h.st.message.is_empty());

    // a folder alone is refused, and says so
    let revision = h.inv.tags.revision();
    let folder = name(h.row(8001));
    h.click(blank(h.row(8103)), Default::default());
    assert!(press_and_move(&mut h, folder, wishlist));
    assert_eq!(h.inv.tags.revision(), revision);
    assert_eq!(h.st.message, aurora_i18n::tr!("inventory-tags-drop-none"));
}

/// Back and Forward, by their buttons, through a tag browsed in the column.
#[test]
fn back_and_forward_go_through_the_tags_browsed() {
    for width in [800.0, WIDE_SIZE] {
        let mut h = explorer();
        h.width = width;
        crate::world::inventory::demo::seed_tags(&mut h.inv);
        h.frames(3);
        let folder = h.st.browse;
        let button = |h: &Harness, icon: &'static str| -> egui::Pos2 {
            let key = egui::Id::unique(("inventory_tool_button", icon));
            h.ctx.data(|data| data.get_temp::<Rect>(key)).expect("drawn").center()
        };
        for tag in ["object", "wishlist"] {
            let row = side_tag(&h, tag).expect("the tag's row");
            h.click(row.center(), Default::default());
            h.frames(2);
        }
        for (icon, tag) in [
            ("arrow-left", Some("object")),
            ("arrow-left", None),
            ("arrow-right", Some("object")),
            ("arrow-right", Some("wishlist")),
        ] {
            let at = button(&h, icon);
            h.click(at, Default::default());
            h.frames(2);
            assert_eq!(h.st.tag_view, tag.map(path), "{icon} at {width} px");
            match tag {
                Some(_) => assert!(h.st.view.clusters.is_some()),
                None => assert_eq!(h.st.browse, folder),
            }
        }
    }
}

/// The results of a search under their tags, at every width, and nothing of
/// it in a folder.
#[test]
fn results_grouped_by_tag_open_by_their_headers() {
    for width in [420.0, 800.0, WIDE_SIZE] {
        let mut h = Harness::new(width);
        crate::world::inventory::demo::seed_tags(&mut h.inv);
        h.frames(2);
        h.st.show_original(&h.inv, id(8100));
        h.frames(4);
        h.st.by_tag = true;
        h.frames(3);
        assert!(h.st.view.clusters.is_none(), "a folder at {width} px is as before");
        h.row(8100);
        h.st.selection.clear();
        h.st.selected = None;
        h.st.search = "demo".into();
        h.frames(4);
        assert!(h.st.result_tree.order.is_empty(), "closed at first");
        let header = cluster(&h, "demo");
        h.click(header.center(), Default::default());
        assert!(h.st.result_tree.row_of(id(8100)).is_some());
        let at = name(h.row(8100));
        h.click(at, Default::default());
        assert_eq!(h.st.selected, Some(id(8100)));
        // the untagged last
        cluster(&h, "");
        h.st.search.clear();
        h.frames(3);
        assert!(h.st.by_tag && !h.st.clustered());
        h.row(8100);
    }
}
