//! The whole way, over real loopback sockets: the relay, the proofs, the
//! server, and a viewer that reads its events on another thread.

use super::*;
use crate::client::{self, Line, Link, NoLink, read_line, write_line};
use crate::demo_client::{self, Seen};
use crate::discovery::tests::Temp;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc as channel;

const SOON: Duration = Duration::from_secs(10);

struct Rig {
    /// (None: the test keeps the folder)
    temp: Option<Temp>,
    folder: PathBuf,
    _runtime: tokio::runtime::Runtime,
    server: Server,
}

fn about() -> About {
    About {
        version: "1.0".into(),
        instructions: "Hello.",
        tools: json!([{ "name": "echo" }]),
    }
}

fn rig(times: Times) -> Rig {
    let temp = Temp::new();
    let rig = rig_in(&temp, times);
    Rig { temp: Some(temp), ..rig }
}

fn rig_in(temp: &Temp, times: Times) -> Rig {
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
            about: about(),
            times,
        },
    )
    .expect("server");
    Rig {
        temp: None,
        folder: temp.0.clone(),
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
            // the place of the client before is freed a moment after it left
            match client::find(&self.folder, None) {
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
        assert!(matches!(self.event(), Event::Opened { client, .. } if client == "Test"));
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
        ..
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
fn a_call_that_waits_has_a_time_of_its_own() {
    let usual = Duration::from_secs(20);
    let of = |wait: Value| patience(&json!({ "job": "j1", "wait_seconds": wait }), usual).as_secs_f64();
    assert_eq!(patience(&json!({}), usual), usual);
    for short in [json!(0), json!(10), json!(-5), json!("50"), json!(null)] {
        assert_eq!(of(short.clone()), 20.0, "{short}");
    }
    assert_eq!((of(json!(30)), of(json!(50))), (35.0, 55.0));
    assert_eq!((of(json!(51)), of(json!(1e300))), (55.0, 55.0), "under the minute of the clients");

    // one that waits outlives the others
    let mut rig = rig(Times {
        answer: Duration::from_millis(300),
        ..Times::default()
    });
    let mut link = rig.open();
    let waits =
        r#"{"jsonrpc":"2.0","id":"w","method":"tools/call","params":{"name":"job_status","arguments":{"job":"j1","wait_seconds":50}}}"#;
    write_line(&mut link.writer, waits).expect("sent");
    let Event::Call { request, cancelled, .. } = rig.event() else {
        panic!("not a call")
    };
    assert_eq!(ask(&mut link, CALL)["id"], "c", "the other one is over its time");
    assert!(!cancelled.load(Ordering::Acquire));
    rig.server.answer(request, json!({ "state": "done" }), Vec::new(), false);
    assert_eq!(read(&mut link)["id"], "w");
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
fn several_assistants_are_connected_and_told_apart() {
    let mut rig = rig(Times::default());
    let mut links: Vec<Link> = (0..MAX_CONNECTIONS).map(|_| rig.open()).collect();
    assert_eq!(client::find(&rig.folder, None).err(), Some(NoLink::Busy), "but not without end");
    // each gets its own answers
    let mut from = Vec::new();
    for link in &mut links[..2] {
        write_line(&mut link.writer, CALL).expect("sent");
        let Event::Call { connection, request, .. } = rig.event() else {
            panic!("not a call")
        };
        from.push((connection, request));
    }
    assert_ne!(from[0].0, from[1].0);
    for (n, (_, request)) in from.iter().enumerate().rev() {
        rig.server.answer(*request, json!(n), Vec::new(), false);
    }
    for (n, link) in links[..2].iter_mut().enumerate() {
        assert_eq!(read(link)["result"]["content"][0]["text"], n.to_string());
    }
    // one that leaves is named, and its place is free
    drop(links.remove(1));
    assert!(matches!(rig.event(), Event::Closed { connection } if connection == from[1].0));
    rig.open();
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
    assert!(matches!(rig.event(), Event::Closed { .. }));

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
    assert!(matches!(rig.event(), Event::Closed { .. }));
    drain.join().expect("thread");
}

#[test]
fn the_file_goes_away_with_the_server() {
    let rig = rig(Times::default());
    let folder = rig.folder.clone();
    assert_eq!(discovery::list(&folder).len(), 1);
    let Rig { server, temp, .. } = rig;
    drop(server);
    assert!(discovery::list(&folder).is_empty());
    drop(temp);
}

/// What the assistant reads of its relay, line by line.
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

/// The relay on a thread of its own, and the assistant that started it.
struct Assistant {
    input: std::net::TcpStream,
    output: channel::Receiver<String>,
}

const INIT: &str =
    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"Relayed"}}}"#;

impl Assistant {
    fn start(folder: &std::path::Path) -> Assistant {
        // a pipe made of a socket pair: std has no other on every system
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("listener");
        let input = std::net::TcpStream::connect(listener.local_addr().expect("address")).expect("pipe");
        let from = BufReader::new(listener.accept().expect("pipe").0);
        let (sink, output) = channel::channel();
        let folder = folder.to_owned();
        std::thread::spawn(move || crate::shim::run(&folder, None, &about(), from, Sink(sink)));
        let mut assistant = Assistant { input, output };
        let hello = assistant.ask(INIT);
        assert_eq!(hello["result"]["serverInfo"]["name"], "aurora-viewer");
        assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
        assistant.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        assistant
    }

    fn send(&mut self, line: &str) {
        write_line(&mut self.input, line).expect("sent");
    }

    fn next(&self) -> Value {
        serde_json::from_str(&self.output.recv_timeout(SOON).expect("a line")).expect("json")
    }

    fn ask(&mut self, line: &str) -> Value {
        self.send(line);
        self.next()
    }

    fn call(&mut self, id: u64, tool: &str) {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": tool } }).to_string());
    }

    /// The words of a tool's answer, which is a result whatever it says.
    fn body(&self, id: u64, is_error: bool) -> Value {
        let reply = self.next();
        assert_eq!(
            (&reply["id"], &reply["result"]["isError"]),
            (&json!(id), &json!(is_error)),
            "{reply}"
        );
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().expect("text")).expect("json")
    }

    fn ping(&mut self) {
        let reply = self.ask(r#"{"jsonrpc":"2.0","id":"ping","method":"ping"}"#);
        assert_eq!((&reply["id"], &reply["result"]), (&json!("ping"), &json!({})));
    }
}

impl Rig {
    /// The next call, answered with `body`.
    fn serve(&mut self, body: Value, images: Vec<protocol::Image>) {
        let Event::Call { request, .. } = self.event() else {
            panic!("not a call")
        };
        self.server.answer(request, body, images, false);
    }
}

#[test]
fn a_relay_without_a_viewer_lists_the_tools_and_says_what_is_missing() {
    let empty = Temp::new();
    let mut assistant = Assistant::start(&empty.0);
    let tools = assistant.ask(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    assert_eq!(tools["result"]["tools"][0]["name"], "echo");
    assistant.call(3, "echo");
    let body = assistant.body(3, true);
    assert_eq!(body["refused"], "viewer_not_reachable");
    for what in ["is running", "Let my AI assistant connect", "in the world"] {
        assert!(body["message"].as_str().is_some_and(|text| text.contains(what)), "{body}");
    }
    assistant.call(4, "viewer_status");
    let body = assistant.body(4, false);
    assert_eq!((&body["viewer_reachable"], &body["active"]), (&json!(false), &json!(false)));
    assistant.ping();
    // and the relay leaves nothing on the disk
    assert_eq!(std::fs::read_dir(&empty.0).expect("folder").count(), 0);
}

#[test]
fn a_relay_connects_at_the_first_call_and_says_who_calls() {
    let mut rig = rig(Times::default());
    let mut assistant = Assistant::start(&rig.folder);
    assistant.ask(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    assistant.call(3, "viewer_status");
    let body = assistant.body(3, false);
    assert_eq!((&body["viewer_reachable"], &body["active"]), (&json!(true), &json!(false)));
    assert!(rig.server.try_event().is_none(), "idle, it is not even connected");

    assistant.call(4, "echo");
    assert!(matches!(rig.event(), Event::Opened { client, .. } if client == "Relayed"));
    rig.serve(json!({"é":"日本"}), Vec::new());
    assert_eq!(assistant.body(4, false), json!({"é":"日本"}));
    // connected, the viewer knows better how things stand
    assistant.call(5, "viewer_status");
    rig.serve(json!({ "active": true }), Vec::new());
    assert_eq!(assistant.body(5, false), json!({ "active": true }));
    // the largest answer there is: five pictures of 600 KiB
    assistant.call(6, "echo");
    let images = (0..5u8)
        .map(|n| protocol::Image {
            mime: "image/jpeg",
            data: vec![n; 600 * 1024],
        })
        .collect();
    rig.serve(json!({}), images);
    let content = assistant.next()["result"]["content"].clone();
    assert_eq!(content.as_array().map(Vec::len), Some(6));
    assert_eq!(content[5]["data"].as_str().map(str::len), Some(600 * 1024 * 4 / 3));
    assert!(content[5]["data"].as_str().is_some_and(|data| data.starts_with("BAQE")));
    // it goes with its assistant
    drop(assistant);
    assert!(matches!(rig.event(), Event::Closed { .. }));
}

#[test]
fn a_relay_outlives_the_viewer_and_finds_the_next_one() {
    let folder = Temp::new();
    let mut assistant = Assistant::start(&folder.0);
    assistant.call(1, "echo");
    assert_eq!(assistant.body(1, true)["refused"], "viewer_not_reachable");
    let mut id = 1;
    for _ in 0..2 {
        // started after the assistant, then started again
        let mut rig = rig_in(&folder, Times::default());
        std::thread::sleep(Duration::from_millis(1100));
        id += 1;
        assistant.call(id, "echo");
        assert!(matches!(rig.event(), Event::Opened { client, .. } if client == "Relayed"));
        rig.serve(json!({ "n": id }), Vec::new());
        assert_eq!(assistant.body(id, false), json!({ "n": id }));
        // it closes on a call: that one gets its answer
        id += 1;
        assistant.call(id, "echo");
        assert!(matches!(rig.event(), Event::Call { .. }));
        drop(rig);
        assert_eq!(assistant.body(id, true)["refused"], "viewer_closed");
        id += 1;
        assistant.call(id, "echo");
        assert_eq!(assistant.body(id, true)["refused"], "viewer_not_reachable");
    }
    assistant.ping();
}

#[test]
fn a_relay_answers_pings_while_it_looks_for_the_viewer() {
    let folder = Temp::new();
    // one that takes the connection and says nothing: the longest wait
    let mute = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("listener");
    let entry = Entry {
        port: mute.local_addr().expect("address").port(),
        pid: 1,
        account: String::new(),
        secret: Secret::new().expect("secret"),
    };
    let _file = Published::new(&folder.0, &entry).expect("file");
    let mut assistant = Assistant::start(&folder.0);
    assistant.call(7, "echo");
    let (held, _) = mute.accept().expect("it looks");
    assistant.ping();
    // a call given up meanwhile is never answered, the next one is
    assistant.send(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}}"#);
    assistant.call(8, "echo");
    assistant.ping();
    drop(held);
    assert_eq!(assistant.body(8, true)["refused"], "viewer_not_reachable");
}

#[test]
fn the_demo_assistant_waits_for_the_user_then_asks() {
    let mut rig = rig(Times::default());
    let mut step = 0;
    let seen = demo_client::spawn(
        rig.folder.clone(),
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
    let waits = |job: &str| json!({ "job": job, "wait_seconds": 10 });
    answer(json!({ "pending": true, "job": "c1", "message": "wait" }));
    assert_eq!(answer(json!({ "job": "c1", "state": "waiting_for_the_user" })), waits("c1"));
    assert_eq!(answer(json!({ "job": "c1", "state": "done" })), waits("c1"));
    assert_eq!(answer(json!({ "n": 2 })), json!({"n": 1}), "its call again");
    // a job is followed to its end
    assert_eq!(answer(json!({ "pending": true, "job": "j1" })), json!(2));
    assert_eq!(answer(json!({ "job": "j1", "state": "running" })), waits("j1"));
    assert_eq!(answer(json!({ "n": 3 })), waits("j1"));
    let next = || seen.recv_timeout(SOON).expect("seen");
    assert_eq!(next(), Seen::Connected(1));
    assert_eq!(next(), Seen::Waiting);
    assert!(matches!(next(), Seen::Answer { tool: "echo", .. }));
    assert!(matches!(next(), Seen::Answer { tool: "echo", .. }));
    assert!(matches!(next(), Seen::Answer { tool: "job_status", body, .. } if body == json!({"n": 3})));
    drop(rig);
    assert_eq!(next(), Seen::Closed);
}

#[test]
fn a_demo_assistant_in_a_hurry_does_not_follow_each_job() {
    let mut rig = rig(Times::default());
    let mut step = 0;
    let seen = demo_client::spawn_hurried(
        rig.folder.clone(),
        "Demo",
        Box::new(move |last| {
            step += 1;
            match step {
                1 => Some(("echo", json!({}))),
                2 => Some(("echo", last["job"].clone())),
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
    // but it waits for the connection, and knows when it is refused
    answer(json!({ "pending": true, "job": "c1" }));
    answer(json!({ "job": "c1", "state": "done" }));
    answer(json!({ "pending": true, "job": "j1" }));
    assert_eq!(answer(json!({ "pending": true, "job": "c2" })), json!("j1"));
    answer(json!({ "job": "c2", "state": "declined" }));
    // connected, waiting, the job, waiting again, and what that came to
    let last = seen.iter().take(5).last();
    assert!(matches!(last, Some(Seen::Answer { body, is_error: true, .. }) if body["state"] == "declined"));
}
