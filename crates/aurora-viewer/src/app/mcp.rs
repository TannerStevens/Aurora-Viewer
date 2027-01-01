//! Agent Link in the application (`mcp/`, docs/AGENT_LINK.md): its frame,
//! its windows, its demo, and the one door from an assistant to the grid.

use super::App;
use crate::mcp::{AgentCmd, Dressed, Frame, InventoryChange, OutfitChange, Tip};
use crate::ui::agent_link::{self, Action, SessionView, View};
use crate::world::notifications::{Data, Kind};
use aurora_i18n::tr;
use aurora_mcp::budget::GridToken;
use aurora_mcp::job::JobId;
use aurora_mcp::session::Choice;
use aurora_mcp_link::demo_client::Script;
use aurora_net::NetCommand;
use aurora_net::inventory::operations::Reply;
use std::time::{Duration, Instant};

/// Who a command comes from. It never leaves the viewer: the server sees no
/// difference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Origin {
    #[default]
    User,
    /// An object, through RLVa or the scripts' own commands.
    Script(uuid::Uuid),
    /// What the user's assistant asked for.
    Agent(Stamp),
}

/// Only [`App::send_agent`] makes one. A job's number is never given twice
/// during a login: the log says which session it was of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    job: JobId,
}

impl Origin {
    /// As `actor` stands on the send path: nil for the user.
    pub(crate) fn of(actor: uuid::Uuid) -> Origin {
        if actor.is_nil() { Origin::User } else { Origin::Script(actor) }
    }

    /// An assistant acts for the user, under the same restrictions.
    pub(crate) fn actor(self) -> uuid::Uuid {
        match self {
            Origin::Script(actor) => actor,
            Origin::User | Origin::Agent(_) => uuid::Uuid::nil(),
        }
    }

    pub(super) fn is_agent(self) -> bool {
        matches!(self, Origin::Agent(_))
    }

    /// Whether a command RLVa refuses is said to the user: an assistant's is
    /// told to the assistant, by its job.
    pub(super) fn refusal_shown(self) -> bool {
        !self.is_agent() && crate::world::rlva::refusal_shown(self.actor())
    }
}

impl std::fmt::Display for Origin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Origin::User | Origin::Script(_) => write!(f, "actor {}", self.actor()),
            Origin::Agent(stamp) => write!(f, "assistant's {}", stamp.job),
        }
    }
}

/// `AURORA_DEMO_AGENT_LINK`, in the demo only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Demo {
    /// An assistant connects and waits for the user.
    Asks,
    /// The demo accepts it by itself.
    Accepts,
    /// The link alone: for a real assistant.
    Listens,
    /// The text before the first use.
    Discloses,
    /// It asks to move what it finds into a new folder.
    Moves { auto: bool },
    /// It reads the outfit, puts something on, then takes it off.
    Wears { auto: bool },
    /// It asks to see the avatar from two sides, then once more.
    Looks { auto: bool },
    /// It moves things, reads in the log what it did, and puts them back from
    /// what the log says.
    Logs { auto: bool },
    /// A folder, a small plan, a tag, then many small moves, for the switch that
    /// lets them run without asking.
    Small { auto: bool },
    /// It puts six product folders away in a new subtree, in one request.
    Organizes { auto: bool },
    /// It gathers a creator's oldest objects, close to the thousand a request
    /// may move, from hundreds of folders.
    Gathers { auto: bool },
    /// It makes tags, puts one on a creator's thousands of objects from before
    /// animesh, takes it off a few, and puts it back from what the log says.
    /// `undo`: the user takes back the thousands instead.
    Tags { auto: bool, undo: bool },
    /// It makes a few tags on a few things, then renames one, joins one to
    /// another and deletes one, each with what is under it; then it puts tags
    /// on some of the things and takes others off in one request.
    TagsEdit { auto: bool },
    /// A second assistant asks while the first one is connected, and the user
    /// picks it in the window.
    Switches { auto: bool },
    /// It asks for seven changes without waiting, one of them wrong by the time
    /// its turn comes; then Undo walks back through them.
    Queues { auto: bool },
    /// It searches with a tree of conditions, moves what it found, then
    /// searches again around that set: each request shows its search.
    Queries { auto: bool },
}

impl Demo {
    /// The demo clicks in the user's place, for a run nobody looks at.
    fn auto(self) -> bool {
        matches!(
            self,
            Demo::Accepts
                | Demo::Moves { auto: true }
                | Demo::Wears { auto: true }
                | Demo::Looks { auto: true }
                | Demo::Logs { auto: true }
                | Demo::Small { auto: true }
                | Demo::Organizes { auto: true }
                | Demo::Gathers { auto: true }
                | Demo::Tags { auto: true, .. }
                | Demo::TagsEdit { auto: true }
                | Demo::Switches { auto: true }
                | Demo::Queues { auto: true }
                | Demo::Queries { auto: true }
        )
    }
}

fn demo_mode() -> Option<Demo> {
    match std::env::var("AURORA_DEMO_AGENT_LINK").ok()?.as_str() {
        "accept" => Some(Demo::Accepts),
        "listen" => Some(Demo::Listens),
        "disclose" => Some(Demo::Discloses),
        "move" => Some(Demo::Moves { auto: false }),
        "move-auto" => Some(Demo::Moves { auto: true }),
        "wear" => Some(Demo::Wears { auto: false }),
        "wear-auto" => Some(Demo::Wears { auto: true }),
        "look" => Some(Demo::Looks { auto: false }),
        "look-auto" => Some(Demo::Looks { auto: true }),
        "log" => Some(Demo::Logs { auto: false }),
        "log-auto" => Some(Demo::Logs { auto: true }),
        "small" => Some(Demo::Small { auto: false }),
        "small-auto" => Some(Demo::Small { auto: true }),
        "organize" => Some(Demo::Organizes { auto: false }),
        "organize-auto" => Some(Demo::Organizes { auto: true }),
        "bulk" => Some(Demo::Gathers { auto: false }),
        "bulk-auto" => Some(Demo::Gathers { auto: true }),
        "tags" => Some(Demo::Tags { auto: false, undo: false }),
        "tags-auto" => Some(Demo::Tags { auto: true, undo: false }),
        "tags-undo" => Some(Demo::Tags { auto: true, undo: true }),
        "tags-edit" => Some(Demo::TagsEdit { auto: false }),
        "tags-edit-auto" => Some(Demo::TagsEdit { auto: true }),
        "switch" => Some(Demo::Switches { auto: false }),
        "switch-auto" => Some(Demo::Switches { auto: true }),
        "queue" => Some(Demo::Queues { auto: false }),
        "queue-auto" => Some(Demo::Queues { auto: true }),
        "query" => Some(Demo::Queries { auto: false }),
        "query-auto" => Some(Demo::Queries { auto: true }),
        "" | "0" => None,
        _ => Some(Demo::Asks),
    }
}

/// Whether the link runs: `forced` is `AURORA_AGENT_LINK`, for one launch.
/// A demo runs it only when its variable asks (`demo`), and then follows the
/// switch of Preferences, which the scenario turns on at its start: what the
/// switch shows is what happens.
fn wanted(settings: &crate::mcp::AgentLinkSettings, forced: Option<bool>, demo: Option<bool>) -> (bool, bool) {
    let enabled = match demo {
        Some(asked) => asked && settings.enabled || forced == Some(true),
        None => forced.unwrap_or(settings.enabled),
    };
    // no variable stands for having read what it does, outside the demo
    (enabled, settings.disclosed || demo.is_some())
}

fn forced() -> Option<bool> {
    match std::env::var("AURORA_AGENT_LINK").ok()?.as_str() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

impl App {
    /// (turned on, and the user knows what it does)
    fn agent_link_wanted(&self) -> (bool, bool) {
        let mode = demo_mode();
        let (enabled, disclosed) = wanted(&self.settings.agent_link, forced(), self.demo.then_some(mode.is_some()));
        let withheld = self.demo && mode == Some(Demo::Discloses) && !self.settings.agent_link.disclosed;
        (enabled, disclosed && !withheld)
    }

    /// Once a frame.
    pub(super) fn update_mcp(&mut self) {
        self.mcp_updated = Some(Instant::now());
        let (enabled, disclosed) = self.agent_link_wanted();
        let account_name = match (&self.world.login, self.mcp.listening()) {
            (Some(login), false) => crate::editor_sync::agent_name(&login.first_name, &login.last_name),
            _ => String::new(),
        };
        let frame = Frame {
            on: enabled && disclosed,
            in_world: self.in_world(),
            demo: self.demo,
            account: self.world.agent_id,
            account_name: &account_name,
            attended: crate::mcp::attended(self.demo),
            protected: &self.settings.inventory.protected,
            // (the links of objects that just arrived included: they are
            // written to the outfit too)
            busy: !self.inventory_ui.external_edit_ready() || self.world.inventory.undo.busy() || self.appearance_ui.pending.is_some(),
            tags_on: self.settings.inventory.tags_enabled,
            look: self.agent_look_readiness(),
            now: crate::mcp::now(),
        };
        let tips = self.mcp.update(self.net.runtime(), &mut self.world, &frame);
        for tip in tips {
            let (title, text) = match tip {
                Tip::Asks => {
                    crate::ui::widgets::open_floater(&self.egui_ctx, agent_link::WINDOW, &mut self.panels.agent_link);
                    (tr!("agent-link-asks"), tr!("agent-link-asks-hint"))
                }
                Tip::Failed => (tr!("agent-link-failed"), ""),
            };
            self.world.notifications.push(Kind::Info, title, text, Data::None);
        }
        for cmd in self.mcp.take_commands() {
            self.send_agent(cmd);
        }
    }

    /// The only way from an assistant to the grid: a closed list of actions,
    /// each written out here as the command it is, under the rules of this
    /// moment, then sent like the user's own.
    fn send_agent(&mut self, cmd: AgentCmd) {
        match cmd {
            AgentCmd::Inventory {
                job,
                request,
                change,
                token,
            } => self.send_agent_inventory(job, request, change, token),
            AgentCmd::Outfit {
                job,
                request,
                change,
                token,
            } => self.send_agent_outfit(job, request, change, token),
        }
    }

    /// The outfit changes as it does from the user's own windows: the same
    /// plan, the same writes, the same restrictions.
    fn send_agent_outfit(&mut self, job: JobId, request: uuid::Uuid, change: OutfitChange, token: GridToken) {
        log::info!(
            "agent link: {job}: outfit change of {} things, {} action",
            change.things(),
            token.things()
        );
        if let Err(why) = self.change_outfit(change.action(), Origin::Agent(Stamp { job }), request) {
            log::warn!("agent link: {job}: outfit change not sent: {why}");
            self.mcp.dressed(request, Dressed::NotSent);
        }
    }

    /// The server's answer to an outfit change of [`App::send_agent`].
    pub(super) fn agent_link_dressed(&mut self, request: uuid::Uuid, accepted: bool) {
        self.mcp
            .dressed(request, if accepted { Dressed::Written } else { Dressed::Refused });
    }

    fn send_agent_inventory(&mut self, job: JobId, request: uuid::Uuid, change: InventoryChange, token: GridToken) {
        let worn = crate::ui::appearance::items::worn_items(&self.world);
        let inv = &mut self.world.inventory;
        let mutation = if change.things() as u32 > token.things() {
            Err("more than it may send".to_owned())
        } else {
            crate::mcp::inventory_mutation(inv, &change, &self.settings.inventory.protected, &worn)
        };
        let mut mutation = match mutation {
            Ok(mutation) => mutation,
            Err(why) => {
                log::warn!("agent link: {job}: change not sent: {why}");
                self.mcp.edited(request, false, None);
                return;
            }
        };
        log::info!("agent link: {job}: inventory change of {} things", change.things());
        mutation.defer_folder_contents = true;
        // not in the user's own Undo history, but the Trash knows where a
        // folder came from
        let moves = crate::world::inventory::trash_origins::TrashOrigins::moves(inv, &mutation);
        inv.trash_origins.begin(request, moves);
        self.mcp.sent(request, mutation.refresh.clone());
        // RLVa judges a move to the Trash as a removal, like Delete
        let delete = matches!(change, InventoryChange::TrashFolder(_));
        if delete {
            self.world.rlva.deletes.insert(request);
        }
        let cmd = NetCommand::EditInventory { request, change: mutation };
        self.send_as(cmd, Origin::Agent(Stamp { job }));
        self.world.rlva.deletes.remove(&request);
    }

    /// The server's answer to a change of [`App::send_agent`]. Whether it was
    /// one.
    pub(super) fn agent_link_edited(&mut self, request: uuid::Uuid, result: &Result<Reply, String>) -> bool {
        if !self.mcp.owns(request) {
            return false;
        }
        let inv = &mut self.world.inventory;
        let made = match result {
            Ok(reply) => {
                inv.remove(&reply.removed);
                inv.apply(reply.contents.clone());
                inv.created_folders(reply.folders.clone());
                inv.changed(request, true, &reply.created);
                // (a change makes one folder at most)
                reply.created.values().next().copied()
            }
            Err(why) => {
                log::warn!("agent link: inventory change refused: {why}");
                inv.changed(request, false, &Default::default());
                None
            }
        };
        for folder in self.mcp.edited(request, result.is_ok(), made) {
            // part of it may have been done: what the server has now
            if result.is_err()
                && let Some(known) = inv.folders.get(&folder)
            {
                inv.queue.push((folder, known.library));
            }
        }
        true
    }

    /// A window that is hidden or minimized may draw no frame: an assistant
    /// still gets its answers.
    pub(super) fn pump_mcp_without_frames(&mut self) {
        if self.mcp.runs() && self.mcp_updated.is_none_or(|at| at.elapsed() > Duration::from_millis(500)) {
            self.agent_look_restore();
            self.update_mcp();
        }
    }

    /// The end of the session, or of the viewer.
    pub(super) fn stop_mcp(&mut self) {
        self.mcp.stop(&mut self.world, crate::mcp::now());
    }

    pub(super) fn agent_link_windows(&mut self, ctx: &egui::Context, p: &crate::theme::Palette) {
        let (enabled, disclosed) = self.agent_link_wanted();
        // turned down, it comes back only with the setting (the variable that
        // asked for the link is still there)
        let turned_down = self.agent_link_ui.turned_down && !self.settings.agent_link.enabled;
        if enabled
            && !disclosed
            && !turned_down
            && let Some(accepted) = agent_link::disclosure(ctx, p)
        {
            self.settings.agent_link.disclosed = accepted;
            // accepting the text keeps the link as it was asked for: a
            // variable that turned it on for one launch does not become the
            // setting. Refusing it turns the setting off.
            if !accepted {
                self.settings.agent_link.enabled = false;
            }
            self.agent_link_ui.turned_down = !accepted;
            if !self.demo {
                self.settings.save();
            }
        }
        let session = self.mcp.session().map(|session| SessionView {
            id: session.id(),
            number: session.number(),
            since: session.since(),
            client: session.client(),
            accepted: session.grants.accepted(),
            world_read: session.grants.world_read(),
            friends_and_places: session.grants.friends_and_places(),
            small_changes: session.grants.small_changes(),
            small_changes_left: self.mcp.small_changes_left(),
        });
        let asks = session.as_ref().is_some_and(|s| !s.accepted) || self.mcp.prompt().is_some();
        let connected = session.is_some();
        let view = View {
            listening: self.mcp.listening(),
            session,
            waiting: self.mcp.waiting().collect(),
            prompt: self.mcp.prompt(),
            queued: self.mcp.queued(),
            running: self.mcp.running(),
            undo: self.mcp.can_undo(),
            undo_superseded: self.mcp.undo_superseded(),
            names: &|id| crate::world::inventory::actions::name(&self.world.inventory, id),
            places: &|place| crate::mcp::place_name(&self.world, place),
            activity: self.mcp.activity(),
        };
        let action = self.agent_link_ui.show(ctx, p, &mut self.panels.agent_link, &view, Instant::now());
        if connected && !self.panels.agent_link && agent_link::chip(ctx, p, asks) {
            crate::ui::widgets::open_floater(ctx, agent_link::WINDOW, &mut self.panels.agent_link);
        }
        if let Some(action) = action {
            self.agent_link_action(action);
        }
    }

    fn agent_link_action(&mut self, action: Action) {
        let now = crate::mcp::now();
        match action {
            Action::Accept(session) => self.mcp.accept(session, now),
            Action::Use(connection) => self.mcp.pick(&mut self.world, connection, now),
            Action::Disconnect => {
                if self.mcp.session().is_some_and(|session| !session.grants.accepted()) {
                    // the next request to connect says that it is another one
                    self.agent_link_ui.answered(now.instant);
                }
                self.mcp.disconnect(&mut self.world, now);
            }
            Action::Choose(choice, on) => self.mcp.choose(choice, on, now),
            Action::Answer(job, approved) => {
                self.agent_link_ui.answered(now.instant);
                self.mcp.answer(&mut self.world, job, approved, now);
            }
            Action::DeclineAll => {
                self.agent_link_ui.answered(now.instant);
                self.mcp.decline_all(&mut self.world, now);
            }
            Action::Undo => {
                if self.mcp.prompt().is_some() {
                    // it takes the request back: the next one says that it is
                    // another
                    self.agent_link_ui.answered(now.instant);
                }
                self.mcp.undo(&mut self.world, now);
            }
            Action::ClearLog => self.mcp.clear_log(),
            Action::OpenLog => {
                if let Some(folder) = self.mcp.log_folder().filter(|folder| folder.is_dir())
                    && let Err(e) = crate::logging::open_directory(folder)
                {
                    log::warn!("agent link: cannot open the log's folder: {e}");
                }
            }
            Action::Preferences => self.options_ui.open_setting("agent_link.enabled".to_owned()),
        }
    }

    /// The inventory of `demo::seed_creator`, once.
    pub(super) fn seed_demo_creator(&mut self) {
        use crate::world::inventory::demo;
        let started = Instant::now();
        demo::seed_creator(&mut self.world.inventory, self.world.agent_id, crate::mcp::now().unix as i64);
        log::info!(
            "demo inventory of a creator: {} items in {} folders, seeded in {:.1} ms",
            self.world.inventory.item_count(),
            self.world.inventory.folders.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
    }

    /// AURORA_DEMO_AGENT_LINK=1|accept|listen|disclose|move|wear|look|log|small|
    /// organize|bulk|tags|tags-edit|switch|queue|query: the link in the demo, with an assistant (`aurora_mcp_link::demo_client`) that
    /// connects and reads or tidies the demo's inventory, or two of them.
    /// Everything stays on 127.0.0.1.
    pub(super) fn demo_agent_link_steps(&mut self) {
        use aurora_mcp_link::demo_client::{Seen, spawn, spawn_hurried};
        if !self.demo {
            return;
        }
        let Some(mode) = demo_mode() else { return };
        if self.frame_count == 280 {
            self.panels.perf = false;
            // each run starts the same, whatever a run before it left in the
            // demo's own settings: the switch on, as the variable asks, and
            // from here the user's to turn off
            self.settings.agent_link = crate::mcp::AgentLinkSettings {
                enabled: true,
                disclosed: mode != Demo::Discloses,
            };
            crate::world::inventory::demo::seed(&mut self.world.inventory, self.world.agent_id);
            if let Demo::Wears { .. } = mode {
                crate::demo::worn::dress(&mut self.world);
            }
            if let Demo::Organizes { .. } | Demo::Queries { .. } = mode {
                let now = crate::mcp::now().unix as i64;
                crate::world::inventory::demo::seed_products(&mut self.world.inventory, self.world.agent_id, now);
            }
            if let Demo::Gathers { .. } | Demo::Tags { .. } | Demo::TagsEdit { .. } = mode
                && !crate::world::inventory::demo::creator()
            {
                self.seed_demo_creator();
            }
            if let Demo::Tags { .. } | Demo::TagsEdit { .. } | Demo::Small { .. } = mode {
                self.settings.inventory.tags_enabled = true;
            }
            if let Demo::Tags { .. } | Demo::TagsEdit { .. } = mode {
                crate::world::inventory::demo::seed_tags(&mut self.world.inventory);
            }
        }
        if self.frame_count > 300
            && !matches!(mode, Demo::Listens | Demo::Discloses)
            && self.agent_link_demo.is_empty()
            && self.mcp.listening()
            && let Some(folder) = crate::mcp::folder(true)
        {
            let start = if matches!(mode, Demo::Queues { .. }) {
                spawn_hurried
            } else {
                spawn
            };
            self.agent_link_demo.push(start(folder, "Demo assistant", script(mode)));
        }
        let asks = self.mcp.session().filter(|s| !s.grants.accepted()).map(|s| s.id());
        if let Demo::Switches { .. } = mode
            && self.agent_link_demo.len() == 1
            && self.mcp.session().is_some()
            && let Some(folder) = crate::mcp::folder(true)
        {
            // the first one has asked: the numbers are the same at each run
            self.agent_link_demo.push(spawn(folder, "Second assistant", script(mode)));
        }
        if mode.auto()
            && self.frame_count > 420
            && let Some(session) = asks
        {
            self.mcp.accept(session, crate::mcp::now());
            if let Demo::Small { .. } = mode {
                self.mcp.choose(Choice::SmallChanges, true, crate::mcp::now());
            }
        }
        self.demo_agent_link_clicks(mode);
        for (n, assistant) in self.agent_link_demo.iter().enumerate() {
            let seen: Vec<Seen> = assistant.try_iter().collect();
            for seen in seen {
                // the demo's own data: nothing of a user is written here
                log::info!("demo agent link: assistant {}: {seen:?}", n + 1);
            }
        }
    }

    /// The user's clicks, in the runs nobody looks at: the first request is
    /// approved after a while on screen; then, for `move-auto` and
    /// `organize-auto`, Undo; for `query-auto`, both, then Undo. For `wear-auto`, both requests are approved, then
    /// the last one is undone; for `look-auto`, `log-auto`, `small-auto` and
    /// `bulk-auto`, all are approved; for `tags-auto` too, then the last is
    /// undone, with the tag in sight in the inventory; for `tags-undo`, the
    /// second is undone; for `tags-edit-auto`, all five are approved, then the
    /// last is undone. For `switch-auto`, the second assistant is picked once.
    /// For `queue-auto`, three requests are approved, Undo takes the last one
    /// back with the request on screen, the rest is declined at once, and Undo
    /// takes the two others back.
    fn demo_agent_link_clicks(&mut self, mode: Demo) {
        if let Demo::Switches { auto: true } = mode {
            let first = self.mcp.session().is_some_and(|session| session.number() == 1);
            let second = self.mcp.waiting().next().map(|waiting| waiting.connection);
            if let Some(second) = second.filter(|_| first && self.frame_count >= 900) {
                self.agent_link_action(Action::Use(second));
            }
            return;
        }
        if let Demo::Queues { auto: true } = mode {
            match self.frame_count {
                1000 | 1300 | 1600 => {
                    if let Some((job, _)) = self.mcp.prompt() {
                        self.agent_link_action(Action::Answer(job, true));
                    }
                }
                2200 => self.agent_link_action(Action::DeclineAll),
                1900 | 2500 | 2800 => self.agent_link_action(Action::Undo),
                _ => {}
            }
            return;
        }
        if let Demo::Wears { auto: true }
        | Demo::Looks { auto: true }
        | Demo::Logs { auto: true }
        | Demo::Small { auto: true }
        | Demo::Organizes { auto: true }
        | Demo::Gathers { auto: true }
        | Demo::Tags { auto: true, .. }
        | Demo::TagsEdit { auto: true }
        | Demo::Queries { auto: true } = mode
        {
            if let Demo::Tags { .. } = mode
                && self.frame_count == 1560
                && let Ok(tag) = crate::world::inventory::tags::TagPath::parse("object.pre-animesh")
            {
                self.panels.inventory = true;
                crate::ui::inventory::browse_tag(&self.world.inventory, &mut self.inventory_ui, &self.settings.inventory, &tag);
            }
            if self.frame_count >= 900 && self.frame_count % 600 == 300 {
                if let Demo::Tags { undo: true, .. } = mode
                    && self.frame_count >= 2100
                {
                    if self.frame_count == 2100 {
                        self.agent_link_action(Action::Undo);
                    }
                } else if let Some(job) = self.mcp.prompt().map(|(job, _)| job) {
                    self.agent_link_action(Action::Answer(job, true));
                } else if matches!(
                    (mode, self.frame_count),
                    (Demo::Wears { .. } | Demo::Tags { .. }, 3300)
                        | (Demo::Organizes { .. } | Demo::Queries { .. }, 2100)
                        | (Demo::TagsEdit { .. }, 3900)
                ) {
                    self.agent_link_action(Action::Undo);
                }
            }
            return;
        }
        let Demo::Moves { auto: true } = mode else { return };
        let asked = self.mcp.prompt().map(|(job, _)| job);
        if let Some(job) = asked.filter(|_| self.frame_count == 900) {
            self.agent_link_action(Action::Answer(job, true));
        }
        if self.frame_count == 1400 {
            self.agent_link_action(Action::Undo);
        }
    }
}

/// What the demo's assistant asks.
fn script(mode: Demo) -> Script {
    use serde_json::{Value, json};
    let id = |value: &Value, kind: &str| value.get(kind).cloned().unwrap_or_default();
    let mut step = 0;
    let mut folder = Value::Null;
    let mut ids: Vec<Value> = Vec::new();
    match mode {
        Demo::Moves { .. } => Box::new(move |last| {
            step += 1;
            let result = &last["result"];
            Some(match step {
                1 => ("inventory_search", json!({ "types": ["object"], "limit": 5 })),
                2 => {
                    let near = id(&result["rows"][0]["folder"], "folder");
                    let set = &last["set"]["id"];
                    let to = json!({ "set": set, "new_folder_in": near, "new_folder_name": "Tidied objects" });
                    ("inventory_move", to)
                }
                3 => ("inventory_folder", json!({ "folder": id(&result["result"]["folder"], "folder") })),
                _ => return None,
            })
        }),
        Demo::Logs { .. } => Box::new(move |last| {
            step += 1;
            let result = &last["result"];
            Some(match step {
                1 => ("inventory_search", json!({ "types": ["object"], "limit": 5 })),
                2 => {
                    let near = id(&result["rows"][0]["folder"], "folder");
                    let set = &last["set"]["id"];
                    let to = json!({ "set": set, "new_folder_in": near, "new_folder_name": "Tidied objects" });
                    ("inventory_move", to)
                }
                3 | 5 => ("activity_log", json!({ "kind": "inventory", "minutes": 5 })),
                4 => {
                    // what came from the same folder as the first goes back
                    let rows = result["changes"][0]["things"].as_array().cloned().unwrap_or_default();
                    let moved = || rows.iter().filter(|row| row["did"] == "moved");
                    let from = id(&moved().next()?["from"]["id"], "folder");
                    let back = moved().filter(|row| row["from"]["id"]["folder"] == from);
                    let ids: Vec<Value> = back.map(|row| id(&row["id"], "item")).collect();
                    ("inventory_move", json!({ "kind": "item", "ids": ids, "to": from }))
                }
                _ => return None,
            })
        }),
        Demo::Wears { .. } => Box::new(move |last| {
            step += 1;
            Some(match step {
                1 => ("attach_points", json!({})),
                2 => ("outfit_current", json!({})),
                3 => {
                    // what is on the back goes where the hair is
                    let on = |row: &&Value, point: &str| row["point"]["name"]["untrusted"] == point;
                    let rows = last["result"]["worn"].as_array().cloned().unwrap_or_default();
                    let back = rows.iter().find(|row| on(row, "Spine"))?;
                    let hair = rows.iter().find(|row| on(row, "Skull"))?;
                    ids = vec![id(&back["id"], "item")];
                    let wear = json!({ "ids": ids, "replace": true, "point": hair["point"]["id"] });
                    ("outfit_wear", wear)
                }
                4 => ("outfit_current", json!({})),
                5 => ("outfit_take_off", json!({ "ids": ids })),
                6 => ("outfit_current", json!({})),
                _ => return None,
            })
        }),
        Demo::Looks { .. } => Box::new(move |_| {
            step += 1;
            Some(match step {
                1 => ("look_at_me", json!({ "angles": ["front", "back"] })),
                2 => {
                    // on the client's own thread: the link lets one request
                    // through every ten seconds
                    std::thread::sleep(Duration::from_secs(10));
                    ("look_at_me", json!({ "angles": ["face"] }))
                }
                _ => return None,
            })
        }),
        Demo::Organizes { .. } => Box::new(move |last| {
            step += 1;
            let result = &last["result"];
            let put_away = |year: &str| {
                let of_year = |row: &&Value| row["name"]["untrusted"].as_str().is_some_and(|name| name.contains(year));
                let some: Vec<Value> = ids.iter().filter(of_year).map(|row| id(&row["id"], "folder")).collect();
                json!({ "kind": "folder", "ids": some, "to": year })
            };
            Some(match step {
                // the notecard says which folder is the shelf
                1 => (
                    "inventory_search",
                    json!({ "text": "Product list", "types": ["notecard"], "limit": 1 }),
                ),
                2 => ("inventory_folder", json!({ "folder": id(&result["rows"][0]["folder"], "folder") })),
                3 => {
                    ids = result["folders"].as_array().cloned().unwrap_or_default();
                    ("inventory_folder", json!({ "limit": 1 }))
                }
                4 => {
                    let new = |name: &str, within: Value| json!({ "key": name, "name": name, "in": within });
                    let plan = json!({
                        "new_folders": [
                            new("Backlog", id(&result["id"], "folder")),
                            new("2023", json!("Backlog")),
                            new("2024", json!("Backlog")),
                        ],
                        "moves": [put_away("2023"), put_away("2024")],
                    });
                    ("inventory_organize", plan)
                }
                5 => {
                    let backlog = id(&result["result"]["new_folders"][0], "folder");
                    if backlog.is_null() {
                        // declined
                        return None;
                    }
                    ("inventory_folder", json!({ "folder": backlog }))
                }
                _ => return None,
            })
        }),
        Demo::Gathers { .. } => {
            // from the middle of 2012, and further back until it is no more
            // than a request may move
            let mut days = (crate::mcp::now().unix as i64 - crate::world::inventory::demo::CREATOR_START) / 86_400 - 200;
            Box::new(move |last| {
                step += 1;
                let result = &last["result"];
                let search = |days: i64| {
                    let what = json!({ "types": ["object"], "older_than_days": days, "sort": "newest", "limit": 3 });
                    Some(("inventory_search", what))
                };
                match step {
                    1 => Some(("inventory_folder", json!({ "limit": 1 }))),
                    2 => {
                        folder = id(&result["id"], "folder");
                        search(days)
                    }
                    _ if result["total"].as_i64().is_some_and(|total| total > 1000) => {
                        days += 10;
                        search(days)
                    }
                    _ => {
                        let set = last["set"]["id"].as_str()?;
                        let to = json!({ "set": set, "new_folder_in": folder, "new_folder_name": "Objects of early 2012" });
                        Some(("inventory_move", to))
                    }
                }
            })
        }
        Demo::Tags { .. } => Box::new(move |last| {
            const TAG: &str = "object.pre-animesh";
            step += 1;
            let result = &last["result"];
            Some(match step {
                1 => ("tags_list", json!({})),
                2 => {
                    let tags = [
                        "object.post-animesh",
                        "style.modern.kitchen",
                        "style.modern.lounge",
                        "style.rustic.garden",
                        "style.rustic.kitchen",
                    ];
                    ("tags_create", json!({ "tags": tags }))
                }
                3 => {
                    let days = (crate::mcp::now().unix as i64 - crate::world::inventory::demo::ANIMESH) / 86_400;
                    (
                        "inventory_search",
                        json!({ "types": ["object"], "older_than_days": days, "limit": 3 }),
                    )
                }
                4 => ("tags_assign", json!({ "changes": [{ "tags": [TAG], "set": last["set"]["id"] }] })),
                5 => ("inventory_search", json!({ "tag": TAG, "sort": "newest", "limit": 12 })),
                6 => {
                    let rows = result["rows"].as_array().cloned().unwrap_or_default();
                    let ids: Vec<Value> = rows.iter().map(|row| id(&row["id"], "item")).collect();
                    ("tags_unassign", json!({ "changes": [{ "tags": [TAG], "ids": ids }] }))
                }
                7 => ("activity_log", json!({ "kind": "tags", "minutes": 5, "limit": 20 })),
                // (that one shows the first ten things of each change)
                8 => ("activity_log", json!({ "job": result["changes"][0]["job"], "limit": 200 })),
                9 => {
                    let rows = result["change"]["things"].as_array().cloned().unwrap_or_default();
                    let off = rows.iter().filter(|row| row["did"] == "untagged");
                    let ids: Vec<Value> = off.map(|row| id(&row["id"], "item")).collect();
                    ("tags_assign", json!({ "changes": [{ "tags": [TAG], "ids": ids }] }))
                }
                10 => ("tags_list", json!({ "under": "object" })),
                _ => return None,
            })
        }),
        Demo::TagsEdit { .. } => Box::new(move |last| {
            step += 1;
            let result = &last["result"];
            Some(match step {
                1 => ("inventory_search", json!({ "types": ["object"], "sort": "newest", "limit": 20 })),
                2 => {
                    let rows = result["rows"].as_array().cloned().unwrap_or_default();
                    ids = rows.iter().map(|row| id(&row["id"], "item")).collect();
                    let mut some = ids.iter();
                    let mut on = |tag: &str, count| json!({ "tags": [tag], "ids": some.by_ref().take(count).collect::<Vec<_>>() });
                    // (the first one is misspelled)
                    let changes = [
                        on("style.modren", 4),
                        on("style.modren.kitchen", 3),
                        on("style.rustic.garden", 5),
                        on("rustic", 2),
                        on("rustic.garden", 2),
                        on("rustic.barn", 2),
                    ];
                    ("tags_assign", json!({ "changes": changes }))
                }
                3 => (
                    "tags_rename",
                    json!({ "renames": [{ "tag": "style.modren", "to": "style.modern" }] }),
                ),
                4 => ("tags_merge", json!({ "from": "rustic", "into": "style.rustic" })),
                5 => ("tags_delete", json!({ "tags": ["style.modern"] })),
                6 => {
                    // two in the garden, and the two in `style.rustic`: short
                    // enough for the whole request to be in sight
                    let some = |range: std::ops::Range<usize>| ids.get(range).unwrap_or_default();
                    let changes = json!([
                        { "ids": some(12..13), "add": ["style.rustic.barn"], "remove": ["style.rustic"] },
                        // (here the one above it stays, and says nothing more)
                        { "ids": some(13..14), "add": ["style.rustic.barn"] },
                        // (nor does this one: it is above the one they have)
                        { "ids": some(7..9), "add": ["style"] },
                    ]);
                    ("tags_change", json!({ "changes": changes }))
                }
                7 => ("activity_log", json!({ "kind": "tags", "minutes": 5 })),
                8 => ("tags_list", json!({ "under": "style" })),
                _ => return None,
            })
        }),
        Demo::Queues { .. } => {
            let mut objects_folder = Value::Null;
            Box::new(move |last| {
                step += 1;
                let result = &last["result"];
                let new = |name: &str| json!({ "in": folder, "name": name });
                Some(match step {
                    1 => ("inventory_folder", json!({ "limit": 50 })),
                    2 => {
                        folder = id(&result["id"], "folder");
                        let mut folders = result["folders"].as_array().into_iter().flatten();
                        let objects = folders.find(|row| row["purpose"] == "objects");
                        objects_folder = objects.map_or_else(|| folder.clone(), |row| id(&row["id"], "folder"));
                        ("inventory_search", json!({ "types": ["object"], "limit": 12 }))
                    }
                    // seven in a row, and no answer waited for: the second one
                    // asks again for what the first one does
                    3 | 4 => {
                        if step == 3 {
                            let rows = result["rows"].as_array().into_iter().flatten();
                            ids = rows.map(|row| id(&row["id"], "item")).collect();
                        }
                        let some = ids.iter().take(4).collect::<Vec<_>>();
                        ("inventory_move", json!({ "kind": "item", "ids": some, "to": objects_folder }))
                    }
                    5 => ("inventory_create_folder", new("Demos to try")),
                    6 => {
                        let some = ids.iter().skip(4).take(3).collect::<Vec<_>>();
                        let to = json!({ "kind": "item", "ids": some, "new_folder_in": folder, "new_folder_name": "Gifts" });
                        ("inventory_move", to)
                    }
                    7 => ("inventory_create_folder", new("Shoes")),
                    8 => ("inventory_create_folder", new("Hats")),
                    9 => ("inventory_create_folder", new("Coats")),
                    // one of the link's refusals, for the activity
                    10 => ("inventory_items", json!({ "set": "s99" })),
                    _ => return None,
                })
            })
        }
        Demo::Queries { .. } => Box::new(move |last| {
            step += 1;
            let result = &last["result"];
            let set = &last["set"]["id"];
            Some(match step {
                1 => ("inventory_folder", json!({ "limit": 1 })),
                2 => {
                    folder = id(&result["id"], "folder");
                    let tree = json!({ "all": [
                        { "name": { "word": "texture" } },
                        { "beside": { "name": { "ends_with": "(boxed)" } } },
                        { "not": { "inside": { "any": [
                            { "name": { "contains": "2023" } },
                            { "name": { "contains": "2024" } },
                        ] } } },
                    ] });
                    ("inventory_search", json!({ "where": tree, "limit": 3 }))
                }
                3 => {
                    let to = json!({ "set": set, "new_folder_in": folder, "new_folder_name": "Spare textures" });
                    ("inventory_move", to)
                }
                4 => {
                    folder = id(&result["result"]["folder"], "folder");
                    if folder.is_null() {
                        // declined
                        return None;
                    }
                    ("inventory_search", json!({ "types": ["texture"], "limit": 1 }))
                }
                5 => {
                    let tree = json!({ "all": [{ "in_set": set }, { "inside": { "name": { "word": "harbour" } } }] });
                    ("inventory_search", json!({ "where": tree, "limit": 3 }))
                }
                6 => ("inventory_move", json!({ "set": set, "to": folder })),
                7 => (
                    "inventory_search",
                    json!({ "folders": true, "where": { "name": { "contains": "2024" } } }),
                ),
                _ => return None,
            })
        }),
        Demo::Switches { .. } => Box::new(move |_| {
            step += 1;
            if step > 1 {
                // on the client's own thread: it asks now and then, whatever
                // it was told
                std::thread::sleep(Duration::from_secs(4));
            }
            (step <= 200).then(|| ("inventory_folder", json!({ "limit": 1 })))
        }),
        Demo::Small { .. } => {
            // half a minute for the user to turn the switch on
            let mut looks = 15;
            Box::new(move |last| {
                step += 1;
                let result = &last["result"];
                if step == 3 && last["allowed"]["small_changes_without_asking"] == false && looks > 0 {
                    // on the client's own thread
                    std::thread::sleep(Duration::from_secs(2));
                    (looks, step) = (looks - 1, 2);
                }
                Some(match step {
                    1 => ("inventory_folder", json!({})),
                    2 => {
                        if folder.is_null() {
                            folder = id(&result["id"], "folder");
                        }
                        ("viewer_status", json!({}))
                    }
                    3 => ("inventory_create_folder", json!({ "in": folder, "name": "Small changes" })),
                    4 => {
                        folder = id(&result["result"]["folder"], "folder");
                        ("inventory_search", json!({ "limit": 60, "sort": "newest" }))
                    }
                    5 => {
                        let rows = result["rows"].as_array().into_iter().flatten();
                        ids = rows.map(|row| id(&row["id"], "item")).collect();
                        if folder.is_null() || ids.len() < 4 {
                            // declined, or nothing to tidy
                            return None;
                        }
                        let new = |name: &str| json!({ "key": name, "name": name, "in": folder });
                        let mut two = |to: &str| json!({ "kind": "item", "ids": ids.drain(..2).collect::<Vec<_>>(), "to": to });
                        let plan = json!({
                            "new_folders": [new("Newest"), new("Older")],
                            "moves": [two("Newest"), two("Older")],
                        });
                        ("inventory_organize", plan)
                    }
                    // a new tag on two things, then its name
                    6 => {
                        let some = &ids[..ids.len().min(2)];
                        ("tags_assign", json!({ "changes": [{ "tags": ["to-sort"], "ids": some }] }))
                    }
                    7 => ("tags_rename", json!({ "renames": [{ "tag": "to-sort", "to": "sorted" }] })),
                    _ => {
                        let some: Vec<Value> = ids.drain(..ids.len().min(4)).collect();
                        if some.is_empty() {
                            return None;
                        }
                        ("inventory_move", json!({ "kind": "item", "ids": some, "to": folder }))
                    }
                })
            })
        }
        _ => Box::new(move |last| {
            step += 1;
            Some(match step {
                1 => ("viewer_status", json!({})),
                2 => ("inventory_folder", json!({})),
                3 => ("inventory_search", json!({ "types": ["object", "wearable"], "limit": 5 })),
                4 => ("inventory_items", json!({ "set": last["set"]["id"], "limit": 3 })),
                // one of the link's refusals, for the log
                5 => ("inventory_items", json!({ "set": "s99" })),
                _ => return None,
            })
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::AgentLinkSettings;

    #[test]
    fn the_link_needs_the_setting_and_the_text_read() {
        let settings = |enabled, disclosed| AgentLinkSettings { enabled, disclosed };
        assert_eq!(wanted(&AgentLinkSettings::default(), None, None), (false, false), "off by default");
        assert_eq!(wanted(&settings(true, false), None, None), (true, false));
        assert_eq!(wanted(&settings(true, true), None, None), (true, true));
        // the variable turns it on for a launch, and stands for no reading
        assert_eq!(wanted(&settings(false, false), Some(true), None), (true, false));
        assert_eq!(wanted(&settings(true, true), Some(false), None), (false, true));
    }

    #[test]
    fn an_assistants_command_is_under_the_users_restrictions_and_named_in_the_log() {
        let object = uuid::Uuid::from_u128(7);
        let agent = Origin::Agent(Stamp { job: JobId(3) });
        assert_eq!(Origin::of(uuid::Uuid::nil()), Origin::User);
        assert_eq!(Origin::of(object), Origin::Script(object));
        assert_eq!(Origin::of(object).actor(), object);
        assert!(Origin::User.actor().is_nil() && agent.actor().is_nil());
        assert_eq!(agent.to_string(), "assistant's j3");
        // the assistant is told by its job, the user is not bothered
        assert!(Origin::User.refusal_shown() && Origin::of(object).refusal_shown());
        assert!(!agent.refusal_shown());
    }

    #[test]
    fn a_demo_does_not_follow_the_users_setting() {
        let on = AgentLinkSettings {
            enabled: true,
            disclosed: true,
        };
        assert!(!wanted(&on, None, Some(false)).0);
        assert!(wanted(&on, Some(true), Some(false)).0);
        // its scenario turns the switch on, and the switch turns it off
        assert_eq!(wanted(&on, None, Some(true)), (true, true));
        assert_eq!(wanted(&AgentLinkSettings::default(), None, Some(true)), (false, true));
    }
}
