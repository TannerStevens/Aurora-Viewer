//! Agent Link, the viewer's side: the user's own AI assistant asks the
//! viewer things over MCP (docs/AGENT_LINK.md). Aurora's own: no reference
//! viewer has it.
//!
//! What a call may do is decided by `aurora_mcp`, how it comes in by
//! `aurora_mcp_link`. Here: the link's life (it exists only while it is
//! turned on and the user is in the world), what the rules need to know of
//! the viewer ([`Viewer`]), the tools ([`Provider`]), and the log.
//!
//! A tool never sends anything: one that must hands an [`AgentCmd`], the
//! closed list of what an assistant can cause, to `App::send_agent`
//! (`app/mcp.rs`), the only way from here to the grid.

mod audit_log;
mod inventory;
pub mod look;
mod outfit;
mod presence;
mod relay;
mod tags;

pub use inventory::edit::{Change as InventoryChange, mutation as inventory_mutation};
pub use outfit::Change as OutfitChange;
pub use presence::attended;
pub use relay::relay;

use crate::ui::agent_link::{Progress, Row};
use crate::world::World;
use crate::world::inventory::asset_ids::{AssetId, AssetIds};
use crate::world::land::BuildRight;
use aurora_mcp::approval::Proposal;
use aurora_mcp::audit::{End, Event as Logged};
use aurora_mcp::budget::{GridToken, Limits, LookupToken};
use aurora_mcp::core::{ConnectionId, NextUndo, Waiting};
use aurora_mcp::diff::{Place as Spot, Worn};
use aurora_mcp::history::{Described, Earlier};
use aurora_mcp::job::{JobId, State, Step, Tick, Undoable};
use aurora_mcp::land::{CellMask, LandFacts, Place, Region};
use aurora_mcp::output::{AssetText, Picture, ResidentClass, Resolver};
use aurora_mcp::policy::{AreaState, Attended, Facts};
use aurora_mcp::session::Choice;
use aurora_mcp::{Applied, ApprovedCall, CallResult, Core, Host, Now, Refusal, ToolSpec};
use aurora_mcp_link::{Event, Server, protocol::About, server::Times};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// After a listener that could not start.
const RETRY: Duration = Duration::from_secs(60);
/// The lines of the window's activity.
const MAX_ROWS: usize = 200;
/// The pictures it shows with them: the older ones are in the log.
const MAX_PICTURES_SHOWN: usize = 40;

/// Preferences › Privacy › AI assistant.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentLinkSettings {
    pub enabled: bool,
    /// The user read what an assistant can do and where what it reads goes.
    pub disclosed: bool,
}

/// What an assistant can make the viewer send. Each entry is one named
/// action, never a command of its choice.
#[derive(Debug)]
pub enum AgentCmd {
    Inventory {
        job: JobId,
        /// The server's answer comes back under this id.
        request: Uuid,
        change: InventoryChange,
        /// Taken from the core's send rate, for this change only.
        token: GridToken,
    },
    /// Put on or take off things of the user's own.
    Outfit {
        job: JobId,
        /// What became of it comes back under this id ([`Dressed`]).
        request: Uuid,
        change: OutfitChange,
        /// One action, however many things it changes.
        token: GridToken,
    },
}

/// What became of an [`AgentCmd::Outfit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dressed {
    /// The outfit is written. The objects still come on and off, each in its
    /// time.
    Written,
    /// The server refused it, or its answer was lost: part may be done.
    Refused,
    /// Nothing left the viewer.
    NotSent,
}

/// What a tool sees of the viewer, and where it puts what it wants sent.
pub struct Context<'a> {
    pub world: &'a mut World,
    /// The folders the user locked.
    pub protected: &'a HashSet<Uuid>,
    /// A change of the inventory or the outfit is on its way: it goes first.
    pub busy: bool,
    /// The user has inventory tags turned on (Preferences › Inventory).
    pub tags_on: bool,
    /// The pictures ordered, and whether one could be taken.
    look: &'a mut look::Desk,
    sends: &'a mut Vec<AgentCmd>,
}

/// A group of tools of one part of the viewer. The link knows none by name.
///
/// Only the core calls these, once its rules let the call through: a
/// provider reads its arguments and does the work, and checks no permission
/// of the link's own. What it answers is an [`Output`], never a text.
pub trait Provider {
    fn tools(&self) -> Vec<ToolSpec>;
    /// A question.
    fn call(&mut self, cx: &mut Context<'_>, job: JobId, call: &ApprovedCall) -> CallResult;

    // For the tools that change something, or that last (`aurora_mcp::Host`):
    // a provider that only answers questions has none of these.
    fn prepare(&mut self, _cx: &mut Context<'_>, _job: JobId, _call: &ApprovedCall) -> Result<Proposal, Refusal> {
        Err(Refusal::UnknownTool)
    }
    fn discard(&mut self, _cx: &mut Context<'_>, _job: JobId) {}
    fn apply(&mut self, _cx: &mut Context<'_>, _job: JobId, _call: &ApprovedCall) -> Applied {
        Applied::Refused(Refusal::UnknownTool)
    }
    fn step(&mut self, _cx: &mut Context<'_>, _job: JobId, _call: &ApprovedCall, _tick: &mut Tick<'_>) -> Step {
        Step::Failed(Refusal::UnknownTool)
    }
    fn cancel(&mut self, _cx: &mut Context<'_>, _job: JobId) {}
    fn undoable(&mut self, _cx: &Context<'_>, _job: JobId) -> Option<Undoable> {
        None
    }
    fn undo(&mut self, _cx: &mut Context<'_>, _job: JobId, _target: JobId) -> Applied {
        Applied::Refused(Refusal::NothingToUndo)
    }
    fn undone(&mut self, _target: JobId) -> u32 {
        0
    }
    fn forget(&mut self, _job: JobId) {}

    // For the tools that change something: what the log keeps of a change,
    // which `activity_log` tells the assistant later.
    /// What the assistant calls these changes (`kind`); None: the name of
    /// their scope.
    fn kind(&self) -> Option<&'static str> {
        None
    }
    /// What `job` really did until now, a row for each thing, given once
    /// (`Host::changes`). It is kept 30 days: ids and facts, never a name but a
    /// tag's path.
    fn changes(&mut self, _job: JobId) -> Vec<Value> {
        Vec::new()
    }
    /// Such rows as they may be told now, one answer for each: perhaps of an
    /// earlier version, or of things that are gone.
    fn describe(&self, _cx: &Context<'_>, things: &[Value], _friends_and_places: bool) -> Vec<Described> {
        vec![Described::Unreadable; things.len()]
    }
    /// The answer to an [`AgentCmd::Inventory`], which the inventory has
    /// already. `made`: the folder it made.
    fn edited(&mut self, _request: Uuid, _accepted: bool, _made: Option<Uuid>) {}
    /// What became of an [`AgentCmd::Outfit`].
    fn dressed(&mut self, _request: Uuid, _outcome: Dressed) {}
}

/// The providers, and which one holds what for a job.
struct Providers {
    list: Vec<Box<dyn Provider>>,
    by_tool: HashMap<&'static str, usize>,
    by_job: HashMap<JobId, usize>,
}

impl Providers {
    /// Registers their tools. One that contradicts itself is a mistake of
    /// ours, which a test finds: it is left out here.
    fn new(list: Vec<Box<dyn Provider>>, core: &mut Core) -> Providers {
        let mut by_tool = HashMap::new();
        for (n, provider) in list.iter().enumerate() {
            for spec in provider.tools() {
                let registered = match provider.kind() {
                    Some(kind) => core.register_as(spec, kind),
                    None => core.register(spec),
                };
                match registered {
                    Ok(()) => {
                        by_tool.insert(spec.name, n);
                    }
                    Err(e) => log::error!("agent link: tool {} left out: {e:?}", spec.name),
                }
            }
        }
        Providers {
            list,
            by_tool,
            by_job: HashMap::new(),
        }
    }

    fn of_tool(&mut self, tool: &str) -> Option<(usize, &mut dyn Provider)> {
        let n = *self.by_tool.get(tool)?;
        Some((n, self.list.get_mut(n)?.as_mut()))
    }

    fn of_job(&mut self, job: JobId) -> Option<&mut dyn Provider> {
        let n = *self.by_job.get(&job)?;
        Some(self.list.get_mut(n)?.as_mut())
    }
}

/// A place of a request, for the user, by the names of now.
pub fn place_name(world: &World, place: &Spot) -> String {
    match place {
        Spot::Nowhere => String::new(),
        Spot::Folder(folder) => inventory::edit::path(&world.inventory, *folder),
        // (a new one is drawn with its name: this is where it will be)
        Spot::NewFolder { within, .. } => place_name(world, within),
        Spot::Worn(Worn::Point(point)) => outfit::place_name(world, *point).to_owned(),
        Spot::Worn(Worn::Layer(kind)) => {
            let kinds = crate::world::appearance::wearables();
            kinds.get(usize::from(*kind)).copied().unwrap_or("?").to_owned()
        }
        Spot::Worn(Worn::WhereLast) => aurora_i18n::tr!("agent-link-where-last-worn").to_owned(),
        Spot::Tag(tag) => tag.path().to_owned(),
    }
}

/// What an assistant is told of the viewer before it asks anything.
fn about(core: &Core) -> About {
    About {
        version: aurora_version::version().to_owned(),
        instructions: aurora_mcp::core::INSTRUCTIONS,
        tools: core.tools(),
    }
}

/// The same, for the relay, which has no viewer: the list depends on nothing
/// but the program.
fn about_alone() -> About {
    let mut core = Core::new(Limits::default(), Default::default(), now());
    Providers::new(all_providers(), &mut core);
    about(&core)
}

fn all_providers() -> Vec<Box<dyn Provider>> {
    vec![
        Box::new(inventory::InventoryProvider::default()),
        Box::new(outfit::OutfitProvider::default()),
        Box::new(look::LookProvider::default()),
        Box::new(tags::TagsProvider::default()),
    ]
}

/// What the last frame said of the user and their settings.
struct Around {
    attended: Attended,
    protected: HashSet<Uuid>,
    busy: bool,
    tags_on: bool,
}

impl Default for Around {
    fn default() -> Around {
        Around {
            attended: Attended::Unknown,
            protected: HashSet::new(),
            busy: false,
            // (as the setting is by default)
            tags_on: true,
        }
    }
}

/// The viewer as the rules see it, for one call.
struct Viewer<'a> {
    providers: &'a mut Providers,
    world: &'a mut World,
    around: &'a Around,
    look: &'a mut look::Desk,
    sends: &'a mut Vec<AgentCmd>,
    /// What was logged before this login.
    log: Option<&'a audit_log::AuditLog>,
}

impl Viewer<'_> {
    fn split(&mut self) -> (&mut Providers, Context<'_>) {
        let context = Context {
            world: &mut *self.world,
            protected: &self.around.protected,
            busy: self.around.busy,
            tags_on: self.around.tags_on,
            look: &mut *self.look,
            sends: &mut *self.sends,
        };
        (&mut *self.providers, context)
    }

    fn region(&self) -> Option<Region> {
        let region = self.world.regions.get(&self.world.main_region?)?;
        Some(Region {
            handle: region.handle,
            width: region.heightmap.size_x,
            height: region.heightmap.size_y,
        })
    }

    /// The parcel the user stands on, with its cells, in the region they are
    /// in. No other is read, so nothing here depends on what they selected.
    fn parcel(&self, region: Region) -> Option<CellMask> {
        Some(cells(region, &self.world.parcel.as_deref()?.bitmap))
    }
}

/// The cells of a parcel's bitmap (one bit per 4 m cell, west to east then
/// south to north, `ParcelInfo::bitmap`).
fn cells(region: Region, bitmap: &[u8]) -> CellMask {
    let mut mask = CellMask::empty(region);
    let side = (bitmap.len() * 8).isqrt();
    for (n, byte) in bitmap.iter().enumerate().filter(|(_, byte)| **byte != 0) {
        for cell in (0..8).filter(|bit| byte & (1 << bit) != 0).map(|bit| n * 8 + bit) {
            mask.insert((cell % side) as u32, (cell / side) as u32);
        }
    }
    mask
}

impl Host for Viewer<'_> {
    fn facts(&mut self) -> Facts {
        Facts {
            rlva_held: !self.world.rlva.restrictions().is_empty(),
            attended: self.around.attended,
            area: AreaState::None,
            room: None,
        }
    }

    fn place(&mut self) -> Option<Place> {
        let region = self.region()?;
        let origin = aurora_net::handle_to_origin(region.handle);
        let at = self.world.agent_global()?;
        Some(Place {
            region,
            position: [
                (at.x - f64::from(origin.0)) as f32,
                (at.y - f64::from(origin.1)) as f32,
                at.z as f32,
            ],
            parcel: self.parcel(region).unwrap_or_else(|| CellMask::empty(region)),
        })
    }

    fn land(&mut self, wanted: &CellMask) -> LandFacts {
        let region = wanted.region();
        let mut facts = LandFacts {
            allowed: CellMask::empty(region),
            denied: CellMask::empty(region),
        };
        // only what is known already, of the region the user is in
        if self.region() == Some(region)
            && let Some(parcel) = self.parcel(region)
        {
            match self.world.build_right_here() {
                BuildRight::Allowed => facts.allowed = parcel.and(wanted),
                BuildRight::Denied => facts.denied = parcel.and(wanted),
                BuildRight::Unknown => {}
            }
        }
        facts
    }

    /// No tool needs the land yet: nothing is asked, and land that is not
    /// known stays so, which refuses.
    fn ask_parcel(&mut self, _region: Region, _cell: (u32, u32), _token: LookupToken) {}

    fn resolver(&mut self) -> Box<dyn Resolver> {
        Box::new(Rules::of(self.world))
    }

    fn items_inside(&mut self, folders: &[Uuid]) -> Result<Vec<Uuid>, Refusal> {
        inventory::items_inside(&self.world.inventory, folders)
    }

    fn call(&mut self, job: JobId, call: &ApprovedCall) -> CallResult {
        let (providers, mut cx) = self.split();
        let Some((n, provider)) = providers.of_tool(call.tool()) else {
            return CallResult::Refused(Refusal::UnknownTool);
        };
        let result = provider.call(&mut cx, job, call);
        if matches!(result, CallResult::Later(_)) {
            providers.by_job.insert(job, n);
        }
        result
    }

    fn prepare(&mut self, job: JobId, call: &ApprovedCall) -> Result<Proposal, Refusal> {
        let (providers, mut cx) = self.split();
        let (n, provider) = providers.of_tool(call.tool()).ok_or(Refusal::UnknownTool)?;
        let proposal = provider.prepare(&mut cx, job, call)?;
        providers.by_job.insert(job, n);
        Ok(proposal)
    }

    fn discard(&mut self, job: JobId) {
        let (providers, mut cx) = self.split();
        if let Some(provider) = providers.of_job(job) {
            provider.discard(&mut cx, job);
        }
        providers.by_job.remove(&job);
    }

    fn apply(&mut self, job: JobId, call: &ApprovedCall) -> Applied {
        let (providers, mut cx) = self.split();
        match providers.of_job(job) {
            Some(provider) => provider.apply(&mut cx, job, call),
            None => Applied::Refused(Refusal::UnknownJob),
        }
    }

    fn step(&mut self, job: JobId, call: &ApprovedCall, tick: &mut Tick<'_>) -> Step {
        let (providers, mut cx) = self.split();
        match providers.of_job(job) {
            Some(provider) => provider.step(&mut cx, job, call, tick),
            None => Step::Failed(Refusal::UnknownJob),
        }
    }

    fn cancel(&mut self, job: JobId) {
        // kept in `by_job`: what it did can still be undone
        let (providers, mut cx) = self.split();
        if let Some(provider) = providers.of_job(job) {
            provider.cancel(&mut cx, job);
        }
    }

    fn undoable(&mut self, job: JobId) -> Option<Undoable> {
        let (providers, cx) = self.split();
        providers.of_job(job)?.undoable(&cx, job)
    }

    fn undo(&mut self, job: JobId, target: JobId) -> Applied {
        let (providers, mut cx) = self.split();
        let Some(n) = providers.by_job.get(&target).copied() else {
            return Applied::Refused(Refusal::NothingToUndo);
        };
        // the undo's own steps go to who made the change
        providers.by_job.insert(job, n);
        match providers.list.get_mut(n) {
            Some(provider) => provider.undo(&mut cx, job, target),
            None => Applied::Refused(Refusal::NothingToUndo),
        }
    }

    fn undone(&mut self, target: JobId) -> u32 {
        let left = self.providers.of_job(target).map_or(0, |provider| provider.undone(target));
        self.providers.by_job.remove(&target);
        left
    }

    fn forget(&mut self, job: JobId) {
        if let Some(provider) = self.providers.of_job(job) {
            provider.forget(job);
        }
        self.providers.by_job.remove(&job);
    }

    fn changes(&mut self, job: JobId) -> Vec<Value> {
        self.providers.of_job(job).map_or_else(Vec::new, |provider| provider.changes(job))
    }

    fn describe(&mut self, tool: &str, things: &[Value], friends_and_places: bool) -> Vec<Described> {
        let (providers, cx) = self.split();
        match providers.of_tool(tool) {
            Some((_, provider)) => provider.describe(&cx, things, friends_and_places),
            None => vec![Described::Unreadable; things.len()],
        }
    }

    fn earlier(&mut self, since: u64) -> Option<Receiver<Earlier>> {
        self.log?.changes_since(since)
    }
}

/// The rules for what is written out: the asset ids of the windows, and who
/// is the user or one of their groups.
struct Rules {
    assets: AssetIds,
    agent: Uuid,
    groups: HashSet<Uuid>,
}

impl Rules {
    fn of(world: &World) -> Rules {
        Rules {
            // never the demo's exception (every id shown): the demo shows
            // what a real session would
            assets: AssetIds::new(&world.inventory, world.local_assets.keys().copied(), false),
            agent: world.agent_id,
            groups: world.groups.groups.iter().map(|g| g.id).collect(),
        }
    }
}

impl Resolver for Rules {
    fn asset(&self, id: &Uuid) -> AssetText {
        match self.assets.id(*id) {
            AssetId::Shown(id) => AssetText::Shown(id),
            AssetId::Hidden(tag) => AssetText::Hidden(tag),
        }
    }

    fn resident(&self, id: &Uuid) -> ResidentClass {
        if *id == self.agent {
            ResidentClass::You(None)
        } else if self.groups.contains(id) {
            ResidentClass::YourGroup
        } else {
            ResidentClass::SomeoneElse
        }
    }

    fn scrub(&self, text: &str) -> String {
        self.assets.hide_in(text)
    }
}

/// `<data folder>/agent-link`: where an assistant finds the running viewers,
/// and the logs. A demo has a folder of its own in it.
pub fn folder(demo: bool) -> Option<PathBuf> {
    let root = root()?;
    Some(if demo { root.join("demo") } else { root })
}

/// The whole of it, for the uninstall list.
pub fn root() -> Option<PathBuf> {
    if let Some(root) = crate::settings::unit_test_root() {
        return Some(root.join("agent-link"));
    }
    if let Some(test) = aurora_updater::test_environment() {
        return Some(test.root.join("agent-link"));
    }
    directories::ProjectDirs::from("org", "Aurora", "AuroraViewer").map(|d| d.data_local_dir().join("agent-link"))
}

/// The link of one login. It outlives its server: turned off, what an
/// assistant changed can still be undone.
struct Link {
    core: Core,
    providers: Providers,
    /// None: turned off, nothing can connect.
    server: Option<Server>,
    log: audit_log::AuditLog,
    account: Uuid,
}

/// What the link needs of a frame.
pub struct Frame<'a> {
    /// Turned on, and disclosed.
    pub on: bool,
    pub in_world: bool,
    pub demo: bool,
    pub account: Uuid,
    pub account_name: &'a str,
    pub attended: Attended,
    /// The folders the user locked.
    pub protected: &'a HashSet<Uuid>,
    /// A change of the user's inventory or outfit waits for the server.
    pub busy: bool,
    /// Inventory tags are turned on.
    pub tags_on: bool,
    /// Whether a picture of the avatar could be taken now.
    pub look: look::Readiness,
    pub now: Now,
}

/// What the viewer tells the user, at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tip {
    /// An assistant asks to connect.
    Asks,
    Failed,
}

#[derive(Default)]
pub struct Mcp {
    link: Option<Link>,
    /// Not before this, after a failure.
    retry: Option<Instant>,
    /// The latest first; kept after a session, until the viewer closes.
    activity: VecDeque<Row>,
    outbox: Vec<AgentCmd>,
    around: Around,
    /// What the application is to draw for the assistant.
    pub look: look::Desk,
    /// The inventory changes sent that are not answered, each with the
    /// folders to read again if it is refused. The answer is taken even when
    /// the link is over.
    sent: HashMap<Uuid, Vec<Uuid>>,
}

pub fn now() -> Now {
    Now {
        instant: Instant::now(),
        unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    }
}

/// `AURORA_AGENT_LINK_PORT`: a port of one's choice instead of the
/// system's, for a test.
fn port() -> u16 {
    std::env::var("AURORA_AGENT_LINK_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|port| *port >= 1024)
        .unwrap_or(0)
}

impl Link {
    fn new(frame: &Frame<'_>) -> std::io::Result<Link> {
        let folder = folder(frame.demo).ok_or(std::io::ErrorKind::NotFound)?;
        let limits = Limits::default();
        let (log, daily) = audit_log::AuditLog::open(folder.join("log").join(frame.account.to_string()), &limits, frame.now);
        let mut core = Core::new(limits, daily, frame.now);
        let providers = Providers::new(all_providers(), &mut core);
        Ok(Link {
            core,
            providers,
            server: None,
            log,
            account: frame.account,
        })
    }

    /// Lets an assistant connect.
    fn listen(&mut self, runtime: &tokio::runtime::Handle, frame: &Frame<'_>) -> std::io::Result<()> {
        self.server = Some(Server::start(
            runtime,
            aurora_mcp_link::Config {
                folder: folder(frame.demo).ok_or(std::io::ErrorKind::NotFound)?,
                port: port(),
                account: frame.account_name.to_owned(),
                about: about(&self.core),
                times: Times::default(),
            },
        )?);
        Ok(())
    }
}

impl Mcp {
    /// Once a frame.
    pub fn update(&mut self, runtime: &tokio::runtime::Handle, world: &mut World, frame: &Frame<'_>) -> Vec<Tip> {
        let mut tips = Vec::new();
        self.around.attended = frame.attended;
        self.around.busy = frame.busy;
        self.around.tags_on = frame.tags_on;
        self.look.frame(frame.look);
        if self.around.protected != *frame.protected {
            self.around.protected.clone_from(frame.protected);
        }
        let here = frame.in_world && !frame.account.is_nil();
        if self.link.as_ref().is_some_and(|link| !here || link.account != frame.account) {
            self.stop(world, frame.now);
        }
        let on = frame.on && here;
        if !on {
            self.retry = None;
            self.turn_off(world, frame.now);
        }
        if on && !self.listening() && self.retry.is_none_or(|at| frame.now.instant >= at) {
            match self.listen(runtime, frame) {
                Ok(()) => self.retry = None,
                Err(e) => {
                    log::warn!("agent link: cannot listen: {e}");
                    // said once, not at every attempt
                    if self.retry.is_none() {
                        tips.push(Tip::Failed);
                    }
                    self.retry = Some(frame.now.instant + RETRY);
                }
            }
        }
        if let Some(link) = &mut self.link {
            let mut viewer = Viewer {
                providers: &mut link.providers,
                world,
                around: &self.around,
                look: &mut self.look,
                sends: &mut self.outbox,
                log: Some(&link.log),
            };
            pump(&mut link.core, link.server.as_mut(), &mut viewer, frame.now, &mut tips);
        }
        self.keep_records();
        tips
    }

    fn listen(&mut self, runtime: &tokio::runtime::Handle, frame: &Frame<'_>) -> std::io::Result<()> {
        let link = match &mut self.link {
            Some(link) => link,
            None => self.link.insert(Link::new(frame)?),
        };
        link.listen(runtime, frame)
    }

    /// Nothing can connect any more. What was changed can still be undone,
    /// and what was counted stays counted.
    fn turn_off(&mut self, world: &mut World, now: Now) {
        if self.listening() {
            if let Some((core, mut viewer)) = self.open(world) {
                core.close_all(&mut viewer, now);
            }
            if let Some(link) = &mut self.link {
                link.server = None;
            }
        }
    }

    /// The link is over: the user logs out or quits.
    pub fn stop(&mut self, world: &mut World, now: Now) {
        self.turn_off(world, now);
        if let Some((core, mut viewer)) = self.open(world) {
            core.close(&mut viewer, now);
        }
        self.keep_records();
        self.link = None;
        self.look = look::Desk::default();
        self.outbox.clear();
    }

    /// The rules, and the viewer as they see it.
    fn open<'a>(&'a mut self, world: &'a mut World) -> Option<(&'a mut Core, Viewer<'a>)> {
        let link = self.link.as_mut()?;
        let viewer = Viewer {
            providers: &mut link.providers,
            world,
            around: &self.around,
            look: &mut self.look,
            sends: &mut self.outbox,
            log: Some(&link.log),
        };
        Some((&mut link.core, viewer))
    }

    fn keep_records(&mut self) {
        let Some(link) = &mut self.link else { return };
        for record in link.core.take_records() {
            link.log.write(&record);
            // before it is accepted, a client asks the same thing again and
            // again: the log has them all, the window its connection
            let quiet = link.core.session().is_some_and(|s| !s.grants.accepted())
                && matches!(record.event, Logged::Called { .. } | Logged::Sent { .. });
            if !quiet && Row::is_shown(&record.event) {
                self.activity.push_front(Row::from(&record));
                self.activity.truncate(MAX_ROWS);
            }
        }
        for change in link.core.take_changes() {
            link.log.write_change(&change);
        }
        crate::ui::agent_link::keep_newest_pictures(&mut self.activity, MAX_PICTURES_SHOWN);
        link.log.keep_daily(link.core.daily());
    }

    /// What the tools want sent: `App::send_agent` takes it.
    pub fn take_commands(&mut self) -> Vec<AgentCmd> {
        std::mem::take(&mut self.outbox)
    }

    /// `request` leaves for the server; `refresh`: the folders it touches.
    pub fn sent(&mut self, request: Uuid, refresh: Vec<Uuid>) {
        self.sent.insert(request, refresh);
    }

    pub fn owns(&self, request: Uuid) -> bool {
        self.sent.contains_key(&request)
    }

    /// The answer to a change sent, which the inventory has already. Gives
    /// the folders it touched.
    pub fn edited(&mut self, request: Uuid, accepted: bool, made: Option<Uuid>) -> Vec<Uuid> {
        for provider in self.link.iter_mut().flat_map(|link| &mut link.providers.list) {
            provider.edited(request, accepted, made);
        }
        self.sent.remove(&request).unwrap_or_default()
    }

    /// What became of an outfit change sent.
    pub fn dressed(&mut self, request: Uuid, outcome: Dressed) {
        for provider in self.link.iter_mut().flat_map(|link| &mut link.providers.list) {
            provider.dressed(request, outcome);
        }
    }

    pub fn listening(&self) -> bool {
        self.link.as_ref().is_some_and(|link| link.server.is_some())
    }

    /// Whether there is anything to do at each frame.
    pub fn runs(&self) -> bool {
        self.link.is_some()
    }

    /// The things the user's Undo would put back.
    pub fn can_undo(&self) -> Option<NextUndo> {
        self.link.as_ref()?.core.can_undo()
    }

    /// Its last change can no longer be undone here: the user changed the same
    /// since.
    pub fn undo_superseded(&self) -> bool {
        self.link.as_ref().is_some_and(|link| link.core.undo_superseded())
    }

    /// The user's own Undo of what the assistant changed.
    pub fn undo(&mut self, world: &mut World, now: Now) {
        if let Some((core, mut viewer)) = self.open(world)
            && let Err(why) = core.undo_last(&mut viewer, now)
        {
            log::info!("agent link: nothing undone: {}", why.code());
        }
    }

    /// The work that runs: how much is done, of how much, and whether it
    /// waits.
    pub fn running(&self) -> Option<Progress> {
        self.link.as_ref()?.core.jobs().find_map(|(job, _, state)| match state {
            State::Running { done, total, paused } => Some(Progress {
                done: *done,
                total: *total,
                waits: paused.is_some(),
                pictures: self.look.job() == Some(job),
            }),
            _ => None,
        })
    }

    pub fn small_changes_left(&self) -> u32 {
        self.link.as_ref().map_or(0, |link| link.core.small_changes_left())
    }

    pub fn session(&self) -> Option<&aurora_mcp::session::Session> {
        self.link.as_ref()?.core.session()
    }

    /// The change that waits for the user.
    pub fn prompt(&self) -> Option<(JobId, &aurora_mcp::approval::Prompt)> {
        self.link.as_ref()?.core.prompts().next()
    }

    /// The requests that wait behind the one shown, or behind the change that
    /// runs.
    pub fn queued(&self) -> usize {
        self.link.as_ref().map_or(0, |link| link.core.queued())
    }

    pub fn activity(&self) -> &VecDeque<Row> {
        &self.activity
    }

    /// The assistants that asked while another one had the session.
    pub fn waiting(&self) -> impl Iterator<Item = Waiting<'_>> {
        self.link.iter().flat_map(|link| link.core.waiting())
    }

    /// The user accepted the request to connect of the session `id`.
    pub fn accept(&mut self, id: u64, now: Now) {
        if let Some(link) = &mut self.link {
            link.core.accept(id, now);
        }
    }

    /// The user picked one of [`Self::waiting`].
    pub fn pick(&mut self, world: &mut World, connection: ConnectionId, now: Now) {
        if let Some((core, mut viewer)) = self.open(world) {
            core.pick(&mut viewer, connection, now);
        }
    }

    pub fn choose(&mut self, choice: Choice, on: bool, now: Now) {
        if let Some(link) = &mut self.link {
            link.core.choose(choice, on, now);
        }
    }

    pub fn answer(&mut self, world: &mut World, job: JobId, approved: bool, now: Now) {
        if let Some((core, mut viewer)) = self.open(world) {
            core.answer(&mut viewer, job, approved, now);
        }
    }

    pub fn decline_all(&mut self, world: &mut World, now: Now) {
        if let Some((core, mut viewer)) = self.open(world) {
            core.decline_all(&mut viewer, now);
        }
    }

    /// The user ends the session, or refuses the connection. The assistant is
    /// told at its next call.
    pub fn disconnect(&mut self, world: &mut World, now: Now) {
        let accepted = self.session().is_some_and(|s| s.grants.accepted());
        if let Some((core, mut viewer)) = self.open(world) {
            core.end(&mut viewer, if accepted { End::Stopped } else { End::Refused }, now);
        }
    }

    /// Deletes this account's log, what the window shows of it, and what an
    /// assistant could read back of it.
    pub fn clear_log(&mut self) {
        // what happened since the last frame goes with it
        self.keep_records();
        self.activity.clear();
        if let Some(link) = &mut self.link {
            link.core.forget_changes();
            link.log.clear();
        }
    }

    pub fn log_folder(&self) -> Option<&std::path::Path> {
        self.link.as_ref().map(|link| link.log.folder())
    }
}

/// What came from the assistant, then the jobs. The jobs go on without a
/// server: the user's own undo.
fn pump(core: &mut Core, mut server: Option<&mut Server>, viewer: &mut Viewer<'_>, now: Now, tips: &mut Vec<Tip>) {
    while let Some(server) = &mut server
        && let Some(event) = server.try_event()
    {
        match event {
            Event::Opened { connection, client } => core.opened(connection, &client),
            Event::Call { cancelled, .. } if cancelled.load(Ordering::Acquire) => {}
            Event::Call {
                connection,
                request,
                tool,
                arguments,
                ..
            } => {
                let had = core.has_session(connection);
                if let Some(reply) = core.call(viewer, connection, request, &tool, arguments, now) {
                    answer(server, request, &reply);
                }
                if had {
                    // one a frame: a burst of searches in a large inventory
                    // is spread over several
                    break;
                }
                if core.has_session(connection) {
                    tips.push(Tip::Asks);
                }
            }
            Event::Cancelled { request } => core.cancel_request(request),
            Event::Closed { connection } => core.closed(viewer, connection, now),
        }
    }
    for (request, reply) in core.poll(viewer, now) {
        if let Some(server) = &mut server {
            answer(server, request, &reply);
        }
    }
}

/// An answer, its pictures beside it.
fn answer(server: &Server, request: aurora_mcp::RequestId, reply: &aurora_mcp::Reply) {
    let images = reply.pictures().iter().map(image).collect();
    server.answer(request, reply.body(), images, reply.is_error());
}

fn image(picture: &Picture) -> aurora_mcp_link::protocol::Image {
    aurora_mcp_link::protocol::Image {
        mime: Picture::MIME,
        data: picture.jpeg().to_vec(),
    }
}

#[cfg(test)]
mod tests;
