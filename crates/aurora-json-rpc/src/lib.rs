//! What the servers of this computer share (the external editor sync, Agent
//! Link): the JSON-RPC 2.0 messages, how often a client may knock, and the
//! files only the user can read. No socket, no knowledge of the viewer.

pub mod private_files;
pub mod rpc;
pub mod throttle;
