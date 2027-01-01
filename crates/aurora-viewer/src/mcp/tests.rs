use super::*;
use crate::world::inventory::FetchState;
use crate::world::inventory::Folder;
use crate::world::inventory::actions::{COPY, FULL, MODIFY, TRANSFER};
use aurora_mcp::Reply;
use aurora_mcp::spec::Flag;
use aurora_net::inventory::{InvFolder, InvItem};
use aurora_net::social::GroupMembership;
use serde_json::{Value, json};

const ME: Uuid = Uuid::from_u128(0xA);
const GROUP: Uuid = Uuid::from_u128(0x6);
const STRANGER: Uuid = Uuid::from_u128(0xB);
const LIBRARIAN: Uuid = Uuid::from_u128(0x11B);
const ROOT: Uuid = Uuid::from_u128(1);

fn world() -> World {
    let mut world = World::new(std::sync::Arc::new(crate::scene::avatar::AvatarLibrary::load()));
    world.agent_id = ME;
    world.inventory.owner = ME;
    world.inventory.root = ROOT;
    world.groups.groups = vec![GroupMembership {
        id: GROUP,
        name: "A group".into(),
        insignia: Uuid::nil(),
        powers: 0,
        accept_notices: false,
        list_in_profile: false,
        contribution: 0,
    }];
    let info = InvFolder {
        id: ROOT,
        name: "My Inventory".into(),
        type_default: 8,
        ..InvFolder::default()
    };
    let folder = Folder {
        info,
        children: Vec::new(),
        items: Vec::new(),
        state: FetchState::Fetched,
        library: false,
    };
    world.inventory.folders.insert(ROOT, folder);
    world
}

fn add(world: &mut World, n: u128, change: impl FnOnce(&mut InvItem)) -> Uuid {
    let mut item = InvItem {
        id: Uuid::from_u128(n),
        parent: ROOT,
        name: format!("item {n}"),
        asset_type: 0,
        inv_type: 0,
        asset_id: Uuid::from_u128(0xA55E_0000 + n),
        owner: ME,
        creator: STRANGER,
        ..InvItem::default()
    };
    change(&mut item);
    let id = item.id;
    world.inventory.items.insert(id, item);
    world.inventory.generation += 1;
    id
}

/// The core with the real tools, its connection accepted.
fn connected(world: &mut World) -> (Core, Providers) {
    let mut core = Core::new(Limits::default(), Default::default(), now());
    let mut providers = Providers::new(all_providers(), &mut core);
    core.opened(1, "Test");
    let waiting = ask(&mut core, &mut providers, world, "inventory_search", json!({}));
    assert!(
        matches!(waiting, Reply::AwaitingConnection(_)),
        "nothing is read before the user accepts"
    );
    let request = core.session().expect("the call asked for the connection").id();
    assert!(core.accept(request, now()));
    (core, providers)
}

/// A client that asked for the connection, as number 1, and that the user
/// accepted.
pub(super) fn connect(core: &mut Core, viewer: &mut Viewer<'_>, now: Now) {
    core.opened(1, "Test");
    let waiting = core.call(viewer, 1, 1, "inventory_search", json!({}), now);
    assert!(
        matches!(waiting, Some(Reply::AwaitingConnection(_))),
        "nothing is read before the user accepts"
    );
    let request = core.session().expect("the call asked for the connection").id();
    assert!(core.accept(request, now));
}

fn ask(core: &mut Core, providers: &mut Providers, world: &mut World, tool: &str, args: Value) -> Reply {
    let around = Around {
        attended: Attended::Present,
        ..Around::default()
    };
    let mut viewer = Viewer {
        providers,
        world,
        around: &around,
        look: &mut look::Desk::default(),
        sends: &mut Vec::new(),
        log: None,
    };
    core.call(&mut viewer, 1, 1, tool, args, now()).expect("no tool waits for the land")
}

fn detail(world: &mut World, id: Uuid) -> Value {
    let (mut core, mut providers) = connected(world);
    let reply = ask(
        &mut core,
        &mut providers,
        world,
        "inventory_items",
        json!({ "ids": [id.to_string()] }),
    );
    let body = reply.body();
    assert!(!reply.is_error(), "{body}");
    body["result"]["items"][0].clone()
}

#[test]
fn every_tool_of_every_provider_registers() {
    let mut core = Core::new(Limits::default(), Default::default(), now());
    let before = core.tools().as_array().map_or(0, Vec::len);
    let providers = all_providers();
    let count: usize = providers.iter().map(|p| p.tools().len()).sum();
    let providers = Providers::new(providers, &mut core);
    assert_eq!(providers.by_tool.len(), count);
    assert_eq!(core.tools().as_array().map_or(0, Vec::len), before + count);
}

/// "Small inventory changes without asking" is one rule: the hint of the
/// switch names no other exception than a merge of two tags, the outfit and the
/// pictures.
#[test]
fn every_change_of_the_inventory_may_run_unasked_and_no_other() {
    let tools = || all_providers().into_iter().flat_map(|provider| provider.tools());
    let unasked: Vec<&str> = tools().filter(|spec| spec.unasked).map(|spec| spec.name).collect();
    assert_eq!(
        unasked,
        [
            "inventory_move",
            "inventory_organize",
            "inventory_create_folder",
            "tags_create",
            "tags_change",
            "tags_assign",
            "tags_unassign",
            "tags_rename",
            "tags_delete"
        ]
    );
    let asked = tools().filter(|spec| !spec.unasked && (spec.flags.writes() || spec.flags.has(Flag::SendsImage)));
    let mut asked: Vec<&str> = asked.map(|spec| spec.name).collect();
    asked.sort_unstable();
    assert_eq!(asked, ["look_at_me", "outfit_take_off", "outfit_wear", "tags_merge"]);
}

/// The relay answers `tools/list` in the place of the viewer.
#[test]
fn the_relay_lists_what_the_viewer_lists() {
    let mut core = Core::new(Limits::default(), Default::default(), now());
    Providers::new(all_providers(), &mut core);
    let (relay, viewer) = (about_alone(), about(&core));
    assert_eq!((relay.tools, relay.version), (viewer.tools, viewer.version));
}

#[test]
fn every_kind_of_change_has_its_name_in_the_log() {
    let mut core = Core::new(Limits::default(), Default::default(), now());
    Providers::new(all_providers(), &mut core);
    let tools = core.tools();
    let log = tools.as_array().into_iter().flatten().find(|tool| tool["name"] == "activity_log");
    let kinds = &log.expect("the tool")["inputSchema"]["properties"]["kind"]["enum"];
    assert_eq!(kinds, &json!(["inventory", "outfit", "tags"]));
}

/// The cases of AGENTS.md, "Creators' permissions", through the whole of
/// what an assistant gets.
#[test]
fn an_asset_id_leaves_only_with_full_permissions() {
    let cases = [
        // (whose, group owned, owner mask, everyone mask, shown)
        ("own, full", ME, false, FULL, 0, true),
        ("own, no copy", ME, false, MODIFY | TRANSFER, 0, false),
        ("own, no modify", ME, false, COPY | TRANSFER, 0, false),
        ("own, no transfer", ME, false, COPY | MODIFY, 0, false),
        ("group owned", GROUP, true, FULL, 0, false),
        ("someone else's", STRANGER, false, FULL, 0, false),
        ("Library", LIBRARIAN, false, FULL, COPY, false),
        ("Library, full for everyone", LIBRARIAN, false, FULL, FULL, true),
    ];
    for (n, (case, owner, group_owned, owner_mask, everyone_mask, shown)) in cases.into_iter().enumerate() {
        let mut world = world();
        let id = add(&mut world, 0x100 + n as u128, |it| {
            (it.owner, it.group_owned) = (owner, group_owned);
            it.group_id = if group_owned { GROUP } else { Uuid::nil() };
            (it.owner_mask, it.everyone_mask) = (owner_mask, everyone_mask);
            // an id written in a text is the same id
            it.desc = format!("made from {}", it.asset_id);
        });
        let asset = world.inventory.items[&id].asset_id.to_string();
        let detail = detail(&mut world, id);
        let text = detail.to_string();
        assert_eq!(text.contains(&asset), shown, "{case}: {text}");
        assert_eq!(detail["asset"]["asset"] == asset.as_str(), shown, "{case}");
        // the rights are those the user holds, not the owner's
        let rights = detail["rights"].as_array().map_or(0, Vec::len);
        let held = crate::world::inventory::actions::held(&world.inventory, &world.inventory.items[&id]);
        assert_eq!(rights as u32, (held & FULL).count_ones(), "{case}");
        // and nobody but the user is named, nor given by key
        assert!(
            !text.contains(&STRANGER.to_string()) && !text.contains(&LIBRARIAN.to_string()),
            "{case}"
        );
        let whose = match owner {
            ME => "you",
            GROUP => "your_group",
            _ => "someone_else",
        };
        assert_eq!(detail["owner"]["resident"], whose, "{case}");
        assert_eq!(detail["creator"]["resident"], "someone_else");
    }
}

#[test]
fn a_link_does_not_show_what_its_original_hides() {
    let mut world = world();
    let original = add(&mut world, 0x100, |it| it.owner_mask = COPY);
    let link = add(&mut world, 0x101, |it| {
        it.asset_type = 24;
        it.asset_id = original;
        it.owner_mask = FULL;
    });
    let asset = world.inventory.items[&original].asset_id.to_string();
    let detail = detail(&mut world, link);
    assert!(!detail.to_string().contains(&asset), "{detail}");
    assert_eq!(detail["rights"], json!(["copy"]), "the rights on the original");
}

#[test]
fn a_restriction_refuses_every_tool() {
    let mut world = world();
    let (mut core, mut providers) = connected(&mut world);
    world.rlva.configure(true);
    let said = aurora_net::ChatMessage {
        from_name: "A collar".into(),
        source_id: STRANGER,
        owner_id: Uuid::nil(),
        source_type: aurora_net::ChatSourceType::Object,
        chat_type: aurora_net::ChatType::OwnerSay,
        region: None,
        position: glam::Vec3::ZERO,
        message: "@setgroup=n".into(),
    };
    assert!(world.rlva.receive(&said));
    let tools: Vec<String> = core
        .tools()
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect();
    assert!(tools.len() > 3);
    for tool in tools {
        let reply = ask(&mut core, &mut providers, &mut world, &tool, json!({}));
        assert_eq!(reply, Reply::Refused(Refusal::RlvaHeld), "{tool}");
    }
}

#[test]
fn only_known_land_of_the_region_counts() {
    let region = Region {
        handle: 7,
        width: 256,
        height: 256,
    };
    let mut bitmap = vec![0u8; 512];
    bitmap[0] = 0b10; // the second cell from the west, southernmost row
    bitmap[8] = 0b1; // the first cell of the next row
    let mask = cells(region, &bitmap);
    assert_eq!(mask.iter().collect::<Vec<_>>(), [(1, 0), (0, 1)]);
    assert!(cells(region, &[]).is_empty(), "no parcel yet");
    // out of the world, nothing is known, so nothing is allowed
    let mut world = world();
    let mut core = Core::new(Limits::default(), Default::default(), now());
    let mut providers = Providers::new(all_providers(), &mut core);
    let mut viewer = Viewer {
        providers: &mut providers,
        world: &mut world,
        around: &Around::default(),
        look: &mut look::Desk::default(),
        sends: &mut Vec::new(),
        log: None,
    };
    let facts = viewer.land(&mask);
    assert!(facts.allowed.is_empty() && facts.denied.is_empty());
    assert_eq!(viewer.place(), None);
    let facts = viewer.facts();
    assert!(facts.attended == Attended::Unknown && facts.room.is_none());
}
