//! `activity_log`: what is told of the changes, of whom, and when no more.

use super::*;
use crate::history::{By, Change, Outcome, PutBack};
use std::sync::mpsc::{Sender, channel};

/// The second the login of [`Test`] began.
const LOGIN: u64 = 900_000;

fn rows(names: &[&str]) -> Vec<Value> {
    names.iter().map(|name| json!({ "did": "moved", "what": name })).collect()
}

/// A change of an earlier login.
fn before(login: u64, job: u64, unix: u64, names: &[&str]) -> Change {
    Change {
        login,
        job: JobId(job),
        tool: "arrange".into(),
        of: "arrange".into(),
        by: By::Approved,
        outcome: Outcome::Done,
        why: None,
        count: names.len(),
        unix,
        parts: vec![Part {
            tool: "arrange".into(),
            undoes: None,
            things: rows(names),
        }],
    }
}

impl Test {
    /// With a tool of another kind, and one of a group granted apart.
    fn logging() -> Test {
        let mut t = Test::new();
        let own = |name, scope| ToolSpec {
            scope,
            ..tool(name, &[Flag::ReachesGrid], &[], &[EntityKind::Item])
        };
        t.core.register_as(own("dress", Scope::INVENTORY), "outfit").expect("sound");
        t.core.register(own("label", Scope("tags"))).expect("sound");
        t
    }

    /// A change the user approves, done at once.
    fn change(&mut self, tool: &str, names: &[&str]) -> JobId {
        let job = self.pending(tool, Test::one_item());
        self.viewer.did.insert(job, rows(names));
        assert!(self.answer(job, true));
        assert!(matches!(self.state(job), State::Done(_)));
        self.time += 1000;
        job
    }

    fn log(&mut self, arguments: Value) -> Value {
        self.time += 1000;
        self.done("activity_log", arguments)["result"].clone()
    }

    fn jobs_told(&mut self, arguments: Value) -> Vec<String> {
        let log = self.log(arguments);
        let changes = log["changes"].as_array().expect("a list");
        changes
            .iter()
            .map(|change| change["job"].as_str().expect("a job").to_owned())
            .collect()
    }

    fn files(&mut self) -> Sender<Earlier> {
        let (files, read) = channel();
        self.viewer.files = Some(read);
        files
    }
}

#[test]
fn it_reads_and_its_kinds_are_those_of_the_tools() {
    for builtin in builtin::ALL {
        assert_eq!(builtin.spec().check(), Ok(()), "{builtin:?}");
    }
    let spec = Builtin::Activity.spec();
    assert_eq!((spec.flags, spec.scope), (Flags::NONE, Scope::LINK));
    let t = Test::logging();
    let tools = t.core.tools();
    let listed = |name: &str| {
        let tool = tools.as_array().into_iter().flatten().find(|tool| tool["name"] == name);
        tool.expect("the tool").clone()
    };
    let tool = listed("activity_log");
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
    assert_eq!(
        tool["inputSchema"]["properties"]["kind"]["enum"],
        json!(["world", "inventory", "outfit", "tags"])
    );
    assert_eq!(listed("job_status")["inputSchema"]["properties"].get("kind"), None);
}

#[test]
fn it_tells_the_changes_and_nothing_that_was_read() {
    let mut t = Test::logging();
    t.done("search", json!({}));
    t.done("plain", json!({}));
    let job = t.pending("portrait", json!({}));
    t.portraits(&["front"]);
    t.answer(job, true);
    assert_eq!(t.log(json!({})), json!({ "now_unix": LOGIN + 1, "total": 0, "changes": [] }));
    let job = t.change("arrange", &["hat", "shoes"]);
    let log = t.log(json!({}));
    assert_eq!(log["total"], 1, "at once, with no file read");
    let change = &log["changes"][0];
    assert_eq!(change["job"], job.to_string());
    for (name, value) in [
        ("tool", json!("arrange")),
        ("kind", json!("inventory")),
        ("started_by", json!("asked_and_approved")),
        ("outcome", json!("done")),
        ("ended_unix", json!(LOGIN + 1)),
        ("asked_for", json!(1)),
        ("did", json!({ "moved": 2 })),
        ("things_total", json!(2)),
    ] {
        assert_eq!(change[name], value, "{name}");
    }
    assert_eq!(change["things"][0]["name"], json!({ "untrusted": "hat" }));
    // what the tool tells goes through the rules of any answer
    let text = log.to_string();
    assert!(
        !text.contains(&PROTECTED.to_string()) && !text.contains(&STRANGER.to_string()),
        "{text}"
    );
}

#[test]
fn it_is_filtered_by_kind_minutes_and_job() {
    let mut t = Test::logging();
    let old = t.change("arrange", &["hat"]).to_string();
    t.time += 10 * 60 * 1000;
    let dress = t.change("dress", &["dress"]).to_string();
    let new = t.change("arrange", &["shoes"]).to_string();
    assert_eq!(t.jobs_told(json!({})), [&*new, &*dress, &*old], "the newest first");
    assert_eq!(t.jobs_told(json!({ "minutes": 5 })), [&*new, &*dress]);
    assert_eq!(t.jobs_told(json!({ "kind": "inventory" })), [&*new, &*old]);
    assert_eq!(t.jobs_told(json!({ "kind": "outfit", "minutes": 5 })), [&*dress]);
    assert_eq!(t.jobs_told(json!({ "kind": "tags" })), [] as [&str; 0]);
    let one = t.log(json!({ "job": old }));
    assert_eq!((&one["change"]["job"], one.get("changes")), (&json!(old), None));
    // past the hour a list goes back by default, a job is still found
    t.time += 2 * 60 * 60 * 1000;
    assert_eq!(t.jobs_told(json!({})), [] as [&str; 0]);
    assert_eq!(t.log(json!({ "job": old }))["change"]["job"], json!(old));
    for (arguments, why) in [
        (json!({ "job": "j99" }), "tool_refused"),
        (json!({ "job": old, "kind": "outfit" }), "tool_refused"),
        (json!({ "job": "99" }), "unknown_job"),
        (json!({ "kind": "chat" }), "bad_arguments"),
        (json!({ "minutes": 0 }), "bad_arguments"),
        (json!({ "minutes": 43_201 }), "bad_arguments"),
        (json!({ "limit": 201 }), "bad_arguments"),
        (json!({ "since": 3 }), "bad_arguments"),
    ] {
        t.time += 1000;
        assert_eq!(t.refused("activity_log", arguments.clone()).code(), why, "{arguments}");
    }
}

#[test]
fn it_is_read_page_by_page() {
    let mut t = Test::logging();
    let names: Vec<String> = (0..120).map(|n| format!("item {n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let large = t.change("arrange", &names).to_string();
    for _ in 0..11 {
        t.change("arrange", &["hat"]);
    }
    let first = t.log(json!({}));
    assert_eq!((first["changes"].as_array().map(Vec::len), &first["total"]), (Some(10), &json!(12)));
    let last = t.log(json!({ "offset": first["next_offset"] }));
    assert_eq!(last["changes"].as_array().map(Vec::len), Some(2));
    assert_eq!(last.get("next_offset"), None);
    let told = &last["changes"][1];
    assert_eq!(told["job"], json!(large));
    assert_eq!(told["things"].as_array().map(Vec::len), Some(10));
    assert_eq!((&told["things_total"], &told["more_things"]), (&json!(120), &json!(true)));
    // all of them, by the job
    let (mut offset, mut seen) = (json!(0), Vec::new());
    while !offset.is_null() {
        let page = t.log(json!({ "job": large, "offset": offset }));
        let things = page["change"]["things"].as_array().expect("things");
        assert!(things.len() <= 50);
        seen.extend(
            things
                .iter()
                .filter_map(|thing| thing["name"]["untrusted"].as_str().map(str::to_owned)),
        );
        offset = page["next_offset"].clone();
    }
    assert_eq!(seen, names);
    // a list has 50 changes at most, whatever is asked
    for _ in 0..50 {
        t.change("arrange", &["hat"]);
    }
    assert_eq!(t.jobs_told(json!({ "limit": 200 })).len(), 50);
}

#[test]
fn a_change_that_did_not_happen_says_so() {
    let mut t = Test::logging();
    let declined = t.pending("arrange", Test::one_item());
    t.answer(declined, false);
    t.pending("arrange", Test::one_item());
    t.poll(120_000);
    let failed = t.pending("arrange", Test::one_item());
    t.viewer.did.insert(failed, rows(&["hat"]));
    t.viewer.applied.push_back(Applied::Refused(Refusal::TooManyIds));
    t.answer(failed, true);
    let cancelled = t.pending("arrange", Test::one_item());
    t.done("job_cancel", json!({ "job": cancelled.to_string() }));
    let waiting = t.pending("arrange", Test::one_item());
    let log = t.log(json!({}));
    let told: Vec<_> = log["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|change| {
            let word = |name: &str| change[name].as_str().unwrap_or_default().to_owned();
            (word("outcome"), word("started_by"), change["things_total"].clone())
        })
        .collect();
    let row = |outcome: &str, by: &str, things: i32| (outcome.to_owned(), by.to_owned(), json!(things));
    assert_eq!(
        told,
        [
            row("cancelled", "asked", 0),
            // it says what it did before it failed
            row("failed", "asked_and_approved", 1),
            row("expired", "asked", 0),
            row("declined", "asked", 0),
        ]
    );
    assert_eq!(log["changes"][1]["reason"], "too_many_ids");
    assert_eq!(
        t.refused("activity_log", json!({ "job": waiting.to_string() })).code(),
        "tool_refused",
        "job_status is for that one"
    );
}

#[test]
fn a_change_put_back_says_by_what_and_what_is_left() {
    let mut t = Test::logging();
    let first = t.change("dress", &["hat", "shoes"]);
    // the made-up viewer leaves one thing as it is, each time
    let now = t.now();
    t.viewer.did.insert(JobId(first.0 + 1), rows(&["hat"]));
    let undo = t.core.undo_last(&mut t.viewer, now).expect("something");
    let log = t.log(json!({ "kind": "outfit" }));
    let (by, of) = (&log["changes"][0], &log["changes"][1]);
    assert_eq!(
        (&by["job"], &by["started_by"]),
        (&json!(undo.to_string()), &json!("user_undo_button"))
    );
    assert_eq!((&by["tool"], &by["kind"]), (&json!("undo_last_batch"), &json!("outfit")));
    assert_eq!((&by["undoes"], &by["did"]), (&json!([first.to_string()]), &json!({ "moved": 1 })));
    assert_eq!((&of["outcome"], &of["left_as_they_are"]), (&json!("partly_undone"), &json!(1)));
    assert_eq!(of["undone_by"], json!(undo.to_string()));
    assert_eq!(of["things_total"], 2, "what it did is still told");
    assert_eq!(t.viewer.told().last().map(String::as_str), Some("describe 2 of dress"));

    // an undo that stops on its way, then one that ends
    let change = t.change("arrange", &["hat"]).to_string();
    let undo = t.pending("undo_last_batch", json!({}));
    t.viewer.did.insert(undo, rows(&["hat"]));
    t.viewer.undos.push_back(Applied::Refused(Refusal::Tool("no")));
    t.answer(undo, true);
    let told = t.log(json!({ "job": change }))["change"].clone();
    assert_eq!((&told["outcome"], told.get("left_as_they_are")), (&json!("partly_undone"), None));
    // one that did nothing leaves the change as it was told
    let change = t.change("arrange", &["hat"]).to_string();
    let undo = t.pending("undo_last_batch", json!({}));
    t.answer(undo, false);
    let log = t.log(json!({ "limit": 2 }));
    assert_eq!(
        (&log["changes"][0]["outcome"], &log["changes"][0]["kind"]),
        (&json!("declined"), &json!("inventory"))
    );
    assert_eq!(
        (&log["changes"][1]["job"], &log["changes"][1]["outcome"]),
        (&json!(change), &json!("done"))
    );
}

#[test]
fn a_change_with_nothing_left_is_undone() {
    let (mut t, files) = (Test::logging(), channel().0);
    drop::<Sender<Earlier>>(files);
    let mut undo = before(5, 3, LOGIN - 10, &["hat"]);
    (undo.tool, undo.by) = ("undo_last_batch".into(), By::User);
    undo.parts[0].undoes = Some(PutBack {
        job: JobId(2),
        left: Some(0),
    });
    // the same number at another login is another change
    let changes = vec![before(5, 2, LOGIN - 20, &["hat"]), undo, before(6, 2, LOGIN - 5, &["hat"])];
    let files = t.files();
    files
        .send(Earlier {
            changes,
            incomplete: false,
        })
        .expect("sent");
    let log = t.log(json!({}));
    let told: Vec<_> = log["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|change| (change["job"].clone(), change["outcome"].clone()))
        .collect();
    assert_eq!(
        told,
        [
            (json!("j2@6"), json!("done")),
            (json!("j3@5"), json!("done")),
            (json!("j2@5"), json!("undone")),
        ]
    );
    assert_eq!(log["changes"][2]["undone_by"], "j3@5");
}

#[test]
fn what_the_user_no_longer_shares_is_not_told() {
    let mut t = Test::logging();
    t.core.choose(Choice::FriendsAndPlaces, true, t.now());
    t.core.choose(Choice::Scope(Scope("tags")), true, t.now());
    let mixed = t.change("arrange", &["friend", "hat"]);
    let tagged = t.change("label", &["hat"]);
    let told = t.log(json!({}));
    assert_eq!(told["total"], 2);
    assert!(told.to_string().contains("friend\""));
    // shared then, hidden now
    t.core.choose(Choice::FriendsAndPlaces, false, t.now());
    t.core.choose(Choice::Scope(Scope("tags")), false, t.now());
    let told = t.log(json!({}));
    assert_eq!((&told["total"], &told["not_granted_left_out"]), (&json!(1), &json!(1)));
    let change = &told["changes"][0];
    assert_eq!(change["job"], mixed.to_string());
    assert_eq!(change["friends_and_places_left_out"], 1);
    assert_eq!(change["things"].as_array().map(Vec::len), Some(1));
    assert!(!told.to_string().contains("friend\""), "{told}");
    t.time += 1000;
    assert!(t.call("activity_log", json!({ "job": tagged.to_string() })).is_error());
}

#[test]
fn a_call_waits_for_the_files_of_earlier_logins() {
    let mut t = Test::logging();
    let now = t.change("arrange", &["hat"]).to_string();
    t.core.choose(Choice::FriendsAndPlaces, true, t.now());
    let files = t.files();
    t.viewer.told();
    assert_eq!(t.try_call("activity_log", json!({ "minutes": 60 })), None);
    assert_eq!(t.viewer.told(), [format!("read since {}", LOGIN + 1 - 3600)]);
    assert!(t.poll(100).is_empty());
    // what the user turns off meanwhile is off in the answer
    t.core.choose(Choice::FriendsAndPlaces, false, t.now());
    let written = t.core.take_changes();
    assert_eq!(written.len(), 1);
    let mut unknown = before(7, 9, LOGIN - 60, &["hat"]);
    unknown.of = "a_tool_that_went".into();
    let mut changes = vec![before(7, 1, LOGIN - 60, &["friend"]), unknown, before(7, 2, LOGIN - 9999, &["old"])];
    // the files have this login's as well: told once
    changes.extend(written);
    files
        .send(Earlier {
            changes,
            incomplete: false,
        })
        .expect("it waits");
    let mut replies = t.poll(100);
    let (_, reply) = replies.pop().expect("the answer");
    let body = reply.body();
    assert_eq!(body.get("incomplete"), None);
    let told = &body["result"];
    assert_eq!((&told["total"], &told["not_readable_left_out"]), (&json!(2), &json!(1)));
    assert_eq!(
        (&told["changes"][0]["job"], &told["changes"][1]["job"]),
        (&json!(now), &json!("j1@7"))
    );
    assert_eq!(told["changes"][1]["friends_and_places_left_out"], 1);
    // the reference it gave finds it again
    let files = t.files();
    files
        .send(Earlier {
            changes: vec![before(7, 1, LOGIN - 60, &["hat"])],
            incomplete: false,
        })
        .expect("sent");
    assert_eq!(t.log(json!({ "job": "j1@7" }))["change"]["job"], "j1@7");
    // the answer is in the log, as any other
    let sent = |record: &Record| matches!(&record.event, Event::Sent { tool, .. } if tool == "activity_log");
    assert_eq!(t.core.take_records().iter().filter(|record| sent(record)).count(), 2);
}

#[test]
fn files_that_do_not_come_leave_this_login() {
    let mut t = Test::logging();
    let now = t.change("arrange", &["hat"]).to_string();
    let held = t.files();
    assert_eq!(t.try_call("activity_log", json!({})), None);
    assert!(t.poll(9_000).is_empty());
    let (_, reply) = t.poll(1_000).pop().expect("the answer");
    let body = reply.body();
    assert_eq!((&body["incomplete"], &body["result"]["total"]), (&json!(true), &json!(1)));
    assert_eq!(body["result"]["changes"][0]["job"], json!(now));
    drop(held);
    // no reader at all
    drop(t.files());
    assert_eq!(t.done("activity_log", json!({}))["incomplete"], json!(true));
    // a call that is given up asks for nothing more, and a restriction that
    // comes while it waits refuses it
    let files = t.files();
    assert_eq!(t.try_call("activity_log", json!({})), None);
    let request = t.requests;
    t.core.cancel_request(request);
    assert!(files.send(Earlier::default()).is_err() && t.poll(100).is_empty());
    let files = t.files();
    assert_eq!(t.try_call("activity_log", json!({})), None);
    t.viewer.facts.rlva_held = true;
    files.send(Earlier::default()).expect("it waits");
    assert!(matches!(t.poll(100)[..], [(_, Reply::Refused(Refusal::RlvaHeld))]));
}

#[test]
fn a_log_that_was_deleted_tells_nothing() {
    let mut t = Test::logging();
    let job = t.change("arrange", &["hat"]).to_string();
    let files = t.files();
    assert_eq!(t.try_call("activity_log", json!({})), None, "it waits for the files");
    files
        .send(Earlier {
            changes: vec![before(7, 1, LOGIN - 60, &["friend"])],
            incomplete: false,
        })
        .expect("read before they went");
    t.core.forget_changes();
    let (_, reply) = t.poll(100).pop().expect("the answer");
    assert_eq!(reply.body()["result"]["total"], 0);
    assert!(t.core.take_changes().is_empty(), "nor is it written again");
    t.viewer.told();
    assert_eq!(t.log(json!({ "minutes": 43_200 }))["total"], 0);
    assert!(t.viewer.told().is_empty(), "there is no file to read");
    assert!(t.call("activity_log", json!({ "job": job })).is_error());
    // and it goes on
    t.change("arrange", &["hat"]);
    assert_eq!(t.log(json!({}))["total"], 1);
}

#[test]
fn what_is_kept_in_memory_is_bounded() {
    let mut t = Test::logging();
    let many = vec!["hat"; 9_000];
    let first = t.change("arrange", &many).to_string();
    t.change("arrange", &many);
    t.viewer.told();
    assert_eq!(t.log(json!({ "minutes": 1 }))["total"], 2);
    t.change("arrange", &many);
    // the oldest is in the files alone: they are read for it
    let written = t.core.take_changes();
    let files = t.files();
    files
        .send(Earlier {
            changes: written,
            incomplete: false,
        })
        .expect("sent");
    assert_eq!(t.log(json!({ "job": first }))["change"]["things_total"], 9_000);
    assert!(t.viewer.told().iter().any(|told| told.starts_with("read since")));
    // one change alone may be larger than what the log takes
    t.change("arrange", &vec!["hat"; crate::history::MAX_THINGS + 1]);
    let last = t.core.take_changes().pop().expect("a change");
    assert_eq!(last.parts[0].things.len(), crate::history::MAX_THINGS);
}

#[test]
fn a_login_that_ends_keeps_what_an_undo_did() {
    let mut t = Test::logging();
    t.change("arrange", &["hat"]);
    t.core.take_changes();
    t.viewer.undos.push_back(Applied::Later(JobSpec {
        timeout: Duration::from_secs(60),
    }));
    let now = t.now();
    let undo = t.core.undo_last(&mut t.viewer, now).expect("something");
    t.viewer.did.insert(undo, rows(&["hat"]));
    t.core.end(&mut t.viewer, End::Off, now);
    assert!(t.core.take_changes().is_empty(), "the user's own undo goes on");
    t.core.close(&mut t.viewer, now);
    let kept = t.core.take_changes();
    assert_eq!((kept.len(), kept[0].outcome, kept[0].by), (1, Outcome::Cancelled, By::User));
    assert_eq!(kept[0].parts[0].things.len(), 1);
}
