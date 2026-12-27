//! Agent Link, the viewer's side: the user's own AI assistant asks the
//! viewer things over MCP (docs/AGENT_LINK.md). Aurora's own: no reference
//! viewer has it.
//!
//! What a call may do is decided by `aurora_mcp`, how it comes in by
//! `aurora_mcp_link`. Here: the link's life (it exists only while it is
//! turned on and the user is in the world), what the rules need to know of
//! the viewer ([`Viewer`]), the tools ([`Provider`]), and the log.
//!
//! A tool never sends anything: a later one that must would hand an
//! [`AgentCmd`], the closed list of what an assistant can cause, to
//! `App::send_agent` (`app/mcp.rs`), the only way from here to the grid.

mod audit_log;
mod inventory;
mod relay;

pub use relay::relay;

use crate::ui::agent_link::Row;
use crate::world::World;
use crate::world::inventory::asset_ids::{AssetId, AssetIds};
use crate::world::land::BuildRight;
use aurora_mcp::approval::Proposal;

use aurora_mcp::audit::{End, Event as Logged};
use aurora_mcp::budget::{Limits, LookupToken};
use aurora_mcp::job::{JobId, Step, Tick};
use aurora_mcp::land::{CellMask, LandFacts, Place, Region};
use aurora_mcp::output::{AssetText, Output, ResidentClass, Resolver};
use aurora_mcp::policy::{AreaState, Attended, Facts};
use aurora_mcp::session::Choice;
use aurora_mcp::{Applied, ApprovedCall, CallResult, Core, Host, Now, Refusal, ToolSpec};
use aurora_mcp_link::{Event, Server, server::Times};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// After a listener that could not start.
const RETRY: Duration = Duration::from_secs(60);
/// The lines of the window's activity.
const MAX_ROWS: usize = 200;

/// Preferences › Privacy › AI assistant.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentLinkSettings {
    pub enabled: bool,
    /// The user read what an assistant can do and where what it reads goes.
    pub disclosed: bool,
}

/// What an assistant can make the viewer send: nothing yet. Each entry a
/// later tool adds is one named action, never a command of its choice.
#[derive(Debug)]
pub enum AgentCmd {}

/// A group of tools of one part of the viewer. The link knows none by name.
///
/// Only the core calls these, once its rules let the call through: a
/// provider reads its arguments and does the work, and checks no permission
/// of the link's own. What it answers is an [`Output`], never a text.
pub trait Provider {
    fn tools(&self) -> &'static [ToolSpec];
    /// A question.
    fn call(&mut self, world: &mut World, job: JobId, call: &ApprovedCall) -> CallResult;

    // For the tools that change something, or that last (`aurora_mcp::Host`):
    // a provider that only answers questions has none of these.
    fn prepare(&mut self, _world: &mut World, _job: JobId, _call: &ApprovedCall) -> Result<Proposal, Refusal> {
        Err(Refusal::UnknownTool)
    }
    fn discard(&mut self, _world: &mut World, _job: JobId) {}
    fn apply(&mut self, _world: &mut World, _job: JobId, _call: &ApprovedCall) -> Applied {
        Applied::Refused(Refusal::UnknownTool)
    }
    fn step(&mut self, _world: &mut World, _job: JobId, _call: &ApprovedCall, _tick: &mut Tick<'_>) -> Step {
        Step::Failed(Refusal::UnknownTool)
    }
    fn cancel(&mut self, _world: &mut World, _job: JobId) {}
    fn undo(&mut self, _world: &mut World, _job: JobId) -> Result<Output, Refusal> {
        Err(Refusal::NothingToUndo)
    }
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
                match core.register(*spec) {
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

fn all_providers() -> Vec<Box<dyn Provider>> {
    vec![Box::new(inventory::InventoryProvider)]
}

/// The viewer as the rules see it, for one call.
struct Viewer<'a> {
    providers: &'a mut Providers,
    world: &'a mut World,
}

impl Viewer<'_> {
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
            // the time since the computer was last used comes with the first
            // tool that changes something: until then it is not known, which
            // refuses such a tool
            attended: Attended::Unknown,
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

    fn call(&mut self, job: JobId, call: &ApprovedCall) -> CallResult {
        let Some((n, provider)) = self.providers.of_tool(call.tool()) else {
            return CallResult::Refused(Refusal::UnknownTool);
        };
        let result = provider.call(self.world, job, call);
        if matches!(result, CallResult::Later(_)) {
            self.providers.by_job.insert(job, n);
        }
        result
    }

    fn prepare(&mut self, job: JobId, call: &ApprovedCall) -> Result<Proposal, Refusal> {
        let (n, provider) = self.providers.of_tool(call.tool()).ok_or(Refusal::UnknownTool)?;
        let proposal = provider.prepare(self.world, job, call)?;
        self.providers.by_job.insert(job, n);
        Ok(proposal)
    }

    fn discard(&mut self, job: JobId) {
        if let Some(provider) = self.providers.of_job(job) {
            provider.discard(self.world, job);
        }
        self.providers.by_job.remove(&job);
    }

    fn apply(&mut self, job: JobId, call: &ApprovedCall) -> Applied {
        match self.providers.of_job(job) {
            Some(provider) => provider.apply(self.world, job, call),
            None => Applied::Refused(Refusal::UnknownJob),
        }
    }

    fn step(&mut self, job: JobId, call: &ApprovedCall, tick: &mut Tick<'_>) -> Step {
        match self.providers.of_job(job) {
            Some(provider) => provider.step(self.world, job, call, tick),
            None => Step::Failed(Refusal::UnknownJob),
        }
    }

    fn cancel(&mut self, job: JobId) {
        // kept in `by_job`: what it did can still be undone
        if let Some(provider) = self.providers.of_job(job) {
            provider.cancel(self.world, job);
        }
    }

    fn undo(&mut self, job: JobId) -> Result<Output, Refusal> {
        let provider = self.providers.of_job(job).ok_or(Refusal::NothingToUndo)?;
        provider.undo(self.world, job)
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

/// The link of one login.
struct Link {
    core: Core,
    providers: Providers,
    server: Server,
    log: audit_log::AuditLog,
    account: Uuid,
}

/// What the link needs of a frame.
pub struct Frame<'a> {
    /// Turned on, disclosed, and in the world.
    pub on: bool,
    pub demo: bool,
    pub account: Uuid,
    pub account_name: &'a str,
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
    fn start(runtime: &tokio::runtime::Handle, frame: &Frame<'_>) -> std::io::Result<Link> {
        let folder = folder(frame.demo).ok_or(std::io::ErrorKind::NotFound)?;
        let limits = Limits::default();
        let (log, daily) = audit_log::AuditLog::open(folder.join("log").join(frame.account.to_string()), &limits, frame.now);
        let mut core = Core::new(limits, daily, frame.now);
        let providers = Providers::new(all_providers(), &mut core);
        let server = Server::start(
            runtime,
            aurora_mcp_link::Config {
                folder,
                port: port(),
                account: frame.account_name.to_owned(),
                about: aurora_mcp_link::protocol::About {
                    version: aurora_version::version().to_owned(),
                    instructions: aurora_mcp::core::INSTRUCTIONS,
                    tools: core.tools(),
                },
                times: Times::default(),
            },
        )?;
        Ok(Link {
            core,
            providers,
            server,
            log,
            account: frame.account,
        })
    }
}

impl Mcp {
    /// Once a frame.
    pub fn update(&mut self, runtime: &tokio::runtime::Handle, world: &mut World, frame: &Frame<'_>) -> Vec<Tip> {
        let mut tips = Vec::new();
        let on = frame.on && !frame.account.is_nil();
        if self.link.as_ref().is_some_and(|link| !on || link.account != frame.account) {
            self.stop(world, frame.now);
        }
        if !on {
            self.retry = None;
            return tips;
        }
        if self.link.is_none() && self.retry.is_none_or(|at| frame.now.instant >= at) {
            match Link::start(runtime, frame) {
                Ok(link) => self.link = Some(link),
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
            link.pump(world, frame.now, &mut tips);
        }
        self.keep_records();
        tips
    }

    /// The link is over: turned off, or the user logs out or quits.
    pub fn stop(&mut self, world: &mut World, now: Now) {
        if let Some(link) = &mut self.link {
            link.end(world, End::Off, now);
            self.keep_records();
            self.link = None;
        }
    }

    fn keep_records(&mut self) {
        let Some(link) = &mut self.link else { return };
        for record in link.core.take_records() {
            link.log.write(&record);
            // before it is accepted, a client asks the same thing again and
            // again: the log has them all, the window its connection
            let quiet = link.core.session().is_some_and(|s| !s.grants.accepted())
                && matches!(record.event, Logged::Called { .. } | Logged::Sent { .. });
            if !quiet {
                self.activity.push_front(Row::from(&record));
                self.activity.truncate(MAX_ROWS);
            }
        }
        link.log.keep_daily(link.core.daily());
    }

    /// What the tools want sent: `App::send_agent` takes it.
    pub fn take_commands(&mut self) -> Vec<AgentCmd> {
        std::mem::take(&mut self.outbox)
    }

    pub fn listening(&self) -> bool {
        self.link.is_some()
    }

    pub fn session(&self) -> Option<&aurora_mcp::session::Session> {
        self.link.as_ref()?.core.session()
    }

    /// The change that waits for the user.
    pub fn prompt(&self) -> Option<(JobId, &aurora_mcp::approval::Prompt)> {
        self.link.as_ref()?.core.prompts().next()
    }

    pub fn activity(&self) -> &VecDeque<Row> {
        &self.activity
    }

    pub fn accept(&mut self, now: Now) {
        if let Some(link) = &mut self.link {
            link.core.accept(now);
        }
    }

    pub fn choose(&mut self, choice: Choice, on: bool, now: Now) {
        if let Some(link) = &mut self.link {
            link.core.choose(choice, on, now);
        }
    }

    pub fn answer(&mut self, world: &mut World, job: JobId, approved: bool, now: Now) {
        if let Some(link) = &mut self.link {
            let mut viewer = Viewer {
                providers: &mut link.providers,
                world,
            };
            link.core.answer(&mut viewer, job, approved, now);
        }
    }

    /// The user ends the session, or refuses the connection.
    pub fn disconnect(&mut self, world: &mut World, now: Now) {
        if let Some(link) = &mut self.link {
            let accepted = link.core.session().is_some_and(|s| s.grants.accepted());
            link.end(world, if accepted { End::Stopped } else { End::Refused }, now);
        }
    }

    /// Deletes this account's log, and what the window shows of it.
    pub fn clear_log(&mut self) {
        self.activity.clear();
        if let Some(link) = &self.link {
            link.log.clear();
        }
    }

    pub fn log_folder(&self) -> Option<&std::path::Path> {
        self.link.as_ref().map(|link| link.log.folder())
    }
}

impl Link {
    fn end(&mut self, world: &mut World, why: End, now: Now) {
        let mut viewer = Viewer {
            providers: &mut self.providers,
            world,
        };
        self.core.end(&mut viewer, why, now);
        self.server.disconnect();
    }

    fn pump(&mut self, world: &mut World, now: Now, tips: &mut Vec<Tip>) {
        while let Some(event) = self.server.try_event() {
            let mut viewer = Viewer {
                providers: &mut self.providers,
                world: &mut *world,
            };
            match event {
                Event::Opened { client } => {
                    // the session before it is over for the server: the
                    // event that says so came first
                    match self.core.connect(&client, now) {
                        Ok(()) => tips.push(Tip::Asks),
                        Err(_) => self.server.disconnect(),
                    }
                }
                Event::Call { cancelled, .. } if cancelled.load(Ordering::Acquire) => {}
                Event::Call {
                    request, tool, arguments, ..
                } => {
                    if let Some(reply) = self.core.call(&mut viewer, request, &tool, arguments, now) {
                        self.server.answer(request, reply.body(), reply.is_error());
                    }
                    // one a frame: a burst of searches in a large inventory
                    // is spread over several
                    break;
                }
                Event::Cancelled { request } => self.core.cancel_request(request),
                Event::Closed => self.core.end(&mut viewer, End::Disconnected, now),
            }
        }
        let mut viewer = Viewer {
            providers: &mut self.providers,
            world,
        };
        for (request, reply) in self.core.poll(&mut viewer, now) {
            self.server.answer(request, reply.body(), reply.is_error());
        }
    }
}

#[cfg(test)]
mod tests;
