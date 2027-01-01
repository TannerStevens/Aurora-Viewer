//! Agent Link's look: pictures of the user's own avatar, alone, for the
//! assistant. Asked for every time, one angle or several at once; nothing is
//! drawn before the user accepts, and nothing changes.
//!
//! The provider only keeps the order on the [`Desk`]: the application draws
//! the pictures (`app/agent_look.rs`), one at a time, and only in a frame
//! whose rules the core has just checked again ([`Desk::next`]).

use super::{Context, Provider};
use crate::snapshot::portrait::Framing;
use aurora_mcp::approval::{Line, Proposal, Shown};
use aurora_mcp::job::{JobId, JobSpec, Step, Tick};
use aurora_mcp::output::{MAX_PICTURES, Output, Picture};
use aurora_mcp::spec::{Flag, Flags, Scope};
use aurora_mcp::{Applied, ApprovedCall, CallResult, Refusal, ToolSpec};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The time a job may run, its waits included.
const TIMEOUT: Duration = Duration::from_secs(60);
/// How long it waits for a photo or a film of the user's to end.
const PATIENCE: Duration = Duration::from_secs(15);

const ANGLES: Refusal = Refusal::BadArguments("`angles` must list one to five of front, back, left, right and face, each once.");
/// The window draws nothing.
pub const NOT_DRAWN: Refusal =
    Refusal::Tool("The viewer's window is minimized or not drawing, so no picture can be taken: the user has to bring it back.");
pub const IN_VR: Refusal = Refusal::Tool("No picture is taken while the user is in virtual reality.");
pub const LOADING: Refusal = Refusal::Tool("The user's avatar is not loaded yet: try again in a moment.");
pub const FAILED: Refusal = Refusal::Tool("The viewer could not draw the picture: try again in a moment.");
const BUSY: Refusal =
    Refusal::Tool("A photo, a film, the Avatar Studio or a teleport of the user's is under way, and goes first: try again later.");
const UNDER_WAY: Refusal = Refusal::Tool("Pictures are being taken already: wait for that job to end.");

/// The sides the avatar can be looked at from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Angle {
    Front,
    Back,
    Left,
    Right,
    Face,
}

impl Angle {
    pub const ALL: [Angle; 5] = [Angle::Front, Angle::Back, Angle::Left, Angle::Right, Angle::Face];

    pub fn name(self) -> &'static str {
        match self {
            Angle::Front => "front",
            Angle::Back => "back",
            Angle::Left => "left",
            Angle::Right => "right",
            Angle::Face => "face",
        }
    }

    fn from_name(name: &str) -> Option<Angle> {
        Angle::ALL.into_iter().find(|angle| angle.name() == name)
    }

    /// What the picture holds, and how far around the avatar the camera
    /// stands: 0 in front, and the avatar's own left at a quarter turn.
    pub fn framing(self) -> (Framing, f32) {
        use std::f32::consts::{FRAC_PI_2, PI};
        match self {
            Angle::Front => (Framing::Body, 0.0),
            Angle::Back => (Framing::Body, PI),
            Angle::Left => (Framing::Body, FRAC_PI_2),
            Angle::Right => (Framing::Body, -FRAC_PI_2),
            Angle::Face => (Framing::Face, 0.0),
        }
    }
}

// (one answer of the link holds them all)
const _: () = assert!(Angle::ALL.len() <= MAX_PICTURES);

/// Whether a picture could be taken now, as the application says at each
/// frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// A photo or something like it of the user's goes first.
    Busy,
    No(Refusal),
}

struct Order {
    job: JobId,
    angles: Vec<Angle>,
    taken: Vec<Picture>,
    failed: Option<Refusal>,
    /// The core let the job go on in this frame.
    go: bool,
    /// Since when something of the user's holds it back.
    held: Option<Instant>,
}

/// Between the provider, which has the user's approval, and the application,
/// which draws.
pub struct Desk {
    readiness: Readiness,
    order: Option<Order>,
}

impl Default for Desk {
    fn default() -> Desk {
        Desk {
            readiness: Readiness::No(NOT_DRAWN),
            order: None,
        }
    }
}

impl Desk {
    /// At each frame, before the jobs go on.
    pub(super) fn frame(&mut self, readiness: Readiness) {
        self.readiness = readiness;
        if let Some(order) = &mut self.order {
            order.go = false;
        }
    }

    /// The job whose pictures are being taken.
    pub fn job(&self) -> Option<JobId> {
        self.order.as_ref().map(|order| order.job)
    }

    /// The picture to take now. None: none is asked for, or its job waits
    /// (a restriction, the user away): nothing is drawn meanwhile.
    pub fn next(&self) -> Option<(JobId, Angle)> {
        let order = self.order.as_ref().filter(|order| order.go && order.failed.is_none())?;
        Some((order.job, *order.angles.get(order.taken.len())?))
    }

    /// The next picture of `job`, or why there is none. One of a job that is
    /// over goes nowhere.
    pub fn put(&mut self, job: JobId, picture: Result<Picture, Refusal>) {
        if let Some(order) = self.order.as_mut().filter(|order| order.job == job) {
            match picture {
                Ok(picture) => order.taken.push(picture),
                Err(why) => order.failed = Some(why),
            }
        }
    }

    fn drop_job(&mut self, job: JobId) {
        if self.job() == Some(job) {
            self.order = None;
        }
    }
}

const TOOL: ToolSpec = ToolSpec {
    name: "look_at_me",
    description: "Pictures of the user's own avatar as it is now, alone on a plain background: the outfit seen from \
the front, the back, its own left or right, or its face from close. Nobody else, nothing of the place and no HUD is \
in them. The user is asked every time, so give all the angles you need in one call; one call every 10 seconds at \
most. The pictures come once, with the first job_status that finds the job done, in the order asked.",
    schema,
    scope: Scope::INVENTORY,
    flags: Flags::of(&[Flag::SendsImage]),
    requires: &[],
    accepts: &[],
    each: None,
    folders: false,
    sets_in: None,
    unasked: false,
};

fn schema() -> Value {
    json!({ "type": "object", "properties": {
        "angles": {
            "type": "array",
            "items": { "type": "string", "enum": Angle::ALL.map(Angle::name) },
            "minItems": 1,
            "maxItems": Angle::ALL.len(),
            "uniqueItems": true,
            "description": "The sides to look from. `left` and `right` are the avatar's own.",
        },
    }, "required": ["angles"] })
}

fn angles(arguments: &Value) -> Result<Vec<Angle>, Refusal> {
    let list = arguments["angles"].as_array().ok_or(ANGLES)?;
    if list.is_empty() || list.len() > Angle::ALL.len() {
        return Err(ANGLES);
    }
    let mut angles = Vec::new();
    for name in list {
        let angle = name.as_str().and_then(Angle::from_name).ok_or(ANGLES)?;
        if angles.contains(&angle) {
            return Err(ANGLES);
        }
        angles.push(angle);
    }
    Ok(angles)
}

#[derive(Default)]
pub struct LookProvider {
    /// What the user is asked, or was.
    asked: HashMap<JobId, Vec<Angle>>,
}

impl Provider for LookProvider {
    fn tools(&self) -> Vec<ToolSpec> {
        vec![TOOL]
    }

    /// Never a question the link answers by itself: it goes through
    /// [`Self::prepare`].
    fn call(&mut self, _cx: &mut Context<'_>, _job: JobId, _call: &ApprovedCall) -> CallResult {
        CallResult::Refused(Refusal::UnknownTool)
    }

    fn prepare(&mut self, cx: &mut Context<'_>, job: JobId, call: &ApprovedCall) -> Result<Proposal, Refusal> {
        let angles = angles(call.arguments())?;
        // what is known now to fail is not asked for
        match cx.look.readiness {
            Readiness::No(why) => return Err(why),
            Readiness::Busy => return Err(BUSY),
            Readiness::Ready if cx.look.order.is_some() => return Err(UNDER_WAY),
            Readiness::Ready => {}
        }
        let lines = angles.iter().map(|angle| Line {
            label: "angle",
            value: Shown::Label(angle.name()),
        });
        let proposal = Proposal {
            lines: lines.collect(),
            count: angles.len(),
            ask: true,
            ..Proposal::default()
        };
        self.asked.insert(job, angles);
        Ok(proposal)
    }

    fn discard(&mut self, _cx: &mut Context<'_>, job: JobId) {
        self.asked.remove(&job);
    }

    fn apply(&mut self, cx: &mut Context<'_>, job: JobId, _call: &ApprovedCall) -> Applied {
        let Some(angles) = self.asked.remove(&job) else {
            return Applied::Refused(Refusal::UnknownJob);
        };
        if cx.look.order.is_some() {
            return Applied::Refused(UNDER_WAY);
        }
        cx.look.order = Some(Order {
            job,
            angles,
            taken: Vec::new(),
            failed: None,
            go: false,
            held: None,
        });
        Applied::Later(JobSpec { timeout: TIMEOUT })
    }

    fn step(&mut self, cx: &mut Context<'_>, job: JobId, _call: &ApprovedCall, tick: &mut Tick<'_>) -> Step {
        let readiness = cx.look.readiness;
        let Some(order) = cx.look.order.as_mut().filter(|order| order.job == job) else {
            return Step::Failed(Refusal::UnknownJob);
        };
        let now = tick.now().instant;
        let ended = if order.taken.len() == order.angles.len() {
            let pictures = order.taken.drain(..).map(Output::Picture).collect();
            Some(Step::Done(Output::Map(vec![("pictures", Output::List(pictures))])))
        } else if let Some(why) = order.failed {
            Some(Step::Failed(why))
        } else {
            match readiness {
                Readiness::No(why) => Some(Step::Failed(why)),
                Readiness::Busy => {
                    let since = *order.held.get_or_insert(now);
                    (now.saturating_duration_since(since) >= PATIENCE).then_some(Step::Failed(BUSY))
                }
                Readiness::Ready => {
                    order.held = None;
                    order.go = true;
                    None
                }
            }
        };
        if let Some(step) = ended {
            cx.look.order = None;
            return step;
        }
        Step::Working {
            done: order.taken.len() as u32,
            total: order.angles.len() as u32,
        }
    }

    fn cancel(&mut self, cx: &mut Context<'_>, job: JobId) {
        self.asked.remove(&job);
        cx.look.drop_job(job);
    }
}

#[cfg(test)]
mod tests;
