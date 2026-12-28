// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer sources (indra/):
//   [Second Life viewer] newview/llagentbenefits.cpp,
//   newview/llagentbenefits.h, newview/llinventorybridge.cpp
//     Copyright (C) 2019-2026, Linden Research, Inc.
//     originally LGPL 2.1 only
// Translated to Rust and modified by the Aurora Viewer contributors from
// October 2026 on (dates in the Git history). LGPL 2.1 code is distributed
// here under GPL-3.0-or-later.
// See NOTICE.md.

//! What must be known before the outfit is changed: whether an item can be
//! worn, what a planned change takes off or moves, how many objects the
//! account may wear, and where on the avatar. Nothing here changes anything:
//! `appearance` plans the change, `App` sends it.

use super::World;
use super::appearance::{coalesced, cof, folder_links};
use super::inventory::{Inventory, actions};
use aurora_net::AttachRequest;
use aurora_net::outfits::OutfitMutation;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// The attachment limit when the account benefits do not give one.
const DEFAULT_ATTACHMENT_LIMIT: usize = 38;

/// Why an item of the inventory cannot be put on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotWearable {
    /// Not in the inventory, or not loaded.
    Unknown,
    Library,
    Trash,
    /// Neither clothing, nor a body part, nor an object.
    Kind,
    Worn,
}

/// Whether `id`, an item and not a link to one, can be worn: what the
/// inventory window asks before it offers Wear, Add and Attach To
/// (LLWearableBridge and LLObjectBridge::buildContextMenu,
/// indra/newview/llinventorybridge.cpp, originally LGPL 2.1).
pub fn wearable(inv: &Inventory, id: Uuid, worn: &HashSet<Uuid>) -> Result<(), NotWearable> {
    let item = inv.items.get(&id).ok_or(NotWearable::Unknown)?;
    if actions::library(inv, id) {
        Err(NotWearable::Library)
    } else if actions::in_type(inv, id, 14) {
        Err(NotWearable::Trash)
    } else if !matches!(item.asset_type, 5 | 6 | 13) {
        Err(NotWearable::Kind)
    } else if worn.contains(&id) {
        Err(NotWearable::Worn)
    } else {
        Ok(())
    }
}

/// The point an object goes to when none is chosen: the last one it was worn
/// on, which its flags keep. None: it was never worn.
pub fn saved_point(inv: &Inventory, id: Uuid) -> Option<u8> {
    let item = inv.items.get(&id).filter(|it| it.asset_type == 6)?;
    Some((item.flags & 0xff) as u8).filter(|point| *point != 0)
}

/// What an outfit change does to what is worn, whoever asked for it and
/// whatever they named. Each list is sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Difference {
    pub goes_on: Vec<Uuid>,
    pub comes_off: Vec<Uuid>,
    /// A worn object, the point it leaves, the one it goes to.
    pub moves: Vec<(Uuid, u8, u8)>,
}

/// Compares a change planned by `appearance::plan`, before its objects are
/// deferred, with the Current Outfit and the objects `worn` (their points).
/// `requests`: what `appearance::attachments_for_action` asks for.
pub fn difference(inv: &Inventory, change: &OutfitMutation, requests: &[AttachRequest], worn: &HashMap<Uuid, u8>) -> Difference {
    let links = change.cof.as_ref().map_or(&change.links, |(_, links)| links);
    let counts = |id: &Uuid| inv.items.get(id).is_some_and(|it| matches!(it.asset_type, 5 | 6 | 13));
    let next: HashSet<Uuid> = links.iter().filter(|l| !l.folder).map(|l| l.target).filter(counts).collect();
    let linked = cof(inv).map(|cof| folder_links(inv, cof)).unwrap_or_default();
    // a link to several objects in one was never worn: the plan drops it
    let real = |id: &Uuid| worn.contains_key(id) || counts(id) && !inv.items.get(id).is_some_and(coalesced);
    let now: HashSet<Uuid> = linked
        .iter()
        .filter(|l| !l.folder)
        .map(|l| l.target)
        .chain(worn.keys().copied())
        .filter(real)
        .collect();
    let mut moves: Vec<(Uuid, u8, u8)> = requests
        .iter()
        .filter_map(|request| {
            let from = *worn.get(&request.item_id)?;
            let to = match request.point {
                // added where it is, it stays; replacing, it goes back to
                // the point its item remembers
                0 if request.add => from,
                0 => saved_point(inv, request.item_id).unwrap_or(from),
                point => point,
            };
            (to != from).then_some((request.item_id, from, to))
        })
        .collect();
    let sorted = |ids: std::collections::hash_set::Difference<'_, Uuid, _>| {
        let mut ids: Vec<Uuid> = ids.copied().collect();
        ids.sort_unstable();
        ids
    };
    moves.sort_unstable();
    Difference {
        goes_on: sorted(next.difference(&now)),
        comes_off: sorted(now.difference(&next)),
        moves,
    }
}

/// One place of the avatar, or of its screen, that holds objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachSpot<'a> {
    pub id: u8,
    /// Its English name, as avatar_lad.xml has it.
    pub name: &'a str,
    pub hud: bool,
}

impl World {
    /// LLAgentBenefits::getAttachmentLimit (indra/newview/llagentbenefits.cpp,
    /// originally LGPL 2.1), from the login's account benefits.
    pub fn attachment_limit(&self) -> usize {
        self.login
            .as_ref()
            .map(|l| l.raw["account_level_benefits"]["attachment_limit"].as_i32())
            .filter(|n| *n > 0)
            .map_or(DEFAULT_ATTACHMENT_LIMIT, |n| n as usize)
    }

    /// Every place an object can be worn, by its id.
    pub fn attach_spots(&self) -> Vec<AttachSpot<'_>> {
        let lib = &self.avatar_lib;
        let mut spots: Vec<AttachSpot<'_>> = lib
            .attach_points
            .iter()
            .map(|(id, point)| AttachSpot {
                id: *id,
                name: lib.attach_names.get(id).map(String::as_str).unwrap_or_default(),
                hud: point.hud,
            })
            .collect();
        spots.sort_by_key(|spot| spot.id);
        spots
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::appearance::{Action, WearRequest, attachments_for_action, plan, seed_demo};
    use crate::world::inventory::{FetchState, Folder};
    use aurora_net::inventory::{InvFolder, InvItem};

    const ME: Uuid = Uuid::from_u128(0xA);
    const ROOT: Uuid = Uuid::from_u128(1);
    // the outfit of `appearance::seed_demo`
    const SHAPE: Uuid = Uuid::from_u128(710);
    const JACKET: Uuid = Uuid::from_u128(715);
    /// Saved on the skull (2).
    const HAIR: Uuid = Uuid::from_u128(717);
    /// On the left foot (7).
    const BOOTS: Uuid = Uuid::from_u128(720);
    const SPARE_SHIRT: Uuid = Uuid::from_u128(722);
    const SPARE_OBJECT: Uuid = Uuid::from_u128(723);

    fn inventory() -> Inventory {
        let mut inv = Inventory {
            owner: ME,
            root: ROOT,
            ..Inventory::default()
        };
        seed_demo(&mut inv, ME);
        inv
    }

    fn copy(inv: &mut Inventory, of: Uuid, n: u128, change: impl FnOnce(&mut InvItem)) -> Uuid {
        let mut item = inv.items[&of].clone();
        item.id = Uuid::from_u128(n);
        change(&mut item);
        let id = item.id;
        inv.add_items(vec![item]);
        id
    }

    /// The demo's five objects, where their items say.
    fn worn(inv: &Inventory) -> HashMap<Uuid, u8> {
        (717..722)
            .map(Uuid::from_u128)
            .map(|id| (id, saved_point(inv, id).expect("a point")))
            .collect()
    }

    fn changed(inv: &Inventory, action: Action) -> Difference {
        let worn = worn(inv);
        let requests = attachments_for_action(inv, ME, &action);
        let (change, _) = plan(inv, action, &worn).expect("a plan");
        difference(inv, &change, &requests, &worn)
    }

    fn wear(items: &[Uuid], replace: bool, point: u8) -> Action {
        Action::WearItems {
            items: items.to_vec(),
            replace,
            point,
        }
    }

    #[test]
    fn what_can_be_worn() {
        let mut inv = inventory();
        let library = Uuid::from_u128(50);
        let folder = Folder {
            info: InvFolder {
                id: library,
                ..InvFolder::default()
            },
            children: Vec::new(),
            items: Vec::new(),
            state: FetchState::Fetched,
            library: true,
        };
        inv.folders.insert(library, folder);
        let trash = inv.system_folder(14).expect("a Trash");
        let theirs = copy(&mut inv, HAIR, 60, |it| it.parent = library);
        let thrown = copy(&mut inv, HAIR, 61, |it| it.parent = trash);
        let gesture = copy(&mut inv, HAIR, 62, |it| it.asset_type = 21);
        let link = copy(&mut inv, HAIR, 63, |it| it.asset_type = 24);
        let worn = HashSet::from([HAIR]);
        for (id, expected) in [
            (SPARE_SHIRT, Ok(())),
            (SPARE_OBJECT, Ok(())),
            (SHAPE, Ok(())),
            (HAIR, Err(NotWearable::Worn)),
            (theirs, Err(NotWearable::Library)),
            (thrown, Err(NotWearable::Trash)),
            (gesture, Err(NotWearable::Kind)),
            (link, Err(NotWearable::Kind)),
            (Uuid::from_u128(99), Err(NotWearable::Unknown)),
        ] {
            assert_eq!(wearable(&inv, id, &worn), expected, "{id}");
        }
    }

    #[test]
    fn adding_takes_nothing_off() {
        let inv = inventory();
        let change = changed(&inv, wear(&[SPARE_SHIRT, SPARE_OBJECT], false, 0));
        assert_eq!(change.goes_on, [SPARE_SHIRT, SPARE_OBJECT]);
        assert!(change.comes_off.is_empty() && change.moves.is_empty());
    }

    #[test]
    fn a_body_part_replaces_its_kind_even_when_added() {
        let mut inv = inventory();
        let other = copy(&mut inv, SHAPE, 60, |_| {});
        let change = changed(&inv, wear(&[other], false, 0));
        assert_eq!((change.goes_on, change.comes_off), (vec![other], vec![SHAPE]));
    }

    #[test]
    fn replacing_takes_off_the_top_layer_and_what_the_point_holds() {
        let mut inv = inventory();
        let jacket = copy(&mut inv, JACKET, 60, |_| {});
        let hair = copy(&mut inv, HAIR, 61, |_| {});
        let change = changed(&inv, wear(&[jacket, hair], true, 0));
        assert_eq!(change.goes_on, [jacket, hair]);
        assert_eq!(change.comes_off, [JACKET, HAIR]);
    }

    #[test]
    fn a_worn_object_given_a_point_moves() {
        let inv = inventory();
        let change = changed(&inv, wear(&[HAIR], false, 7));
        assert_eq!(change.moves, [(HAIR, 2, 7)]);
        assert!(change.goes_on.is_empty() && change.comes_off.is_empty());
        assert_eq!(changed(&inv, wear(&[HAIR], false, 2)), Difference::default(), "it is there");
        assert_eq!(changed(&inv, wear(&[HAIR], false, 0)), Difference::default(), "no point: it stays");
        // and replacing, what is there comes off
        let change = changed(&inv, wear(&[HAIR], true, 7));
        assert_eq!((change.moves, change.comes_off), (vec![(HAIR, 2, 7)], vec![BOOTS]));
    }

    #[test]
    fn an_object_that_just_arrived_counts_as_worn() {
        let inv = inventory();
        let mut worn = worn(&inv);
        worn.insert(SPARE_OBJECT, 5);
        let action = Action::RemoveItems(vec![SPARE_OBJECT]);
        let (change, _) = plan(&inv, action, &worn).expect("a plan");
        assert_eq!(difference(&inv, &change, &[], &worn).comes_off, [SPARE_OBJECT]);
    }

    #[test]
    fn putting_back_gives_each_thing_its_place() {
        let mut inv = inventory();
        let under = copy(&mut inv, JACKET, 60, |_| {});
        let over = copy(&mut inv, JACKET, 61, |_| {});
        for id in [under, over] {
            let (change, _) = plan(&inv, wear(&[id], false, 0), &worn(&inv)).expect("a plan");
            assert!(crate::world::appearance::demo_mutate(&mut inv, ME, &change).is_ok());
        }
        // JACKET, under, over; the middle one goes, and comes back
        let (change, _) = plan(&inv, Action::RemoveItems(vec![under]), &worn(&inv)).expect("a plan");
        assert!(crate::world::appearance::demo_mutate(&mut inv, ME, &change).is_ok());
        let back = Action::PutBack {
            remove: vec![HAIR],
            wear: vec![WearRequest {
                item: under,
                replace: false,
                point: 0,
            }],
            layers: vec![(under, 1)],
        };
        let (change, _) = plan(&inv, back, &worn(&inv)).expect("a plan");
        let mut layers: Vec<_> = change
            .links
            .iter()
            .filter(|l| [JACKET, under, over].contains(&l.target))
            .map(|l| (l.desc.clone(), l.target))
            .collect();
        layers.sort();
        let order: Vec<Uuid> = layers.into_iter().map(|(_, id)| id).collect();
        assert_eq!(order, [JACKET, under, over]);
        assert!(change.links.iter().all(|l| l.target != HAIR));
    }

    fn login(attachment_limit: i32) -> aurora_net::LoginResponse {
        use aurora_llsd::llsd_map;
        aurora_net::LoginResponse {
            agent_id: ME,
            session_id: Uuid::nil(),
            secure_session_id: Uuid::nil(),
            first_name: String::new(),
            last_name: String::new(),
            sim_ip: std::net::Ipv4Addr::LOCALHOST,
            sim_port: 0,
            circuit_code: 0,
            region_x: 0,
            region_y: 0,
            region_size_x: 256,
            region_size_y: 256,
            seed_capability: String::new(),
            look_at: glam::Vec3::X,
            message: String::new(),
            agent_appearance_service: String::new(),
            inventory_root: Uuid::nil(),
            mfa_hash: None,
            raw: llsd_map! { "account_level_benefits" => llsd_map! { "attachment_limit" => attachment_limit } },
        }
    }

    #[test]
    fn the_limit_is_the_accounts() {
        let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
        assert_eq!(world.attachment_limit(), DEFAULT_ATTACHMENT_LIMIT);
        let spots = world.attach_spots();
        assert_eq!(spots.len(), world.avatar_lib.attach_points.len());
        let spot = |id| spots.iter().find(|spot| spot.id == id).copied();
        assert_eq!(spot(2).map(|s| (s.name, s.hud)), Some(("Skull", false)));
        assert!(spot(35).is_some_and(|s| s.hud));
        assert!(spots.is_sorted_by_key(|spot| spot.id));
        for (given, limit) in [(60, 60), (0, DEFAULT_ATTACHMENT_LIMIT)] {
            world.login = Some(std::sync::Arc::new(login(given)));
            assert_eq!(world.attachment_limit(), limit);
        }
    }
}
