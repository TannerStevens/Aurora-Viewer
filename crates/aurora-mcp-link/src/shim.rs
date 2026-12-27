//! `aurora-viewer --mcp-stdio`: the small program an assistant starts. It
//! speaks MCP on its standard input and output, one message a line, and
//! relays the lines to the viewer that runs, unread. It holds no window and
//! starts no viewer. Without a viewer to connect to, it says so to whoever
//! asks and tries again at the next `initialize`, so that the viewer may be
//! started after the assistant.

use crate::client::{self, Line, NoLink, read_line, write_line};
use crate::{MAX_MESSAGE, MAX_REPLY};
use aurora_json_rpc::rpc::{self, RpcError, code};
use serde_json::Value;
use std::io::{BufRead, Write};
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Relays until `input` ends. `on_gone` runs on another thread when the
/// viewer closed the connection: this one still waits for a line then.
pub fn run(
    folder: &Path,
    account: Option<&str>,
    mut input: impl BufRead,
    output: impl Write + Send + 'static,
    on_gone: impl FnOnce() + Send + 'static,
) {
    let output = Arc::new(Mutex::new(output));
    let mut on_gone = Some(on_gone);
    let mut viewer: Option<TcpStream> = None;
    loop {
        let line = match read_line(&mut input, MAX_MESSAGE) {
            Ok(Line::Text(line)) if line.trim().is_empty() => continue,
            Ok(Line::Text(line)) => line,
            Ok(Line::TooLong) => {
                let why = RpcError {
                    code: code::MESSAGE_TOO_LARGE,
                    message: "Message too large".into(),
                };
                if !say(&output, &rpc::error(&Value::Null, &why)) {
                    break;
                }
                continue;
            }
            Ok(Line::End) | Err(_) => break,
        };
        if viewer.is_none() && asks(&line).as_deref() == Some("initialize") {
            match client::find(folder, account) {
                Ok(link) => {
                    viewer = Some(link.writer);
                    let (output, on_gone) = (output.clone(), on_gone.take());
                    std::thread::spawn(move || {
                        let mut from = link.reader;
                        while let Ok(Line::Text(line)) = read_line(&mut from, MAX_REPLY + 1024) {
                            if !say(&output, &line) {
                                break;
                            }
                        }
                        if let Some(on_gone) = on_gone {
                            on_gone();
                        }
                    });
                }
                Err(why) => {
                    if !refuse(&output, &line, why) {
                        break;
                    }
                    continue;
                }
            }
        }
        let going = match &mut viewer {
            Some(viewer) => write_line(viewer, &line).is_ok(),
            None => refuse(&output, &line, NoLink::NoViewer),
        };
        if !going {
            break;
        }
    }
    if let Some(viewer) = viewer {
        let _ = viewer.shutdown(Shutdown::Both);
    }
}

fn asks(line: &str) -> Option<String> {
    let value: Value = serde_json::from_str(line).ok()?;
    value.get("method")?.as_str().map(str::to_owned)
}

fn say<W: Write>(output: &Mutex<W>, line: &str) -> bool {
    let mut output = output.lock().unwrap_or_else(|e| e.into_inner());
    write_line(&mut *output, line).is_ok()
}

/// Answers a request nobody can take; a notification has no answer.
fn refuse<W: Write>(output: &Mutex<W>, line: &str, why: NoLink) -> bool {
    let value: Value = serde_json::from_str(line).unwrap_or_default();
    let Some(id) = value.get("id").filter(|id| id.is_string() || id.is_number()) else {
        return true;
    };
    let error = RpcError {
        code: code::SERVICE_UNAVAILABLE,
        message: why.to_string(),
    };
    say(output, &rpc::error(id, &error))
}
