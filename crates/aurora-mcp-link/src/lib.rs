//! Agent Link's transport: how the user's own AI assistant reaches the
//! viewer (docs/AGENT_LINK.md, Aurora's own: no reference viewer has one).
//!
//! The assistant starts `aurora-viewer --mcp-stdio` (`shim`), which speaks
//! MCP on its standard input and output and relays it to a viewer already
//! running. The viewer listens on 127.0.0.1 (`server`), on a port the system
//! picks, and says where in a file only the user can read (`discovery`). Both
//! ends prove they read that file before anything else is said (`auth`).
//!
//! What a tool does, and whether a call may run, is not decided here: the
//! server answers what tells nothing of the user (`initialize`, `ping`,
//! `tools/list`, in `protocol`) and hands every tool call to the viewer.

pub mod auth;
pub mod client;
pub mod demo_client;
pub mod discovery;
pub mod protocol;
pub mod server;
pub mod shim;

pub use server::{Config, Event, Server};

/// The largest message a client may send: a call that lists its ids holds a
/// few hundred of them, 39 bytes each.
pub const MAX_MESSAGE: usize = 256 * 1024;
/// The largest message the viewer sends. An answer is paged well below it, but
/// for one with pictures: the viewer bounds each so that they fit.
pub const MAX_REPLY: usize = 4 * 1024 * 1024;
