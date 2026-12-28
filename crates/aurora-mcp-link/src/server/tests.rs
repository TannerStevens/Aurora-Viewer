//! The whole way, over real loopback sockets: the shim, the proofs, the
//! server, and a viewer that reads its events on another thread.

use super::*;
use crate::client::{self, Line, Link, NoLink, read_line, write_line};
use crate::demo_client::{self, Seen};
use crate::discovery::tests::Temp;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc as channel;

const SOON: Duration = Duration::from_secs(10);

struct Rig {
    temp: Temp,
    _runtime: tokio::runtime::Runtime,
    server: Server,
}

fn rig(times: Times) -> Rig {
    let temp = Temp::new();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    let server = Server::start(
        runtime.handle(),
        Config {
            folder: temp.0.clone(),
            port: 0,
            account: "Demo Resident".into(),
            about: About {
                version: "1.0".into(),
                instructions: "Hello.",
                tools: json!([{ "name": "echo" }]),
            },
            times,
        },
    )
    .expect("server");
    Rig {
        temp,
        _runtime: runtime,
        server,
    }
}

impl Rig {
    fn event(&mut self) -> Event {
        let since = Instant::now();
        while since.elapsed() < SOON {
            if let Some(event) = self.server.try_event() {
                return event;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no event");
    }

    fn link(&self) -> Link {
        let since = Instant::now();
        loop {
            // the seat of the client before is freed a moment after it left
            match client::find(&self.temp.0, None) {
                Err(NoLink::Busy) if since.elapsed() < SOON => std::thread::sleep(Duration::from_millis(10)),
                link => return link.expect("connected"),
            }
        }
    }

    fn open(&mut self) -> Link {
        let mut link = self.link();
        let reply = ask(
            &mut link,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"Test"}}}"#,
        );
        assert_eq!(reply["result"]["instructions"], "Hello.");
        assert!(matches!(self.event(), Event::Opened { client } if client == "Test"));
        link
    }
}

fn read(link: &mut Link) -> Value {
    match read_line(&mut link.reader, MAX_REPLY).expect("read") {
        Line::Text(line) => serde_json::from_str(&line).expect("json"),
        other => panic!("{other:?}"),
    }
}

fn ask(link: &mut Link, line: &str) -> Value {
    write_line(&mut link.writer, line).expect("sent");
    read(link)
}

const CALL: &str = r#"{"jsonrpc":"2.0","id":"c","method":"tools/call","params":{"name":"echo","arguments":{"a":1}}}"#;

#[test]
fn a_call_goes_to_the_viewer_and_its_answer_comes_back() {
    let mut rig = rig(Times::default());
    let mut link = rig.open();
    assert_eq!(
        ask(&mut link, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)["result"]["tools"][0]["name"],
        "echo"
    );
    write_line(&mut link.writer, CALL).expect("sent");
    let Event::Call {
        request,
        tool,
        arguments,
        cancelled,
    } = rig.event()
    else {
        panic!("not a call")
    };
    assert_eq!((tool.as_str(), arguments), ("echo", json!({"a":1})));
    assert!(!cancelled.load(Ordering::Acquire));
    rig.server.answer(request, json!({"b":2}), Vec::new(), false);
    let reply = read(&mut link);
    assert_eq!(reply["id"], "c");
    assert_eq!(reply["result"]["content"][0]["text"], r#"{"b":2}"#);
    // a second answer to the same call goes nowhere
    rig.server.answer(request, json!({"b":3}), Vec::new(), false);
    assert_eq!(ask(&mut link, r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#)["id"], 3);
}

#[test]
fn a_viewer_that_draws_no_frame_never_runs_a_call_late() {
    let mut rig = rig(Times {
        answer: Duration::from_millis(300),
        ..Times::default()
    });
    let mut link = rig.open();
    let reply = ask(&mut link, CALL);
    assert_eq!((&reply["id"], &reply["result"]["isError"]), (&json!("c"), &json!(true)));
    let Event::Call { request, cancelled, .. } = rig.event() else {
        panic!("not a call")
    };
    assert!(cancelled.load(Ordering::Acquire));
    assert!(matches!(rig.event(), Event::Cancelled { request: r } if r == request));
}

#[test]
fn a_client_that_gives_up_gets_no_answer() {
    let mut rig = rig(Times::default());
    let mut link = rig.open();
    write_line(&mut link.writer, CALL).expect("sent");
    write_line(
        &mut link.writer,
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"c"}}"#,
    )
    .expect("sent");
    let Event::Call { request, .. } = rig.event() else {
        panic!("not a call")
    };
    assert!(matches!(rig.event(), Event::Cancelled { .. }));
    rig.server.answer(request, json!({}), Vec::new(), false);
    assert_eq!(ask(&mut link, r#"{"jsonrpc":"2.0","id":9,"method":"ping"}"#)["id"], 9);
}

#[test]
fn one_assistant_at_a_time() {
    let mut rig = rig(Times::default());
    let link = rig.open();
    assert_eq!(client::find(&rig.temp.0, None).err(), Some(NoLink::Busy));
    drop(link);
    assert!(matches!(rig.event(), Event::Closed));
    // the place is free again
    let mut next = rig.open();
    // and the user can take it back
    rig.server.disconnect();
    assert!(matches!(rig.event(), Event::Closed));
    assert_eq!(read_line(&mut next.reader, MAX_REPLY).ok().unwrap_or(Line::End), Line::End);
}

/// An assistant can say nothing for hours.
#[test]
fn a_quiet_connection_stays() {
    let rig = rig(Times::default());
    let link = rig.link();
    let timeout = |stream: &std::net::TcpStream| stream.read_timeout().expect("asked");
    assert_eq!((timeout(&link.writer), timeout(link.reader.get_ref())), (None, None));
}

#[test]
fn a_stranger_gets_nothing() {
    let mut rig = rig(Times::default());
    for says in [
        "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        "{\"nonce\":\"\",\"proof\":\"\"}\n",
        CALL,
        "\n",
    ] {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", rig.server.port())).expect("connected");
        stream.set_read_timeout(Some(SOON)).expect("timeout");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let mut hello = String::new();
        reader.read_line(&mut hello).expect("hello");
        assert!(hello.contains("nonce") && !hello.contains("Demo"));
        let _ = stream.write_all(says.as_bytes());
        let _ = stream.write_all(b"\n");
        // closed, or reset, without a word
        let mut rest = Vec::new();
        let _ = reader.read_to_end(&mut rest);
        assert!(rest.is_empty());
    }
    assert!(rig.server.try_event().is_none());
    // and the user's own assistant still gets in
    rig.open();
}

#[test]
fn a_client_that_says_nothing_is_closed() {
    let mut rig = rig(Times {
        handshake: Duration::from_millis(300),
        ..Times::default()
    });
    let mut silent = rig.link();
    assert_eq!(read_line(&mut silent.reader, MAX_REPLY).ok().unwrap_or(Line::End), Line::End);
    // it never opened: the viewer hears of nothing
    assert!(rig.server.try_event().is_none());
}

#[test]
fn a_line_without_end_and_a_flood_are_closed() {
    let mut rig = rig(Times::default());
    let mut link = rig.open();
    let _ = link.writer.write_all(&vec![b'x'; MAX_MESSAGE + 20_000]);
    assert!(matches!(rig.event(), Event::Closed));

    let link = rig.open();
    let mut writer = link.writer.try_clone().expect("clone");
    let mut reader = link.reader;
    let drain = std::thread::spawn(move || {
        let mut all = Vec::new();
        let _ = reader.read_to_end(&mut all);
    });
    for _ in 0..1000 {
        if write_line(&mut writer, "{}").is_err() {
            break;
        }
    }
    assert!(matches!(rig.event(), Event::Closed));
    drain.join().expect("thread");
}

#[test]
fn the_file_goes_away_with_the_server() {
    let rig = rig(Times::default());
    let folder = rig.temp.0.clone();
    assert_eq!(discovery::list(&folder).len(), 1);
    let Rig { server, temp, .. } = rig;
    drop(server);
    assert!(discovery::list(&folder).is_empty());
    drop(temp);
}

/// What the assistant reads of its shim, line by line.
struct Sink(channel::Sender<String>);
impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let _ = self.0.send(String::from_utf8_lossy(bytes).trim_end().to_owned());
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn the_shim_relays_and_says_when_there_is_no_viewer() {
    let (mut assistant, input) = {
        // a pipe made of a socket pair: std has no other on every system
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("listener");
        let a = std::net::TcpStream::connect(listener.local_addr().expect("address")).expect("pipe");
        (a, listener.accept().expect("pipe").0)
    };
    let (out_tx, out) = channel::channel();
    let (gone_tx, gone) = channel::channel();
    let empty = Temp::new();
    let nobody = empty.0.clone();
    let mut input = BufReader::new(input);
    let next = |out: &channel::Receiver<String>| -> Value { serde_json::from_str(&out.recv_timeout(SOON).expect("a line")).expect("json") };
    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"Shim"}}}"#;

    // no viewer: the requests are answered, the notifications are not
    let mut alone = io::Cursor::new(format!(
        "{init}\n{{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}}\n{CALL}\n"
    ));
    crate::shim::run(&nobody, None, &mut alone, Sink(out_tx.clone()), || {});
    let first = next(&out);
    assert_eq!((&first["id"], first["error"]["code"].is_i64()), (&json!(1), true));
    assert_eq!(next(&out)["id"], "c");
    assert!(out.try_recv().is_err());

    let mut rig = rig(Times::default());
    let folder = rig.temp.0.clone();
    std::thread::spawn(move || {
        crate::shim::run(&folder, None, &mut input, Sink(out_tx), move || {
            let _ = gone_tx.send(());
        });
    });
    write_line(&mut assistant, init).expect("sent");
    assert_eq!(next(&out)["result"]["serverInfo"]["name"], "aurora-viewer");
    assert!(matches!(rig.event(), Event::Opened { client } if client == "Shim"));
    write_line(&mut assistant, CALL).expect("sent");
    let Event::Call { request, .. } = rig.event() else {
        panic!("not a call")
    };
    rig.server.answer(request, json!({"é":"日本"}), Vec::new(), false);
    assert_eq!(next(&out)["result"]["content"][0]["text"], r#"{"é":"日本"}"#);
    // the largest answer there is: five pictures of 600 KiB
    write_line(&mut assistant, CALL).expect("sent");
    let Event::Call { request, .. } = rig.event() else {
        panic!("not a call")
    };
    let images = (0..5u8)
        .map(|n| protocol::Image {
            mime: "image/jpeg",
            data: vec![n; 600 * 1024],
        })
        .collect();
    rig.server.answer(request, json!({}), images, false);
    let content = next(&out)["result"]["content"].clone();
    assert_eq!(content.as_array().map(Vec::len), Some(6));
    assert_eq!(content[5]["data"].as_str().map(str::len), Some(600 * 1024 * 4 / 3));
    assert!(content[5]["data"].as_str().is_some_and(|data| data.starts_with("BAQE")));
    // the user disconnects it: the shim is told and can end
    rig.server.disconnect();
    gone.recv_timeout(SOON).expect("the shim knows");
}

#[test]
fn the_demo_assistant_waits_for_the_user_then_asks() {
    let mut rig = rig(Times::default());
    let mut step = 0;
    let seen = demo_client::spawn(
        rig.temp.0.clone(),
        "Demo",
        Box::new(move |last| {
            step += 1;
            match step {
                1 => Some(("echo", json!({"n": 1}))),
                2 => Some(("echo", last["n"].clone())),
                _ => None,
            }
        }),
    );
    assert!(matches!(rig.event(), Event::Opened { .. }));
    let mut answer = |body: Value| {
        let Event::Call { request, arguments, .. } = rig.event() else {
            panic!("not a call")
        };
        rig.server.answer(request, body, Vec::new(), false);
        arguments
    };
    answer(json!({ "pending": true, "message": "wait" }));
    assert_eq!(answer(json!({ "n": 2 })), json!({"n": 1}));
    // a job is followed to its end
    assert_eq!(answer(json!({ "pending": true, "job": "j1" })), json!(2));
    assert_eq!(answer(json!({ "job": "j1", "state": "running" })), json!({ "job": "j1" }));
    assert_eq!(answer(json!({ "n": 3 })), json!({ "job": "j1" }));
    let next = || seen.recv_timeout(SOON).expect("seen");
    assert_eq!(next(), Seen::Connected(1));
    assert_eq!(next(), Seen::Waiting);
    assert!(matches!(next(), Seen::Answer { tool: "echo", .. }));
    assert!(matches!(next(), Seen::Answer { tool: "echo", .. }));
    assert!(matches!(next(), Seen::Answer { tool: "job_status", body, .. } if body == json!({"n": 3})));
    rig.server.disconnect();
    assert_eq!(next(), Seen::Closed);
}
