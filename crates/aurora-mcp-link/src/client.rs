//! The client's end of the connection, for the shim and the demo's
//! assistant: finds the viewer, proves itself, then lines go both ways.
//! Blocking, for a thread of its own.

use crate::auth::{self, Answer, Verdict};
use crate::discovery::{self, Entry};
use crate::{MAX_REPLY, protocol};
use aurora_json_rpc::rpc;
use serde_json::{Value, json};
use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

/// Longer than Windows takes to say that nobody listens on a port (2 s).
const CONNECT: Duration = Duration::from_secs(4);
const HANDSHAKE: Duration = Duration::from_secs(10);

/// Why there is no connection. The words go to the assistant: they name no
/// account and no path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoLink {
    NoViewer,
    /// `--account` names none of the viewers that run.
    NoSuchAccount,
    Several,
    /// As many assistants as the viewer takes are connected.
    Busy,
    /// The viewer closed the connection while a call waited.
    Gone,
}

impl NoLink {
    /// A name that does not change, for the client.
    pub fn code(self) -> &'static str {
        match self {
            NoLink::NoViewer => "viewer_not_reachable",
            NoLink::NoSuchAccount => "no_such_account",
            NoLink::Several => "several_viewers",
            NoLink::Busy => "too_many_assistants",
            NoLink::Gone => "viewer_closed",
        }
    }
}

impl fmt::Display for NoLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            // one message: nothing tells the three apart from outside
            NoLink::NoViewer => {
                "Aurora Viewer cannot be reached. Ask the user to check three things, then call again: the viewer is running, \
\"Let my AI assistant connect\" is on in Preferences, Privacy, AI assistant, and they are logged in and in the world."
            }
            NoLink::NoSuchAccount => "No Aurora Viewer with Agent Link on is logged in with the account given by --account.",
            NoLink::Several => {
                "Several Aurora Viewers are running with Agent Link on. The user has to add --account and the account's name to the command."
            }
            NoLink::Busy => "Too many assistants are connected to Aurora Viewer. The user has to close one of them.",
            NoLink::Gone => {
                "Aurora Viewer closed the connection before it answered. The call may have been carried out or not: \
check with activity_log before you ask for a change again."
            }
        })
    }
}

/// A line of the other end.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Text(String),
    /// Past the limit: read to its end and dropped.
    TooLong,
    End,
}

/// Reads one line without ever keeping more than `max` bytes of it.
pub fn read_line(from: &mut impl BufRead, max: usize) -> io::Result<Line> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let chunk = match from.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            chunk => chunk?,
        };
        if chunk.is_empty() {
            // a last line without its end is not a whole message
            return Ok(Line::End);
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        too_long |= line.len() + part.len() > max;
        if !too_long {
            line.extend_from_slice(part);
        }
        let used = part.len() + usize::from(end.is_some());
        from.consume(used);
        if end.is_some() {
            return Ok(if too_long {
                Line::TooLong
            } else {
                Line::Text(String::from_utf8_lossy(&line).trim_end().to_owned())
            });
        }
    }
}

pub fn write_line(to: &mut impl Write, line: &str) -> io::Result<()> {
    let mut bytes = Vec::with_capacity(line.len() + 1);
    bytes.extend_from_slice(line.as_bytes());
    bytes.push(b'\n');
    to.write_all(&bytes)?;
    to.flush()
}

/// A connection both ends have proved themselves on.
#[derive(Debug)]
pub struct Link {
    pub reader: BufReader<TcpStream>,
    pub writer: TcpStream,
}

impl Link {
    /// Says who the assistant is, as MCP asks, and reads the viewer's answer
    /// to it. The relay does it in the place of a client that said it before.
    pub fn introduce(&mut self, name: &str) -> Result<(), NoLink> {
        let mut attempt = || -> io::Result<bool> {
            let hello = json!({
                "protocolVersion": protocol::VERSIONS[0],
                "capabilities": {},
                "clientInfo": { "name": name, "version": "" },
            });
            self.reader.get_ref().set_read_timeout(Some(HANDSHAKE))?;
            write_line(&mut self.writer, &rpc::request("relay", "initialize", hello))?;
            let Line::Text(reply) = read_line(&mut self.reader, MAX_REPLY)? else {
                return Ok(false);
            };
            self.reader.get_ref().set_read_timeout(None)?;
            Ok(serde_json::from_str::<Value>(&reply).is_ok_and(|reply| reply.get("result").is_some()))
        };
        if attempt().unwrap_or(false) {
            Ok(())
        } else {
            Err(NoLink::NoViewer)
        }
    }
}

fn open(port: u16) -> io::Result<TcpStream> {
    // proxy-guard: to the user's own viewer on 127.0.0.1, never through a proxy
    TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), CONNECT)
}

/// Whether the system says that nobody listens on `port`.
pub fn nobody_listens(port: u16) -> bool {
    open(port).is_err_and(|e| e.kind() == io::ErrorKind::ConnectionRefused)
}

fn connect(entry: &Entry) -> Result<Link, NoLink> {
    let attempt = || -> io::Result<Result<Link, NoLink>> {
        let mut writer = open(entry.port)?;
        writer.set_nodelay(true)?;
        writer.set_read_timeout(Some(HANDSHAKE))?;
        writer.set_write_timeout(Some(HANDSHAKE))?;
        let mut reader = BufReader::new(writer.try_clone()?);
        let Line::Text(hello) = read_line(&mut reader, auth::MAX_LINE)? else {
            return Ok(Err(NoLink::NoViewer));
        };
        let Some(answer) = Answer::to(&hello) else {
            return Ok(Err(NoLink::NoViewer));
        };
        write_line(&mut writer, &answer.line(&entry.secret))?;
        let Line::Text(last) = read_line(&mut reader, auth::MAX_LINE)? else {
            return Ok(Err(NoLink::NoViewer));
        };
        Ok(match answer.verdict(&entry.secret, &last) {
            Verdict::Accepted => {
                // Windows keeps the timeout for each handle of a socket: the one
                // that reads would still give up after ten quiet seconds
                writer.set_read_timeout(None)?;
                reader.get_ref().set_read_timeout(None)?;
                Ok(Link { reader, writer })
            }
            Verdict::Busy => Err(NoLink::Busy),
            Verdict::NotTheViewer => Err(NoLink::NoViewer),
        })
    };
    attempt().unwrap_or(Err(NoLink::NoViewer))
}

/// The one viewer the user can have meant. It never guesses between two.
fn choose(folder: &Path, account: Option<&str>) -> Result<Entry, NoLink> {
    let mut viewers: Vec<Entry> = discovery::list(folder).into_iter().map(|(_, entry)| entry).collect();
    if viewers.len() > 1 {
        viewers.retain(|entry| !nobody_listens(entry.port));
    }
    if viewers.is_empty() {
        return Err(NoLink::NoViewer);
    }
    if let Some(account) = account {
        let wanted = account.trim().to_lowercase();
        viewers.retain(|entry| entry.account.to_lowercase() == wanted);
        if viewers.is_empty() {
            return Err(NoLink::NoSuchAccount);
        }
    }
    if viewers.len() > 1 {
        return Err(NoLink::Several);
    }
    viewers.pop().ok_or(NoLink::NoViewer)
}

/// Whether there is a viewer to connect to, without connecting.
pub fn reachable(folder: &Path, account: Option<&str>) -> Result<(), NoLink> {
    let entry = choose(folder, account)?;
    if nobody_listens(entry.port) {
        Err(NoLink::NoViewer)
    } else {
        Ok(())
    }
}

/// Connects to the viewer whose file is in `folder`.
pub fn find(folder: &Path, account: Option<&str>) -> Result<Link, NoLink> {
    connect(&choose(folder, account)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Secret;
    use crate::discovery::{Published, tests::Temp};
    use std::net::TcpListener;

    #[test]
    fn lines_are_read_within_their_limit() {
        let mut input = io::Cursor::new(b"one\r\n\ntoo long a line\ntwo\nhalf".to_vec());
        let mut next = || read_line(&mut input, 5).expect("read");
        assert_eq!(next(), Line::Text("one".into()));
        assert_eq!(next(), Line::Text(String::new()));
        assert_eq!(next(), Line::TooLong);
        assert_eq!(next(), Line::Text("two".into()));
        assert_eq!(next(), Line::End);
    }

    #[test]
    fn it_never_guesses_between_two_viewers() {
        let temp = Temp::new();
        assert_eq!(choose(&temp.0, None).err(), Some(NoLink::NoViewer));
        let listeners: Vec<TcpListener> = (0..2).map(|_| TcpListener::bind(("127.0.0.1", 0)).expect("listener")).collect();
        let _files: Vec<Published> = listeners
            .iter()
            .zip(["First Resident", "Second Resident"])
            .enumerate()
            .map(|(n, (listener, account))| {
                let entry = Entry {
                    port: listener.local_addr().expect("address").port(),
                    pid: n as u32 + 1,
                    account: account.into(),
                    secret: Secret::new().expect("secret"),
                };
                Published::new(&temp.0, &entry).expect("file")
            })
            .collect();
        assert_eq!(choose(&temp.0, None).err(), Some(NoLink::Several));
        assert_eq!(choose(&temp.0, Some(" second resident ")).map(|e| e.pid).ok(), Some(2));
        assert_eq!(choose(&temp.0, Some("Third")).err(), Some(NoLink::NoSuchAccount));
    }

    #[test]
    fn a_program_on_the_port_that_is_no_viewer_is_left() {
        let temp = Temp::new();
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("listener");
        let entry = Entry {
            port: listener.local_addr().expect("address").port(),
            pid: 1,
            account: String::new(),
            secret: Secret::new().expect("secret"),
        };
        let _file = Published::new(&temp.0, &entry).expect("file");
        let other = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("client");
            write_line(&mut stream, "220 some other service").expect("written");
        });
        assert_eq!(find(&temp.0, None).err(), Some(NoLink::NoViewer));
        other.join().expect("thread");
    }
}
