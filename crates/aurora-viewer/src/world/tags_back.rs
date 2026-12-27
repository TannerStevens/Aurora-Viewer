//! A no-copy item that is rezzed leaves the inventory, and comes back as
//! another one, without its tags. When an item arrives that may be one of
//! those that left (`inventory::tags::lost::taken_back`), a notification asks
//! whether to give it their tags. Aurora's own; nothing is sent.

use super::World;
use super::inventory::tags::TagPath;
use super::inventory::tags::lost::{taken_back, whole};
use super::notifications::{Data, Kind};
use aurora_net::inventory::{FolderContents, InvItem};
use uuid::Uuid;

/// The tags named by the question, the others being counted by "…".
const NAMED: usize = 8;

impl World {
    /// The items of folders read again, before they are applied. The first
    /// read of the inventory is no arrival: it is not whole then, nor while
    /// one of its folders is being read again.
    pub(super) fn offer_contents_tags_back(&mut self, contents: &[FolderContents]) {
        // (looked at once here, not for each of thousands of items)
        if !self.ask_tags_back || !whole(&self.inventory) {
            return;
        }
        for folder in contents {
            if !self.inventory.stale(folder) {
                self.offer_tags_back(&folder.items);
            }
        }
    }

    /// The items of a server update, before it is applied.
    pub(super) fn offer_tags_back(&mut self, items: &[InvItem]) {
        if !self.ask_tags_back {
            return;
        }
        let inv = &self.inventory;
        // the questions about items still there, or just asked
        let mut waiting: Vec<(Uuid, Uuid)> = self
            .notifications
            .list
            .iter()
            .filter_map(|n| match n.data {
                Data::TagsBack { item, lost } if inv.items.contains_key(&item) => Some((item, lost)),
                _ => None,
            })
            .collect();
        let mut asked = Vec::new();
        for item in items {
            if item.id.is_nil() || inv.items.contains_key(&item.id) || waiting.iter().any(|(of, _)| *of == item.id) {
                continue;
            }
            let claimed: Vec<Uuid> = waiting.iter().map(|(_, lost)| *lost).collect();
            if let Some(lost) = taken_back(inv, item, &claimed) {
                waiting.push((item.id, lost.id));
                asked.push((item, lost));
            }
        }
        if asked.is_empty() {
            return;
        }
        self.notifications.list.retain(|n| match n.data {
            Data::TagsBack { item, .. } => waiting.iter().any(|(of, _)| *of == item),
            _ => true,
        });
        for (item, lost) in asked {
            let mut tags = lost.tags.iter().take(NAMED).map(TagPath::as_str).collect::<Vec<_>>().join(", ");
            if lost.tags.len() > NAMED {
                tags.push_str(", …");
            }
            self.notifications.push(
                Kind::Inventory,
                aurora_i18n::tr!("inventory-tags-back-title"),
                aurora_i18n::tr!("inventory-tags-back-body", name = item.name.as_str(), tags = tags),
                Data::TagsBack {
                    item: item.id,
                    lost: lost.id,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::inventory::actions::{COPY, FULL};
    use crate::world::inventory::tags::{Change, Snapshot};
    use crate::world::notifications::Response;
    use aurora_net::NetEvent;

    const ME: Uuid = Uuid::from_u128(2);
    const LOST: Uuid = Uuid::from_u128(8199);

    /// The demo's inventory with its lost HUD.
    fn world() -> World {
        let mut w = World::new(std::sync::Arc::new(crate::world::AvatarLibrary::load()));
        w.agent_id = ME;
        w.inventory.root = Uuid::from_u128(1);
        w.inventory.owner = ME;
        let root = aurora_net::inventory::InvFolder {
            id: w.inventory.root,
            ..Default::default()
        };
        w.inventory.add_folders(vec![root], false);
        crate::world::inventory::demo::seed(&mut w.inventory, ME);
        crate::world::inventory::demo::seed_lost_tag(&mut w.inventory);
        w.ask_tags_back = true;
        w
    }

    fn hud(id: u128) -> InvItem {
        InvItem {
            id: Uuid::from_u128(id),
            parent: Uuid::from_u128(1),
            name: aurora_i18n::tr!("common-demo-hud").into(),
            asset_type: 6,
            inv_type: 6,
            owner: ME,
            creator: Uuid::from_u128(5),
            base_mask: FULL & !COPY,
            owner_mask: FULL & !COPY,
            ..Default::default()
        }
    }

    fn arrive(w: &mut World, items: Vec<InvItem>) {
        w.apply(NetEvent::InventoryUpdated {
            folders: Vec::new(),
            items,
            bulk: false,
        });
    }

    /// The root read, with `items` among what it holds.
    fn read(w: &mut World, version: i32, items: Vec<InvItem>) {
        let root = w.inventory.root;
        let mut all: Vec<InvItem> = w.inventory.items.values().filter(|item| item.parent == root).cloned().collect();
        all.extend(items);
        let children = &w.inventory.folders[&root].children;
        let folders = children.iter().map(|id| w.inventory.folders[id].info.clone()).collect();
        w.apply(NetEvent::InventoryContents(vec![FolderContents {
            folder_id: root,
            owner_id: ME,
            version,
            folders,
            items: all,
        }]));
    }

    fn asked(w: &World) -> Vec<(u128, u128)> {
        let pair = |n: &crate::world::notifications::Notification| match n.data {
            Data::TagsBack { item, lost } => Some((item.as_u128(), lost.as_u128())),
            _ => None,
        };
        w.notifications.list.iter().filter_map(pair).collect()
    }

    fn lose(w: &mut World, id: u128, tag: &str, snapshot: Snapshot) {
        let tag = TagPath::parse(tag).unwrap();
        let items = vec![(Uuid::from_u128(id), snapshot)];
        w.inventory.tags.apply(Change::Assign { items, tag }).unwrap();
    }

    fn same() -> Snapshot {
        Snapshot::of(&hud(0))
    }

    #[test]
    fn a_no_copy_item_like_a_lost_one_asks_once() {
        let mut w = world();
        arrive(&mut w, vec![hud(9000)]);
        assert_eq!(asked(&w), [(9000, LOST.as_u128())]);
        let n = &w.notifications.list[0];
        assert!(n.body.contains("favorite, hud.map") && n.interactive() && !n.close_declines());
        // known now: a change of it is no arrival
        w.notifications.list.clear();
        arrive(&mut w, vec![hud(9000)]);
        assert!(asked(&w).is_empty());
        // turned off
        w.ask_tags_back = false;
        arrive(&mut w, vec![hud(9001)]);
        assert!(asked(&w).is_empty());
    }

    #[test]
    fn what_is_not_the_lost_item_asks_nothing() {
        let trash = {
            let w = world();
            crate::world::inventory::actions::system(&w.inventory, 14).expect("the demo has a Trash")
        };
        let cases: [(&str, fn(&mut InvItem)); 5] = [
            ("copyable", |item| item.owner_mask = FULL),
            ("another name", |item| item.name = "Lamp".into()),
            ("another type", |item| item.inv_type = 10),
            ("a link", |item| item.asset_type = 24),
            ("no id", |item| item.id = Uuid::nil()),
        ];
        for (case, change) in cases {
            let mut w = world();
            let mut item = hud(9000);
            change(&mut item);
            arrive(&mut w, vec![item]);
            assert!(asked(&w).is_empty(), "{case}");
        }
        let mut w = world();
        arrive(
            &mut w,
            vec![InvItem {
                parent: trash,
                ..hud(9000)
            }],
        );
        assert!(asked(&w).is_empty(), "deleted in the world");
        // it comes back under its own id: its tags are still there
        arrive(&mut w, vec![InvItem { id: LOST, ..hud(0) }]);
        assert!(asked(&w).is_empty(), "a rez that failed");
        // some may not be loaded yet
        let mut w = world();
        w.inventory.set_background_idle(false);
        arrive(&mut w, vec![hud(9000)]);
        assert!(asked(&w).is_empty(), "loading");
    }

    #[test]
    fn an_item_of_a_folder_read_again_asks_like_an_update() {
        let next = |w: &World| w.inventory.folders[&w.inventory.root].info.version.max(0) + 1;
        let mut w = world();
        let version = next(&w);
        read(&mut w, version, vec![hud(9000)]);
        assert_eq!(asked(&w), [(9000, LOST.as_u128())]);
        // known now
        w.notifications.list.clear();
        read(&mut w, version + 1, Vec::new());
        assert!(asked(&w).is_empty());
        // older than what is there: not applied, so nothing arrives
        read(&mut w, version - 1, vec![hud(9001)]);
        assert!(asked(&w).is_empty() && !w.inventory.items.contains_key(&Uuid::from_u128(9001)));
        // turned off
        let mut w = world();
        w.ask_tags_back = false;
        let version = next(&w);
        read(&mut w, version, vec![hud(9000)]);
        assert!(asked(&w).is_empty());
    }

    #[test]
    fn the_first_read_of_the_inventory_asks_nothing() {
        use crate::world::inventory::FetchState;
        // the walk goes on; or it is over, and one folder is being read
        for idle in [false, true] {
            let mut w = world();
            w.inventory.set_background_idle(idle);
            let root = w.inventory.root;
            for (id, folder) in &mut w.inventory.folders {
                if !idle || *id == root {
                    folder.state = FetchState::Fetching;
                }
            }
            read(&mut w, 1, vec![hud(9000)]);
            assert!(w.inventory.items.contains_key(&Uuid::from_u128(9000)));
            assert!(asked(&w).is_empty(), "{idle}");
        }
    }

    /// The rights are the agent's own (`actions::held`): the item of a group
    /// or of someone else gives it only what everyone has.
    #[test]
    fn the_right_to_copy_is_the_agents() {
        let cases: [(&str, bool, fn(&mut InvItem)); 6] = [
            ("mine, full", false, |item| item.owner_mask = FULL),
            ("mine, no transfer", false, |item| item.owner_mask = FULL & !0x2000),
            ("mine, no modify", false, |item| item.owner_mask = FULL & !0x4000),
            ("a group's", true, |item| (item.group_owned, item.owner_mask) = (true, FULL)),
            ("someone else's", true, |item| {
                (item.owner, item.owner_mask) = (Uuid::from_u128(77), FULL)
            }),
            ("everyone may copy a library's", false, |item| {
                (item.owner, item.everyone_mask) = (Uuid::from_u128(77), COPY)
            }),
        ];
        for (case, asks, change) in cases {
            let mut w = world();
            let mut item = hud(9000);
            change(&mut item);
            arrive(&mut w, vec![item]);
            assert_eq!(!asked(&w).is_empty(), asks, "{case}");
        }
    }

    #[test]
    fn a_creator_counts_when_it_is_known() {
        for (creator, asks) in [(5, true), (6, false)] {
            let mut w = world();
            let mut other = hud(9000);
            other.name = "Lamp".into();
            other.creator = Uuid::from_u128(creator);
            let lamp = Snapshot {
                name: "Lamp".into(),
                ..same()
            };
            lose(&mut w, 8200, "demo", lamp);
            arrive(&mut w, vec![other]);
            assert_eq!(!asked(&w).is_empty(), asks, "{creator}");
        }
    }

    #[test]
    fn several_that_match_ask_only_with_the_same_tags() {
        let mut w = world();
        for tag in ["favorite", "hud.map"] {
            lose(&mut w, 8198, tag, same());
        }
        // two arrive: each has its own
        arrive(&mut w, vec![hud(9000), hud(9001), hud(9002)]);
        assert_eq!(asked(&w), [(9000, 8198), (9001, 8199)]);
        // rezzed again meanwhile: that question is moot
        w.inventory.consume_item(Uuid::from_u128(9000));
        arrive(&mut w, vec![hud(9003)]);
        assert_eq!(asked(&w), [(9001, 8199), (9003, 8198)]);

        let mut w = world();
        lose(&mut w, 8198, "favorite", same());
        arrive(&mut w, vec![hud(9000)]);
        assert!(asked(&w).is_empty(), "which one is it?");
    }

    /// The tags are the user's: the file of the bell's history has none.
    #[test]
    fn the_question_leaves_no_history() {
        for answer in [Some(Response::Accept), Some(Response::Decline), Some(Response::Dismiss), None] {
            let mut w = world();
            arrive(&mut w, vec![hud(9000)]);
            assert!(w.notifications.take_departures().is_empty());
            let id = w.notifications.list[0].id;
            match answer {
                Some(answer) => assert!(w.respond_notification(id, answer).0.is_empty(), "nothing is sent"),
                None => w.notifications.list.clear(),
            }
            assert!(w.notifications.list.is_empty() && w.notifications.take_departures().is_empty());
        }
    }
}
