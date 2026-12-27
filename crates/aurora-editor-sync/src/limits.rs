// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer and Firestorm sources (indra/):
//   llcorehttp/lljsonrpcws.h, newview/llscripteditorws.cpp
//     Copyright (C) 2025, Linden Research, Inc.
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from October 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! The server's bounds. The Legacy Viewer has none of these but the
//! handshake's 30 seconds (llscripteditorws.cpp, HANDSHAKE_TIMEOUT) and the
//! 120 seconds of a call (lljsonrpcws.h, REQUEST_TIMEOUT_SECONDS): its
//! frames go up to websocketpp's 32 MB, it takes any number of clients and
//! messages. Stricter here, as a server open on the user's computer must be.

pub use aurora_json_rpc::throttle::{Bucket, STRIKE_WINDOW, Strikes};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Limits {
    /// Largest message (and frame) a client may send. The core sync's
    /// messages are a few hundred bytes.
    pub max_message: usize,
    /// Clients that have proven themselves, at once.
    pub max_clients: usize,
    /// Connections still in their handshake, at once.
    pub max_pending: usize,
    /// For the HTTP upgrade itself (a client that sends its request slowly).
    pub upgrade_timeout: Duration,
    /// For the answer to `session.handshake` (Legacy: 30 s).
    pub handshake_timeout: Duration,
    /// A WebSocket ping this often.
    pub ping_interval: Duration,
    /// Closed after this long without a single frame from the client.
    pub idle_timeout: Duration,
    /// Messages a client may send per second, and in a burst.
    pub rate: f64,
    pub burst: f64,
    /// Messages refused for the rate, within [`STRIKE_WINDOW`], before the
    /// client is closed.
    pub strikes: u32,
    /// Messages waiting to be written to one client; a client that does not
    /// read is closed rather than kept in memory.
    pub outgoing_queue: usize,
    /// The bytes of those messages: a few syntax files (about 2 MB each).
    pub outgoing_bytes: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_message: 64 * 1024,
            max_clients: 4,
            max_pending: 4,
            upgrade_timeout: Duration::from_secs(5),
            handshake_timeout: Duration::from_secs(30),
            ping_interval: Duration::from_secs(30),
            idle_timeout: Duration::from_secs(75),
            rate: 20.0,
            burst: 40.0,
            strikes: 40,
            outgoing_queue: 256,
            outgoing_bytes: 16 * 1024 * 1024,
        }
    }
}
