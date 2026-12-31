//! `aurora-viewer --mcp-stdio`: the small program an assistant starts, the
//! relay. It speaks MCP on its standard input and output, one message a line.
//!
//! Assistants start it with themselves, keep it idle, and start one for each
//! of their sessions. So it answers by itself all that needs no viewer
//! (`initialize`, `tools/list`, pings, and `viewer_status` as far as it
//! knows), and connects to the viewer only for a tool call. A viewer that is
//! not there, or that closes, is the answer of a call, never the end of the
//! relay: it looks again at the next call.
//!
//! It holds no window, starts no viewer, listens on nothing and writes
//! nothing on the disk.

use crate::client::{self, Line, NoLink, read_line, write_line};
use crate::protocol::{self, About, Action, Protocol};
use crate::server::MAX_IN_FLIGHT;
use crate::{MAX_MESSAGE, MAX_REPLY};
use aurora_json_rpc::rpc::{self, RpcError, code};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

/// The tool the relay answers when it has no connection.
const STATUS: &str = "viewer_status";
/// After a look for the viewer that found none, how long its answer holds.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// Relays until `input` ends. This thread never waits for the viewer: another
/// one looks for it, so that a ping is answered meanwhile.
pub fn run(folder: &Path, account: Option<&str>, about: &About, mut input: impl BufRead, output: impl Write + Send + 'static) {
    let client = Arc::new(Client {
        output: Mutex::new(output),
        waiting: Mutex::new(Vec::new()),
    });
    let (asks, asked) = mpsc::channel();
    let side = ViewerSide {
        client: client.clone(),
        folder: folder.to_owned(),
        account: account.map(str::to_owned),
        name: String::new(),
        link: None,
        links: 0,
        missed: None,
    };
    std::thread::spawn(move || side.run(&asked));
    let mut protocol = Protocol::default();
    loop {
        let line = match read_line(&mut input, MAX_MESSAGE) {
            Ok(Line::Text(line)) if line.trim().is_empty() => continue,
            Ok(Line::Text(line)) => line,
            Ok(Line::TooLong) => {
                let why = RpcError {
                    code: code::MESSAGE_TOO_LARGE,
                    message: "Message too large".into(),
                };
                if !client.say(&rpc::error(&Value::Null, &why)) {
                    break;
                }
                continue;
            }
            Ok(Line::End) | Err(_) => break,
        };
        let going = match protocol.read(about, &line) {
            Action::Nothing => true,
            Action::Reply(reply) => client.say(&reply),
            Action::Open { client: name, reply } => asks.send(Ask::Named(name)).is_ok() && client.say(&reply),
            Action::Call { id, tool, .. } => match client.wait(&id) {
                Ok(()) => {
                    let status = tool == STATUS;
                    asks.send(Ask::Call { id, line, status }).is_ok()
                }
                Err(why) => client.say(&rpc::error(&id, &why)),
            },
            // (its answer is not waited for any more, sent or not)
            Action::Cancel(id) => !client.take(&id) || asks.send(Ask::Cancel(line)).is_ok(),
        };
        if !going {
            break;
        }
    }
}

/// The assistant's end: what it reads, and the calls it has no answer to.
struct Client<W> {
    output: Mutex<W>,
    waiting: Mutex<Vec<Waiting>>,
}

struct Waiting {
    id: Value,
    /// The connection the call was sent on.
    link: Option<u64>,
}

impl<W: Write> Client<W> {
    fn waiting(&self) -> MutexGuard<'_, Vec<Waiting>> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn say(&self, line: &str) -> bool {
        let mut output = self.output.lock().unwrap_or_else(|e| e.into_inner());
        write_line(&mut *output, line).is_ok()
    }

    fn wait(&self, id: &Value) -> Result<(), RpcError> {
        let mut waiting = self.waiting();
        if waiting.iter().any(|w| w.id == *id) {
            return Err(RpcError::invalid_request("This id waits for its answer already"));
        }
        if waiting.len() >= MAX_IN_FLIGHT {
            return Err(RpcError::rate_limited());
        }
        waiting.push(Waiting {
            id: id.clone(),
            link: None,
        });
        Ok(())
    }

    /// The call goes out on the connection `link`. False: given up meanwhile.
    fn sent(&self, id: &Value, link: u64) -> bool {
        let mut waiting = self.waiting();
        let call = waiting.iter_mut().find(|w| w.id == *id);
        call.map(|call| call.link = Some(link)).is_some()
    }

    /// Whoever takes a call answers it: once, whatever happens meanwhile.
    fn take(&self, id: &Value) -> bool {
        let mut waiting = self.waiting();
        let at = waiting.iter().position(|w| w.id == *id);
        at.map(|at| waiting.swap_remove(at)).is_some()
    }

    fn refuse(&self, id: &Value, why: NoLink) {
        if self.take(id) {
            let body = json!({ "refused": why.code(), "message": why.to_string() });
            self.say(&protocol::tool_result(id, &body, &[], true));
        }
    }

    /// The connection is over: none of its calls gets an answer from it.
    fn over(&self, link: u64) {
        let left: Vec<Value> = self
            .waiting()
            .iter()
            .filter(|w| w.link == Some(link))
            .map(|w| w.id.clone())
            .collect();
        for id in left {
            self.refuse(&id, NoLink::Gone);
        }
    }
}

enum Ask {
    /// How the assistant calls itself.
    Named(String),
    Call {
        id: Value,
        line: String,
        /// It asks about the link itself.
        status: bool,
    },
    Cancel(String),
}

struct Open {
    number: u64,
    writer: TcpStream,
    /// Set before the calls left are answered ([`Client::over`]).
    over: Arc<AtomicBool>,
}

/// The viewer's end, on a thread of its own.
struct ViewerSide<W> {
    client: Arc<Client<W>>,
    folder: PathBuf,
    account: Option<String>,
    name: String,
    link: Option<Open>,
    links: u64,
    missed: Option<(Instant, NoLink)>,
}

impl<W: Write + Send + 'static> ViewerSide<W> {
    fn run(mut self, asked: &mpsc::Receiver<Ask>) {
        while let Ok(ask) = asked.recv() {
            match ask {
                Ask::Named(name) => self.name = name,
                Ask::Cancel(line) => {
                    if let Some(open) = &mut self.link {
                        let _ = write_line(&mut open.writer, &line);
                    }
                }
                Ask::Call { id, status: true, .. } if !self.connected() => self.status(&id),
                Ask::Call { id, line, .. } => self.call(&id, &line),
            }
        }
        if let Some(open) = self.link {
            let _ = open.writer.shutdown(Shutdown::Both);
        }
    }

    fn connected(&mut self) -> bool {
        self.link.take_if(|open| open.over.load(Ordering::Acquire));
        self.link.is_some()
    }

    /// What is known without a connection. It makes none: asking how things
    /// stand brings no request to the user.
    fn status(&mut self, id: &Value) {
        let found = self
            .recent_miss()
            .map_or_else(|| client::reachable(&self.folder, self.account.as_deref()), Err);
        let message = match found {
            Ok(()) => "The viewer runs. This assistant is not connected to it: its first call of another tool asks the user.".to_owned(),
            Err(why) => {
                self.missed = Some((Instant::now(), why));
                why.to_string()
            }
        };
        let body = json!({ "viewer_reachable": found.is_ok(), "active": false, "message": message });
        if self.client.take(id) {
            self.client.say(&protocol::tool_result(id, &body, &[], false));
        }
    }

    fn call(&mut self, id: &Value, line: &str) {
        let client = self.client.clone();
        let open = match self.open() {
            Ok(open) => open,
            Err(why) => return client.refuse(id, why),
        };
        if !client.sent(id, open.number) {
            return;
        }
        let written = write_line(&mut open.writer, line).is_ok();
        // it may have closed before the call was marked as its own
        if !written || open.over.load(Ordering::Acquire) {
            let _ = open.writer.shutdown(Shutdown::Both);
            client.refuse(id, NoLink::Gone);
            self.link = None;
        }
    }

    fn recent_miss(&self) -> Option<NoLink> {
        self.missed.filter(|(at, _)| at.elapsed() < LOOK_AGAIN).map(|(_, why)| why)
    }

    /// The connection, made now if there is none.
    fn open(&mut self) -> Result<&mut Open, NoLink> {
        if !self.connected() {
            if let Some(why) = self.recent_miss() {
                return Err(why);
            }
            let found = client::find(&self.folder, self.account.as_deref()).and_then(|mut link| {
                link.introduce(&self.name)?;
                Ok(link)
            });
            let link = found.inspect_err(|why| self.missed = Some((Instant::now(), *why)))?;
            self.links += 1;
            let (number, over) = (self.links, Arc::new(AtomicBool::new(false)));
            let (client, ended) = (self.client.clone(), over.clone());
            std::thread::spawn(move || listen(&client, number, link.reader, &ended));
            self.link = Some(Open {
                number,
                writer: link.writer,
                over,
            });
        }
        self.link.as_mut().ok_or(NoLink::NoViewer)
    }
}

/// Hands the viewer's answers to the assistant, until the viewer closes.
fn listen<W: Write>(client: &Client<W>, number: u64, mut from: BufReader<TcpStream>, over: &AtomicBool) {
    while let Ok(Line::Text(line)) = read_line(&mut from, MAX_REPLY + 1024) {
        if client.take(&protocol::id_of(&line)) && !client.say(&line) {
            break;
        }
    }
    let _ = from.get_ref().shutdown(Shutdown::Both);
    over.store(true, Ordering::Release);
    client.over(number);
}
