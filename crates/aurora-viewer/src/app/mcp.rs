//! Agent Link in the application (`mcp/`, docs/AGENT_LINK.md): its frame,
//! its windows, its demo, and the one door from an assistant to the grid.

use super::App;
use crate::mcp::{AgentCmd, Frame, Tip};
use crate::ui::agent_link::{self, Action, SessionView, View};
use crate::world::notifications::{Data, Kind};
use aurora_i18n::tr;
use std::time::{Duration, Instant};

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
}

fn demo_mode() -> Option<Demo> {
    match std::env::var("AURORA_DEMO_AGENT_LINK").ok()?.as_str() {
        "accept" => Some(Demo::Accepts),
        "listen" => Some(Demo::Listens),
        "disclose" => Some(Demo::Discloses),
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
            on: enabled && disclosed && self.in_world(),
            demo: self.demo,
            account: self.world.agent_id,
            account_name: &account_name,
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
    /// each written out here as the command it is, then [`App::send`] like
    /// the user's own. There is none yet.
    fn send_agent(&mut self, cmd: AgentCmd) {
        match cmd {}
    }

    /// A window that is hidden or minimized may draw no frame: an assistant
    /// still gets its answers.
    pub(super) fn pump_mcp_without_frames(&mut self) {
        if self.mcp.listening() && self.mcp_updated.is_none_or(|at| at.elapsed() > Duration::from_millis(500)) {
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
            client: session.client(),
            accepted: session.grants.accepted(),
            world_read: session.grants.world_read(),
            friends_and_places: session.grants.friends_and_places(),
        });
        let asks = session.as_ref().is_some_and(|s| !s.accepted) || self.mcp.prompt().is_some();
        let connected = session.is_some();
        let view = View {
            listening: self.mcp.listening(),
            session,
            prompt: self.mcp.prompt(),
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
            Action::Accept => self.mcp.accept(now),
            Action::Disconnect => self.mcp.disconnect(&mut self.world, now),
            Action::Choose(choice, on) => self.mcp.choose(choice, on, now),
            Action::Answer(job, approved) => self.mcp.answer(&mut self.world, job, approved, now),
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

    /// AURORA_DEMO_AGENT_LINK=1|accept|listen|disclose: the link in the demo,
    /// with an assistant (`aurora_mcp_link::demo_client`) that connects and
    /// reads the demo's inventory. Everything stays on 127.0.0.1.
    pub(super) fn demo_agent_link_steps(&mut self) {
        use aurora_mcp_link::demo_client::{Call, Seen, spawn};
        use serde_json::json;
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
        }
        if self.frame_count > 300
            && matches!(mode, Demo::Asks | Demo::Accepts)
            && self.agent_link_demo.is_none()
            && self.mcp.listening()
            && let Some(folder) = crate::mcp::folder(true)
        {
            let calls: Vec<Call> = vec![
                |_| ("viewer_status", json!({})),
                |_| ("inventory_folder", json!({})),
                |_| ("inventory_search", json!({ "types": ["object", "wearable"], "limit": 5 })),
                |last| ("inventory_items", json!({ "set": last["set"]["id"], "limit": 3 })),
                // one of the link's refusals, for the log
                |_| ("inventory_items", json!({ "set": "s99" })),
            ];
            self.agent_link_demo = Some(spawn(folder, "Demo assistant", calls));
        }
        let waits = self.mcp.session().is_some_and(|s| !s.grants.accepted());
        if mode == Demo::Accepts && waits && self.frame_count > 420 {
            self.mcp.accept(crate::mcp::now());
        }
        let seen: Vec<Seen> = self.agent_link_demo.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for seen in seen {
            // the demo's own data: nothing of a user is written here
            log::info!("demo agent link: {seen:?}");
        }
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
