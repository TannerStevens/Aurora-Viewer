//! The server an assistant's shim connects to, on 127.0.0.1 only.
//!
//! Every connection runs on the network runtime, never on the main thread:
//! the viewer exchanges messages with it once a frame. Each request has its
//! deadline here, so that an assistant gets an answer even from a viewer
//! that draws no frame; a call whose time is over is marked as such and the
//! viewer never runs it late. No message, of a client or of the viewer, is
//! written to the log: sizes and reasons only.

use crate::auth::{self, Challenge, Secret};
use crate::discovery::{self, Entry, Published};
use crate::protocol::{self, About, Action, Protocol};
use crate::{MAX_MESSAGE, MAX_REPLY};
use aurora_json_rpc::rpc::{self, RpcError};
use aurora_json_rpc::throttle::{Bucket, Strikes};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc, watch};

/// Connections that have not proved themselves yet, at once.
const MAX_PENDING: usize = 4;
/// Calls of a client without their answer, at once.
const MAX_IN_FLIGHT: usize = 16;
/// Messages a client may send per second, and in a burst. The budget of the
/// tool calls is the core's; this one is for the noise.
const RATE: f64 = 50.0;
const BURST: f64 = 100.0;
/// Refusals for the rate before the client is closed.
const STRIKES: u32 = 100;
/// A write that does not finish in this time: a client that does not read.
const WRITE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy)]
pub struct Times {
    /// To prove itself, then to say who it is.
    pub handshake: Duration,
    /// For the viewer to answer a call.
    pub answer: Duration,
}

impl Default for Times {
    fn default() -> Times {
        Times {
            handshake: Duration::from_secs(10),
            answer: Duration::from_secs(20),
        }
    }
}

pub struct Config {
    /// Where the file of this viewer goes (`discovery::folder`).
    pub folder: PathBuf,
    /// 0: one the system picks.
    pub port: u16,
    pub account: String,
    pub about: About,
    pub times: Times,
}

/// What the viewer reads once a frame.
#[derive(Debug, Clone)]
pub enum Event {
    /// A client proved itself and said its name.
    Opened {
        client: String,
    },
    /// Answer with [`Server::answer`].
    Call {
        request: u64,
        tool: String,
        arguments: Value,
        /// Set when nobody waits for the answer any more: do not run it.
        cancelled: Arc<AtomicBool>,
    },
    /// Nobody waits for that answer any more.
    Cancelled {
        request: u64,
    },
    Closed,
}

struct Answered {
    request: u64,
    body: Value,
    images: Vec<protocol::Image>,
    is_error: bool,
}

/// The client that has the session.
struct Current {
    answers: mpsc::UnboundedSender<Answered>,
    kill: Arc<Notify>,
}

struct Shared {
    secret: Secret,
    about: About,
    times: Times,
    events: mpsc::UnboundedSender<Event>,
    current: Mutex<Option<Current>>,
    pending: AtomicUsize,
    next_request: AtomicU64,
}

impl Shared {
    fn current(&self) -> std::sync::MutexGuard<'_, Option<Current>> {
        // a panic elsewhere never leaves it half-written: take it back
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Unbounded, but what a client can put in it is not: its calls are
    /// counted and its messages have a rate.
    fn event(&self, event: Event) {
        let _ = self.events.send(event);
    }
}

pub struct Server {
    shared: Arc<Shared>,
    events: mpsc::UnboundedReceiver<Event>,
    stop: watch::Sender<bool>,
    port: u16,
    /// Removed with the server.
    _published: Published,
}

impl Server {
    /// Listens on 127.0.0.1, then tells the user's programs where.
    pub fn start(runtime: &tokio::runtime::Handle, config: Config) -> io::Result<Server> {
        let listener = std::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, config.port)))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let listener = {
            let _entered = runtime.enter();
            // proxy-guard: a server on 127.0.0.1 for the user's own programs;
            // a proxy is for the viewer's outgoing connections
            TcpListener::from_std(listener)?
        };
        let secret = Secret::new()?;
        let pid = std::process::id();
        let published = Published::new(
            &config.folder,
            &Entry {
                port,
                pid,
                account: config.account,
                secret: secret.clone(),
            },
        )?;
        let (events_tx, events) = mpsc::unbounded_channel();
        let (stop, stopped) = watch::channel(false);
        let shared = Arc::new(Shared {
            secret,
            about: config.about,
            times: config.times,
            events: events_tx,
            current: Mutex::new(None),
            pending: AtomicUsize::new(0),
            next_request: AtomicU64::new(1),
        });
        runtime.spawn(accept_loop(listener, shared.clone(), stopped));
        let folder = config.folder;
        runtime.spawn_blocking(move || discovery::sweep(&folder, pid));
        log::info!("agent link: listening on 127.0.0.1:{port} (this computer only)");
        Ok(Server {
            shared,
            events,
            stop,
            port,
            _published: published,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The next event, without waiting.
    pub fn try_event(&mut self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    /// The answer to an [`Event::Call`], with the pictures it has. It goes
    /// nowhere once its time is over or its client gone.
    pub fn answer(&self, request: u64, body: Value, images: Vec<protocol::Image>, is_error: bool) {
        if let Some(current) = self.shared.current().as_ref() {
            let _ = current.answers.send(Answered {
                request,
                body,
                images,
                is_error,
            });
        }
    }

    /// Closes the connection of the client, if any.
    pub fn disconnect(&self) {
        if let Some(current) = self.shared.current().as_ref() {
            current.kill.notify_one();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        log::info!("agent link: stopped");
    }
}

/// The slot of a connection among those that have not proved themselves.
struct Slot(Arc<Shared>);
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.pending.fetch_sub(1, Ordering::AcqRel);
    }
}

async fn accept_loop(listener: TcpListener, shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    loop {
        let accepted = tokio::select! {
            _ = stop.changed() => break,
            accepted = listener.accept() => accepted,
        };
        let (stream, peer) = match accepted {
            Ok(accepted) => accepted,
            Err(e) => {
                // out of sockets: wait instead of spinning
                log::warn!("agent link: accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
        };
        let pending = shared.pending.fetch_add(1, Ordering::AcqRel);
        let slot = Slot(shared.clone());
        if peer.ip().is_loopback() && pending < MAX_PENDING {
            tokio::spawn(connection(stream, shared.clone(), stop.clone(), slot));
        }
    }
}

/// The lines of a socket. A read given up half-way loses nothing.
struct Lines {
    from: OwnedReadHalf,
    buffer: Vec<u8>,
    /// How much of the buffer holds no end of line.
    searched: usize,
}

impl Lines {
    /// None: closed, or more than `max` bytes without an end.
    async fn next(&mut self, max: usize) -> Option<String> {
        loop {
            if let Some(end) = self.buffer[self.searched..].iter().position(|b| *b == b'\n') {
                let mut line: Vec<u8> = self.buffer.drain(..=self.searched + end).collect();
                self.searched = 0;
                line.pop();
                return (line.len() <= max).then(|| String::from_utf8_lossy(&line).into_owned());
            }
            self.searched = self.buffer.len();
            if self.buffer.len() > max {
                return None;
            }
            let mut chunk = [0u8; 8192];
            match self.from.read(&mut chunk).await {
                Ok(0) | Err(_) => return None,
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
            }
        }
    }
}

async fn write(to: &mut OwnedWriteHalf, line: &str) -> bool {
    let mut bytes = Vec::with_capacity(line.len() + 1);
    bytes.extend_from_slice(line.as_bytes());
    bytes.push(b'\n');
    matches!(tokio::time::timeout(WRITE, to.write_all(&bytes)).await, Ok(Ok(())))
}

/// The session taken by a connection; dropped, the viewer is told and
/// another client may come.
struct Seat {
    shared: Arc<Shared>,
    opened: bool,
}

impl Seat {
    fn take(shared: &Arc<Shared>, current: Current) -> Option<Seat> {
        let mut seat = shared.current();
        if seat.is_some() {
            return None;
        }
        *seat = Some(current);
        drop(seat);
        Some(Seat {
            shared: shared.clone(),
            opened: false,
        })
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        // said before the seat is free: the next Opened comes after
        if self.opened {
            self.shared.event(Event::Closed);
        }
        *self.shared.current() = None;
    }
}

async fn connection(stream: TcpStream, shared: Arc<Shared>, mut stop: watch::Receiver<bool>, slot: Slot) {
    let _ = stream.set_nodelay(true);
    let (from, mut to) = stream.into_split();
    let mut lines = Lines {
        from,
        buffer: Vec::new(),
        searched: 0,
    };
    let (answers_tx, mut answers) = mpsc::unbounded_channel();
    let kill = Arc::new(Notify::new());
    let current = Current {
        answers: answers_tx,
        kill: kill.clone(),
    };
    let opening = tokio::time::timeout(shared.times.handshake, handshake(&shared, &mut lines, &mut to, current));
    let seat = tokio::select! {
        _ = stop.changed() => return,
        seat = opening => seat.ok().flatten(),
    };
    let Some(mut seat) = seat else { return };
    drop(slot);
    let mut client = Client {
        shared: shared.clone(),
        protocol: Protocol::default(),
        waiting: HashMap::new(),
        bucket: Bucket::new(RATE, BURST, Instant::now()),
        strikes: Strikes::new(Instant::now()),
    };
    let since = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    loop {
        let replies = tokio::select! {
            _ = stop.changed() => break,
            _ = kill.notified() => break,
            line = lines.next(MAX_MESSAGE) => {
                let Some(line) = line else { break };
                let Some(reply) = client.read(&line, &mut seat) else { break };
                reply.into_iter().collect()
            }
            // (its sender is in the seat, which this task holds)
            Some(answer) = answers.recv() => client.answered(answer).into_iter().collect(),
            _ = tick.tick() => {
                if !seat.opened && since.elapsed() > shared.times.handshake {
                    break;
                }
                client.overdue(Instant::now())
            }
        };
        let mut written = true;
        for reply in replies {
            written &= written && write(&mut to, &reply).await;
        }
        if !written {
            break;
        }
    }
    // `client` marks its calls, then `seat` tells the viewer
    drop(client);
    drop(seat);
}

/// None: not a program that read the file, or another one is connected.
async fn handshake(shared: &Arc<Shared>, lines: &mut Lines, to: &mut OwnedWriteHalf, current: Current) -> Option<Seat> {
    let challenge = Challenge::new().ok()?;
    if !write(to, &challenge.line()).await {
        return None;
    }
    let given = lines.next(auth::MAX_LINE).await?;
    // proved first: a stranger learns nothing, not even that one is connected
    challenge.answer(&shared.secret, &given, false)?;
    let seat = Seat::take(shared, current);
    let reply = challenge.answer(&shared.secret, &given, seat.is_none())?;
    if !write(to, &reply).await {
        return None;
    }
    if seat.is_none() {
        log::info!("agent link: a second assistant was refused, one is connected");
    }
    seat
}

struct Waiting {
    id: Value,
    until: Instant,
    cancelled: Arc<AtomicBool>,
}

struct Client {
    shared: Arc<Shared>,
    protocol: Protocol,
    waiting: HashMap<u64, Waiting>,
    bucket: Bucket,
    strikes: Strikes,
}

impl Client {
    /// Reads one line. None: the client is to be closed.
    fn read(&mut self, line: &str, seat: &mut Seat) -> Option<Option<String>> {
        if line.trim().is_empty() {
            return Some(None);
        }
        let now = Instant::now();
        if !self.bucket.take(now) {
            if self.strikes.add(now) > STRIKES {
                log::warn!("agent link: the assistant sent too many messages, disconnected");
                return None;
            }
            return Some(Some(rpc::error(&Value::Null, &RpcError::rate_limited())));
        }
        Some(match self.protocol.read(&self.shared.about, line) {
            Action::Nothing => None,
            Action::Reply(reply) => Some(reply),
            Action::Open { client, reply } => {
                seat.opened = true;
                self.shared.event(Event::Opened { client });
                Some(reply)
            }
            Action::Call { id, tool, arguments } => self.call(id, tool, arguments, now),
            Action::Cancel(id) => {
                let request = self.waiting.iter().find(|(_, w)| w.id == id).map(|(request, _)| *request);
                if let Some(request) = request {
                    self.give_up(request);
                }
                None
            }
        })
    }

    fn call(&mut self, id: Value, tool: String, arguments: Value, now: Instant) -> Option<String> {
        if self.waiting.values().any(|w| w.id == id) {
            return Some(rpc::error(&id, &RpcError::invalid_request("This id waits for its answer already")));
        }
        if self.waiting.len() >= MAX_IN_FLIGHT {
            return Some(rpc::error(&id, &RpcError::rate_limited()));
        }
        let request = self.shared.next_request.fetch_add(1, Ordering::Relaxed);
        let cancelled = Arc::new(AtomicBool::new(false));
        self.waiting.insert(
            request,
            Waiting {
                id,
                until: now + self.shared.times.answer,
                cancelled: cancelled.clone(),
            },
        );
        self.shared.event(Event::Call {
            request,
            tool,
            arguments,
            cancelled,
        });
        None
    }

    fn give_up(&mut self, request: u64) -> Option<Waiting> {
        let waiting = self.waiting.remove(&request)?;
        waiting.cancelled.store(true, Ordering::Release);
        self.shared.event(Event::Cancelled { request });
        Some(waiting)
    }

    fn answered(&mut self, answer: Answered) -> Option<String> {
        let waiting = self.waiting.remove(&answer.request)?;
        let text = protocol::tool_result(&waiting.id, &answer.body, &answer.images, answer.is_error);
        if text.len() > MAX_REPLY {
            log::warn!("agent link: an answer of {} bytes not sent", text.len());
            return Some(rpc::error(&waiting.id, &RpcError::internal("The answer is too large")));
        }
        Some(text)
    }

    fn overdue(&mut self, now: Instant) -> Vec<String> {
        let late: Vec<u64> = self
            .waiting
            .iter()
            .filter(|(_, w)| now >= w.until)
            .map(|(request, _)| *request)
            .collect();
        late.into_iter()
            .filter_map(|request| self.give_up(request))
            .map(|waiting| {
                let body = json!({ "message": "The viewer did not answer in time." });
                protocol::tool_result(&waiting.id, &body, &[], true)
            })
            .collect()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        for waiting in self.waiting.values() {
            waiting.cancelled.store(true, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests;
