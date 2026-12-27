//! An assistant for the demo mode (`AURORA_DEMO_AGENT_LINK`): it does what a
//! real one does, over the same loopback connection and the same proofs, so
//! that Agent Link can be seen without one. It follows a list of calls and
//! reports what it got; it never connects anywhere but 127.0.0.1.

use crate::client::{self, Line, Link, read_line, write_line};
use crate::{MAX_REPLY, protocol};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

/// How long it waits before asking again for what is pending.
const AGAIN: Duration = Duration::from_millis(1000);
/// And for a job, which a user may read for a while.
const JOB_AGAIN: Duration = Duration::from_millis(3000);

/// The next call, from the body of the last answer: a tool, its arguments.
/// None: nothing more to ask.
pub type Script = Box<dyn FnMut(&Value) -> Option<(&'static str, Value)> + Send>;

#[derive(Debug, Clone, PartialEq)]
pub enum Seen {
    /// Connected, with this many tools.
    Connected(usize),
    /// The user has not accepted the connection yet.
    Waiting,
    Answer {
        tool: &'static str,
        body: Value,
        is_error: bool,
    },
    /// Over: disconnected, or no viewer.
    Closed,
}

/// Connects on a thread of its own, goes through `script` once accepted, and
/// stays connected until the viewer closes. A call that answers with a job is
/// followed to its end: the script gets what the job came to.
pub fn spawn(folder: PathBuf, name: &'static str, mut script: Script) -> mpsc::Receiver<Seen> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        if let Ok(link) = client::find(&folder, None) {
            let _ = follow(link, name, &mut script, &tx);
        }
        let _ = tx.send(Seen::Closed);
    });
    rx
}

fn ask(link: &mut Link, id: &mut u64, method: &str, params: Value) -> Option<Value> {
    *id += 1;
    let request = json!({ "jsonrpc": "2.0", "id": *id, "method": method, "params": params });
    write_line(&mut link.writer, &request.to_string()).ok()?;
    loop {
        let Line::Text(line) = read_line(&mut link.reader, MAX_REPLY + 1024).ok()? else {
            return None;
        };
        let reply: Value = serde_json::from_str(&line).ok()?;
        if reply.get("id").and_then(Value::as_u64) == Some(*id) {
            return reply.get("result").cloned();
        }
    }
}

fn follow(mut link: Link, name: &str, script: &mut Script, seen: &mpsc::Sender<Seen>) -> Option<()> {
    let mut id = 0;
    let hello = json!({ "protocolVersion": protocol::VERSIONS[0], "capabilities": {}, "clientInfo": { "name": name, "version": "1" } });
    ask(&mut link, &mut id, "initialize", hello)?;
    let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    write_line(&mut link.writer, &initialized.to_string()).ok()?;
    let tools = ask(&mut link, &mut id, "tools/list", json!({}))?;
    let count = tools.get("tools").and_then(Value::as_array).map_or(0, Vec::len);
    seen.send(Seen::Connected(count)).ok()?;
    let mut last = Value::Null;
    while let Some((tool, arguments)) = script(&last) {
        let (mut tool, mut arguments) = (tool, arguments);
        let mut told = false;
        last = loop {
            let result = ask(&mut link, &mut id, "tools/call", json!({ "name": tool, "arguments": arguments }))?;
            let text = result.pointer("/content/0/text").and_then(Value::as_str).unwrap_or_default();
            let body: Value = serde_json::from_str(text).unwrap_or_default();
            // pending without a job: the connection itself waits for the user
            if body.get("pending").is_some() && body.get("job").is_none() {
                if !std::mem::replace(&mut told, true) {
                    seen.send(Seen::Waiting).ok()?;
                }
                std::thread::sleep(AGAIN);
                continue;
            }
            if let Some(job) = body.get("job").filter(|_| still(&body)) {
                // a request the user reads, or work that goes on
                let follow = json!({ "job": job });
                if tool != "job_status" {
                    seen.send(answer(tool, &body, &result)).ok()?;
                    (tool, arguments) = ("job_status", follow);
                }
                std::thread::sleep(JOB_AGAIN);
                continue;
            }
            seen.send(answer(tool, &body, &result)).ok()?;
            break body;
        };
    }
    // stays until the viewer closes
    while let Ok(Line::Text(_)) = read_line(&mut link.reader, MAX_REPLY + 1024) {}
    Some(())
}

/// Whether the job of an answer is not over.
fn still(body: &Value) -> bool {
    let running = |state: &str| matches!(state, "waiting_for_the_user" | "running" | "paused");
    body.get("pending").is_some() || body.get("state").and_then(Value::as_str).is_some_and(running)
}

fn answer(tool: &'static str, body: &Value, result: &Value) -> Seen {
    Seen::Answer {
        tool,
        body: body.clone(),
        is_error: result.get("isError").and_then(Value::as_bool).unwrap_or(false),
    }
}
