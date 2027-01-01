use super::*;
use aurora_mcp::approval::Kind;
use aurora_mcp::diff::{Delta, Holds, Thing, Worn, by_place};

const SIZE: Vec2 = Vec2::new(1280.0, 800.0);

struct Screen {
    ctx: egui::Context,
    ui: AgentLinkUi,
    open: bool,
    time: f64,
    start: Instant,
}

impl Screen {
    fn new() -> Screen {
        let ctx = egui::Context::default();
        crate::theme::Theme::default().apply(&ctx, 1.0);
        Screen {
            ctx,
            ui: AgentLinkUi::default(),
            open: true,
            time: 0.0,
            start: Instant::now(),
        }
    }

    /// One frame, `after` seconds later.
    fn frame(&mut self, view: &View<'_>, after: f64, events: Vec<egui::Event>) -> (Option<Action>, egui::FullOutput) {
        self.time += after;
        let now = self.start + Duration::from_secs_f64(self.time);
        let p = crate::theme::Theme::default().palette();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut action = None;
        let output = self.ctx.run_ui(input, |ui| {
            action = self.ui.show(ui.ctx(), &p, &mut self.open, view, now);
        });
        (action, crate::ui::login::test_output(output))
    }

    fn at(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos + egui::vec2(3.0, 5.0)),
                egui::Shape::Vec(shapes) => shapes.iter().rev().find_map(|s| find(s, label)),
                _ => None,
            }
        }
        output.shapes.iter().rev().find_map(|s| find(&s.shape, label))
    }

    /// Every text drawn, from the top to the bottom.
    fn texts(output: &egui::FullOutput) -> Vec<String> {
        fn all(shape: &egui::Shape, texts: &mut Vec<(egui::Pos2, String)>) {
            match shape {
                egui::Shape::Text(t) => texts.push((t.pos, t.galley.text().to_owned())),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| all(s, texts)),
                _ => {}
            }
        }
        let mut texts = Vec::new();
        output.shapes.iter().for_each(|s| all(&s.shape, &mut texts));
        texts.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
        texts.into_iter().map(|(_, text)| text).collect()
    }

    fn click(&mut self, view: &View<'_>, at: egui::Pos2) -> Option<Action> {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(view, 0.01, vec![egui::Event::PointerMoved(at)]);
        self.frame(view, 0.01, vec![button(true)]);
        self.frame(view, 0.01, vec![button(false)]).0
    }

    fn key(&mut self, view: &View<'_>, key: egui::Key) -> Option<Action> {
        let event = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let (first, _) = self.frame(view, 0.01, vec![event(true)]);
        first.or(self.frame(view, 0.01, vec![event(false)]).0)
    }
}

fn asking(activity: &VecDeque<Row>) -> View<'_> {
    View {
        listening: true,
        session: Some(SessionView {
            id: 1,
            number: 1,
            since: 0,
            client: "Some program",
            accepted: false,
            world_read: false,
            friends_and_places: false,
            small_changes: false,
            small_changes_left: 25,
        }),
        waiting: Vec::new(),
        prompt: None,
        running: None,
        queued: 0,
        undo: None,
        undo_superseded: false,
        names: &|id| format!("Thing {}", id.as_u128()),
        places: &|mut place| {
            while let Place::NewFolder { within, .. } = place {
                place = within;
            }
            match place {
                Place::Folder(id) => format!("Folder {}", id.as_u128()),
                Place::Worn(Worn::Point(n) | Worn::Layer(n)) => format!("Point {n}"),
                other => format!("{other:?}"),
            }
        },
        activity,
    }
}

#[test]
fn a_connection_is_accepted_with_a_click_that_comes_after_the_request() {
    let activity = VecDeque::new();
    let view = asking(&activity);
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 0.05, vec![]);
    let allow = Screen::at(&output, tr!("agent-link-allow")).expect("the button is drawn");
    assert_eq!(screen.click(&view, allow), None, "the click was already on its way");
    screen.frame(&view, 1.0, vec![]);
    assert_eq!(screen.click(&view, allow), Some(Action::Accept(1)));
}

#[test]
fn no_key_accepts_anything() {
    let activity = VecDeque::new();
    let view = asking(&activity);
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    screen.frame(&view, 1.0, vec![]);
    // through every widget the keyboard can reach, with the keys that press
    for _ in 0..12 {
        for key in [egui::Key::Tab, egui::Key::Space, egui::Key::Enter] {
            let action = screen.key(&view, key);
            assert_ne!(action, Some(Action::Accept(1)), "{key:?}");
        }
    }
}

#[test]
fn another_request_or_another_opening_waits_again() {
    let mut ui = AgentLinkUi::default();
    let start = Instant::now();
    let later = |ms| start + Duration::from_millis(ms);
    let settled = |ui: &mut AgentLinkUi, asked, now| ui.moment(asked, now).settled;
    assert!(!settled(&mut ui, Some(Asked::Connection(1)), start));
    assert!(!settled(&mut ui, Some(Asked::Connection(1)), later(600)));
    assert!(settled(&mut ui, Some(Asked::Connection(1)), later(700)));
    let job = Asked::Job(job());
    assert!(!settled(&mut ui, Some(job), later(701)));
    assert!(settled(&mut ui, Some(job), later(1500)));
    assert!(!settled(&mut ui, None, later(1501)));
    assert!(!settled(&mut ui, Some(job), later(1502)));
    // one request to connect in the place of another: the longer wait
    let (first, second) = (Asked::Connection(2), Asked::Connection(3));
    assert!(!settled(&mut ui, Some(first), later(5000)));
    assert!(settled(&mut ui, Some(first), later(5700)));
    assert!(!settled(&mut ui, Some(second), later(5701)));
    assert!(!settled(&mut ui, Some(second), later(7100)));
    assert!(settled(&mut ui, Some(second), later(7201)));
}

fn other(connection: ConnectionId, picked: bool) -> Waiting<'static> {
    Waiting {
        connection,
        client: "code",
        number: connection as u32,
        since: 0,
        picked,
    }
}

/// The middle of the button of each waiting assistant, from the top.
fn use_buttons(output: &egui::FullOutput) -> Vec<egui::Pos2> {
    fn all(shape: &egui::Shape, at: &mut Vec<egui::Pos2>) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == tr!("agent-link-use-this") => at.push(t.pos + egui::vec2(3.0, 5.0)),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| all(s, at)),
            _ => {}
        }
    }
    let mut at = Vec::new();
    output.shapes.iter().for_each(|s| all(&s.shape, &mut at));
    at.sort_by(|a, b| a.y.total_cmp(&b.y));
    at
}

#[test]
fn the_waiting_assistants_are_listed_and_one_click_uses_one() {
    let activity = VecDeque::new();
    let prompt = gathered(12, 2);
    let with = |base: View<'_>| -> Vec<Option<Action>> {
        let view = View {
            waiting: vec![other(2, false), other(3, false)],
            ..base
        };
        let mut screen = Screen::new();
        screen.frame(&view, 0.0, vec![]);
        let (_, output) = screen.frame(&view, 0.01, vec![]);
        let texts = Screen::texts(&output);
        // the assistant's words, quoted, and the viewer's own mark
        assert_eq!(count_of(&texts, &tr!("agent-link-quoted", text = "code")), 2, "{texts:?}");
        for number in [2, 3] {
            assert_eq!(count_of(&texts, &numbered(number, 0)), 1, "{texts:?}");
        }
        let at = use_buttons(&output);
        assert_eq!(at.len(), 2);
        assert_eq!(screen.click(&view, at[1]), None, "just drawn");
        screen.frame(&view, 2.0, vec![]);
        at.iter().map(|at| screen.click(&view, *at)).collect()
    };
    let both = [Some(Action::Use(2)), Some(Action::Use(3))];
    assert_eq!(with(accepted_view(&activity)), both);
    // beside a request to connect, a request, and with nobody connected
    assert_eq!(with(asking(&activity)), both);
    let asked = View {
        prompt: Some((job(), &prompt)),
        ..accepted_view(&activity)
    };
    assert_eq!(with(asked), both);
    let nobody = View {
        session: None,
        ..asking(&activity)
    };
    assert_eq!(with(nobody), both);
}

#[test]
fn a_list_that_changes_under_the_pointer_takes_no_click() {
    let activity = VecDeque::new();
    let view = |waiting| View {
        waiting,
        ..accepted_view(&activity)
    };
    let (three, two) = (
        view(vec![other(2, false), other(3, false), other(4, false)]),
        view(vec![other(3, false), other(4, false)]),
    );
    let mut screen = Screen::new();
    screen.frame(&three, 0.0, vec![]);
    let (_, output) = screen.frame(&three, 1.0, vec![]);
    let first = use_buttons(&output)[0];
    screen.frame(&two, 0.01, vec![]);
    assert_eq!(screen.click(&two, first), None, "another one stands there now");
    screen.frame(&two, 1.0, vec![]);
    assert_eq!(screen.click(&two, first), Some(Action::Use(3)));
    // the one picked says that it waits, and takes no other click
    let picked = view(vec![other(3, true), other(4, false)]);
    let (_, output) = screen.frame(&picked, 1.0, vec![]);
    assert!(Screen::at(&output, tr!("agent-link-use-waits")).is_some());
    assert_eq!(screen.click(&picked, first), None);
}

#[test]
fn an_assistant_that_takes_over_by_itself_gets_no_click_meant_for_the_other() {
    let activity = VecDeque::new();
    let mut next = accepted_view(&activity);
    if let Some(session) = &mut next.session {
        session.id = 2;
    }
    let before = accepted_view(&activity);
    let mut screen = Screen::new();
    screen.frame(&before, 0.0, vec![]);
    let (_, output) = screen.frame(&before, 1.0, vec![]);
    let switch = Screen::at(&output, tr!("agent-link-small-changes")).expect("drawn");
    screen.frame(&next, 0.01, vec![]);
    assert_eq!(screen.click(&next, switch), None);
    screen.frame(&next, 1.0, vec![]);
    assert_eq!(screen.click(&next, switch), Some(Action::Choose(Choice::SmallChanges, true)));
}

fn job() -> JobId {
    JobId(1)
}

fn prompt(quoted: &str, characters: usize) -> Prompt {
    Prompt {
        tool: "a_tool",
        kind: Kind::Batch,
        irreversible: false,
        action: "",
        count: 12,
        given: Some(20),
        diff: Vec::new(),
        places: Vec::new(),
        tags: Vec::new(),
        sources: Vec::new(),
        lines: vec![Line {
            label: "tag",
            value: Shown::FromAssistant {
                quoted: quoted.into(),
                characters,
            },
        }],
        query: Vec::new(),
        ids: None,
        in_place: None,
        words: vec![quoted.into()],
        cost: 12,
    }
}

#[test]
fn the_assistants_words_are_quoted_and_said_to_be_cut() {
    let activity = VecDeque::new();
    for (characters, cut) in [(6, false), (300, true)] {
        let prompt = prompt("summer", characters);
        let view = View {
            prompt: Some((job(), &prompt)),
            session: Some(SessionView {
                id: 1,
                number: 1,
                since: 0,
                client: "Some program",
                accepted: true,
                world_read: false,
                friends_and_places: false,
                small_changes: false,
                small_changes_left: 25,
            }),
            ..asking(&activity)
        };
        let mut screen = Screen::new();
        screen.frame(&view, 0.0, vec![]);
        let (_, output) = screen.frame(&view, 1.0, vec![]);
        assert!(Screen::at(&output, tr!("agent-link-chosen-by-assistant")).is_some());
        assert!(Screen::at(&output, &tr!("agent-link-quoted", text = "summer")).is_some());
        let longer = tr!("agent-link-quoted-longer", count = characters as i64);
        assert_eq!(Screen::at(&output, &longer).is_some(), cut);
        let approve = Screen::at(&output, tr!("agent-link-approve")).expect("the button is drawn");
        assert_eq!(screen.click(&view, approve), Some(Action::Answer(job(), true)));
    }
}

#[test]
fn the_request_says_what_is_left_out() {
    let activity = VecDeque::new();
    let prompt = prompt("summer", 6);
    let view = View {
        prompt: Some((job(), &prompt)),
        ..accepted_view(&activity)
    };
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    assert!(Screen::at(&output, &tr!("agent-link-change-things", count = 12)).is_some());
    assert!(Screen::at(&output, &tr!("agent-link-change-given", count = 20)).is_some());
    // and nothing else is there to click by mistake
    assert!(Screen::at(&output, tr!("agent-link-small-changes")).is_none());
}

#[test]
fn a_look_names_its_angles_and_shows_what_was_sent() {
    let picture = |name| {
        let thumbnail = Thumbnail {
            width: 2,
            height: 2,
            rgba: vec![128; 16].into(),
        };
        Picture::new(name, (2, 2), vec![1], thumbnail).expect("a picture")
    };
    let sent = |unix, names: &[&'static str]| {
        Row::from(&Record {
            unix,
            event: Event::Sent {
                tool: "look_at_me".into(),
                body: "{}".into(),
                pictures: names.iter().map(|name| picture(name)).collect(),
            },
        })
    };
    let mut activity = VecDeque::from([sent(2, &["left"]), sent(1, &["front", "back"])]);
    let angle = |name| Line {
        label: "angle",
        value: Shown::Label(name),
    };
    let prompt = Prompt {
        tool: "look_at_me",
        kind: Kind::Look,
        irreversible: false,
        action: "",
        count: 2,
        given: None,
        diff: Vec::new(),
        places: Vec::new(),
        tags: Vec::new(),
        sources: Vec::new(),
        lines: vec![angle("right"), angle("face")],
        query: Vec::new(),
        ids: None,
        in_place: None,
        words: Vec::new(),
        cost: 0,
    };
    let view = View {
        prompt: Some((job(), &prompt)),
        ..accepted_view(&activity)
    };
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    for text in [
        tr!("agent-link-look"),
        tr!("agent-link-look-count", count = 2).as_str(),
        tr!("agent-link-look-rules"),
        tr!("agent-link-value-right"),
        tr!("agent-link-value-face"),
        // the last one sent, in the activity (those before are further down)
        tr!("agent-link-value-left"),
    ] {
        assert!(Screen::at(&output, text).is_some(), "{text}");
    }
    let approve = Screen::at(&output, tr!("agent-link-approve")).expect("the button is drawn");
    assert_eq!(screen.click(&view, approve), Some(Action::Answer(job(), true)));
    // the oldest pictures leave the window, their rows stay
    keep_newest_pictures(&mut activity, 2);
    let left: Vec<usize> = activity.iter().map(|row| row.pictures.len()).collect();
    assert_eq!(left, [1, 1]);
}

/// A request that does `action`, made of this diff.
fn change(action: &'static str, diff: Vec<Delta>) -> Prompt {
    Prompt {
        action,
        count: diff.iter().filter(|delta| !delta.along).count(),
        given: None,
        places: by_place(&diff, &[]),
        diff,
        lines: Vec::new(),
        ..prompt("", 0)
    }
}

fn folder(n: u128) -> Place {
    Place::Folder(Uuid::from_u128(n))
}

fn new_folder(name: Shown) -> Place {
    Place::NewFolder {
        name,
        within: Box::new(folder(900)),
    }
}

/// `count` things that go from a folder to another place.
fn moves(count: u128, to: &Place) -> Vec<Delta> {
    (1..=count)
        .map(|n| Delta::own(Uuid::from_u128(n), folder(800), to.clone()))
        .collect()
}

fn along(mut delta: Delta) -> Delta {
    delta.along = true;
    delta
}

/// What the request reads, up to its buttons.
fn read(prompt: &Prompt) -> Vec<String> {
    let activity = VecDeque::new();
    let view = View {
        prompt: Some((job(), prompt)),
        ..accepted_view(&activity)
    };
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    let texts = Screen::texts(&output);
    let title = texts.iter().position(|text| text == tr!("agent-link-title")).expect("the window");
    let end = texts.iter().position(|text| text == tr!("agent-link-approve")).expect("the button");
    texts[title + 1..end].to_vec()
}

fn count_of(texts: &[String], start: &str) -> usize {
    texts.iter().filter(|text| text.starts_with(start)).count()
}

#[test]
fn a_request_opens_with_what_it_does_and_to_how_many() {
    let on = |n| Place::Worn(Worn::Point(n));
    let own = |n, from, to| Delta::own(Uuid::from_u128(n), from, to);
    let make = Delta {
        thing: Thing::Other(Shown::Name("Summer".into())),
        ..own(0, Place::Nowhere, folder(900))
    };
    let new = new_folder(Shown::Name("Summer".into()));
    let undo = Prompt {
        count: 3,
        ..change("undo", Vec::new())
    };
    let titles: Vec<String> = [
        change("move_items", moves(6, &folder(900))),
        change("move_items", moves(1, &folder(900))),
        change("move_items", moves(5, &new)),
        change("move_folders", moves(2, &folder(900))),
        change("move_folders", moves(2, &new)),
        change("create_folder", vec![make]),
        change("wear", vec![own(1, Place::Nowhere, on(1)), own(2, Place::Nowhere, on(2))]),
        // what comes along is not in the count
        change(
            "wear_replacing",
            vec![own(1, Place::Nowhere, on(1)), along(own(2, on(1), Place::Nowhere))],
        ),
        change("take_off", vec![own(1, on(1), Place::Nowhere)]),
        undo,
    ]
    .iter()
    .map(|prompt| read(prompt).remove(0))
    .collect();
    assert_eq!(
        titles,
        [
            "Move 6 items to Thing 900",
            "Move 1 item to Thing 900",
            "Move 5 items to a new folder “Summer”",
            "Move 2 folders to Thing 900",
            "Move 2 folders to a new folder “Summer”",
            "Make a new folder in Thing 900",
            "Put on 2 items",
            "Put on 1 item, replacing what is there",
            "Take off 1 item",
            "Undo its last change: 3 things go back",
        ]
        .map(|title| title.replace(['\u{2068}', '\u{2069}'], ""))
    );
}

#[test]
fn a_change_reads_by_place_what_leaves_then_what_arrives() {
    let theirs = Shown::FromAssistant {
        quoted: "Summer".into(),
        characters: 6,
    };
    let mut diff = moves(3, &new_folder(theirs));
    diff[2].from = folder(801);
    let texts = read(&change("move_items", diff));
    let quoted = tr!("agent-link-quoted", text = "Summer");
    let at = |text: &str| texts.iter().position(|t| t == text).unwrap_or_else(|| panic!("{text}: {texts:?}"));
    let new = at(&quoted);
    assert_eq!(texts[1..6], ["Folder 800", "Thing 1", "Thing 2", "Folder 801", "Thing 3"]);
    assert!(at("Folder 801") < new);
    assert!(texts[..=new + 3].iter().any(|text| text == tr!("agent-link-diff-new")));
    assert!(texts.iter().any(|text| text == tr!("agent-link-chosen-by-assistant")));
    assert_eq!(texts[texts.len() - 3..], ["Thing 1", "Thing 2", "Thing 3"], "then what arrives");
}

#[test]
fn a_long_change_is_cut_and_says_by_how_much() {
    let texts = read(&change("move_items", moves(50, &folder(900))));
    assert_eq!(texts[0], "Move 50 items to Thing 900");
    let more = tr!("agent-link-diff-more", count = 44);
    // six on each side; the last rows of a window this high are a scroll away
    let (things, lists) = (count_of(&texts, "Thing "), count_of(&texts, &more));
    assert!((10..=12).contains(&things) && (1..=2).contains(&lists), "{texts:?}");
    assert_eq!(
        (count_of(&texts, "\u{2212}50"), count_of(&texts, "+50")),
        (1, 1),
        "all of them, counted"
    );
    // never "and 1 more": its line shows the thing instead
    let texts = read(&change("move_items", moves(7, &folder(900))));
    assert_eq!((count_of(&texts, "Thing "), texts.len()), (14, 1 + 2 + 14), "{texts:?}");
}

/// `things` that go to a new folder from `folders` others.
fn gathered(things: u128, folders: u128) -> Prompt {
    let mut diff = moves(things, &new_folder(Shown::Name("Old".into())));
    for (n, delta) in diff.iter_mut().enumerate() {
        delta.from = folder(1000 + n as u128 % folders);
    }
    change("move_items", diff)
}

#[test]
fn many_places_are_one_line_and_what_comes_along_is_never_under_it() {
    let texts = read(&gathered(50, 50));
    assert_eq!(count_of(&texts, "Folder 10"), 0, "{texts:?}");
    assert_eq!(count_of(&texts, &tr!("agent-link-diff-from-folders", count = 50)), 1);
    assert_eq!(count_of(&texts, "Old"), 1, "where they go is there");
    // seven are not worth a line
    let texts = read(&gathered(7, 7));
    assert_eq!(count_of(&texts, "Folder 100"), 7, "{texts:?}");
    // one of the fifty loses something the call did not name
    let mut prompt = gathered(50, 50);
    prompt.diff[20].along = true;
    let layout = diff::Layout::of(&prompt);
    assert_eq!((layout.lose, layout.more_lose.places), (vec![20], 49));
    // 20 objects put on in the place of 20 others
    let on = |n| Place::Worn(Worn::Point(n));
    let mut diff: Vec<Delta> = (1..=20)
        .map(|n| Delta::own(Uuid::from_u128(n), Place::Nowhere, on(n as u8)))
        .collect();
    diff.extend((1..=20).map(|n| along(Delta::own(Uuid::from_u128(500 + n), on(n as u8), Place::Nowhere))));
    let prompt = change("wear_replacing", diff);
    let layout = diff::Layout::of(&prompt);
    assert_eq!((prompt.count, layout.gain.len(), layout.more_gain.places), (20, 20, 0));
    // and 15 things that come off one place
    let diff = (1..=15).map(|n| along(Delta::own(Uuid::from_u128(n), on(1), Place::Nowhere)));
    let texts = read(&change("take_off", diff.collect()));
    assert_eq!(count_of(&texts, tr!("agent-link-diff-comes-off-too")), 15, "{texts:?}");
}

#[test]
fn a_folder_that_moves_says_what_goes_with_it() {
    let holds = |items, folders, partly| Some(Holds { items, folders, partly });
    let mut diff = moves(3, &folder(900));
    diff[0].holds = holds(10, 0, false);
    diff[1].holds = holds(1, 2, false);
    diff[2].holds = holds(0, 0, false);
    let plain = |texts: Vec<String>| -> Vec<String> { texts.iter().map(|text| text.replace(['\u{2068}', '\u{2069}'], "")).collect() };
    let texts = plain(read(&change("move_folders", diff.clone())));
    // on the row that leaves and on the one that arrives
    for text in ["10 items", "1 item, 2 folders inside", "empty"] {
        assert_eq!(texts.iter().filter(|t| *t == text).count(), 2, "{text}: {texts:?}");
    }
    assert!(
        texts[..4].iter().any(|text| text == "11 items, 2 folders inside"),
        "all of it, first: {texts:?}"
    );
    // never a number that would be too small
    diff[2].holds = holds(4, 0, true);
    let texts = read(&change("move_folders", diff));
    assert_eq!(count_of(&texts, tr!("agent-link-value-not-loaded")), 3, "{texts:?}");
}

#[test]
fn a_request_for_a_thousand_things_keeps_its_buttons_and_draws_what_is_in_sight() {
    let activity = VecDeque::new();
    let prompt = gathered(1000, 400);
    let looked_up = std::cell::Cell::new(0);
    let view = View {
        prompt: Some((job(), &prompt)),
        undo: undoing("inventory_move", 3, 0),
        names: &|id| {
            looked_up.set(looked_up.get() + 1);
            format!("Thing {}", id.as_u128())
        },
        ..accepted_view(&activity)
    };
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    let texts = Screen::texts(&output);
    let from = tr!("agent-link-diff-from-folders", count = 400);
    let more = tr!("agent-link-diff-more", count = 994);
    for text in ["Move 1000 items to a new folder “Old”", "in Folder 900\u{a0}\u{a0}+1000"] {
        assert_eq!(
            texts.iter().filter(|t| t.replace(['\u{2068}', '\u{2069}'], "") == text).count(),
            1,
            "{text}: {texts:?}"
        );
    }
    // both lists opened
    for line in [&more, &from] {
        let (_, output) = screen.frame(&view, 0.1, vec![]);
        let at = Screen::at(&output, line).expect("the line");
        assert_eq!(screen.click(&view, at), None);
        screen.frame(&view, 1.0, vec![]);
    }
    screen.frame(&view, 1.0, vec![]);
    looked_up.set(0);
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    assert!(count_of(&Screen::texts(&output), "Folder 10") > 0, "the places are listed");
    assert!(looked_up.get() < 60, "{} names for one frame", looked_up.get());
    let window = |screen: &Screen| {
        let rect = screen.ctx.memory(|memory| memory.area_rect(egui::Id::unique(WINDOW)));
        rect.expect("the window")
    };
    let before = window(&screen);
    for _ in 0..30 {
        screen.frame(&view, 0.1, vec![]);
    }
    let window = window(&screen);
    assert_eq!(window.height(), before.height(), "it does not grow by itself");
    assert!(window.height() < 580.0, "{window:?}");
    let (_, output) = screen.frame(&view, 0.1, vec![]);
    let now = Screen::at(&output, tr!("agent-link-approve")).expect("the button is still there");
    assert!(window.contains(now), "{now:?} in {window:?}");
    assert_eq!(screen.click(&view, now), Some(Action::Answer(job(), true)));
}

#[test]
fn a_request_that_follows_an_answer_says_it_is_another_and_waits_longer() {
    let activity = VecDeque::new();
    let (first, second) = (
        change("move_items", moves(3, &folder(900))),
        change("move_items", moves(2, &folder(901))),
    );
    let asks = |job, prompt| View {
        prompt: Some((JobId(job), prompt)),
        ..accepted_view(&activity)
    };
    let label = tr!("agent-link-new-request");
    let mut screen = Screen::new();
    screen.frame(&asks(1, &first), 0.0, vec![]);
    let (_, output) = screen.frame(&asks(1, &first), 0.8, vec![]);
    assert!(Screen::at(&output, label).is_none(), "the first one");
    let approve = Screen::at(&output, tr!("agent-link-approve")).expect("the button");
    assert_eq!(screen.click(&asks(1, &first), approve), Some(Action::Answer(JobId(1), true)));
    screen.ui.answered(screen.start + Duration::from_secs_f64(screen.time));
    screen.frame(&accepted_view(&activity), 5.0, vec![]);

    let view = asks(2, &second);
    screen.frame(&view, 0.1, vec![]);
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    let texts = Screen::texts(&output);
    let at = |text: &str| texts.iter().position(|t| t == text);
    assert!(at(label).is_some() && at(label) < at("Move 2 items to Thing 901"), "{texts:?}");
    let approve = Screen::at(&output, tr!("agent-link-approve")).expect("the button");
    assert_eq!(screen.click(&view, approve), None, "a second after it came: too soon");
    let (_, output) = screen.frame(&view, 0.6, vec![]);
    assert!(Screen::at(&output, label).is_some(), "it still says so");
    assert_eq!(screen.click(&view, approve), Some(Action::Answer(JobId(2), true)), "one click");

    // long after, a request is just a request
    screen.ui.answered(screen.start + Duration::from_secs_f64(screen.time));
    screen.frame(&accepted_view(&activity), 61.0, vec![]);
    screen.frame(&asks(3, &first), 0.1, vec![]);
    let (_, output) = screen.frame(&asks(3, &first), 0.8, vec![]);
    assert!(Screen::at(&output, label).is_none());
    let approve = Screen::at(&output, tr!("agent-link-approve")).expect("the button");
    assert_eq!(screen.click(&asks(3, &first), approve), Some(Action::Answer(JobId(3), true)));
}

fn accepted_view(activity: &VecDeque<Row>) -> View<'_> {
    View {
        session: Some(SessionView {
            id: 1,
            number: 1,
            since: 0,
            client: "Some program",
            accepted: true,
            world_read: false,
            friends_and_places: false,
            small_changes: false,
            small_changes_left: 25,
        }),
        ..asking(activity)
    }
}

fn undoing(tool: &'static str, things: u32, more: u32) -> Option<NextUndo> {
    Some(NextUndo {
        tool: Some(tool),
        changes: 1,
        things,
        more,
        failed: false,
    })
}

/// Where the button of Undo is.
fn undo_at(output: &egui::FullOutput) -> egui::Pos2 {
    let texts = Screen::texts(output);
    let label = texts.iter().find(|text| text.starts_with("Undo: ")).expect("the button");
    Screen::at(output, label).expect("drawn")
}

/// All that is drawn, as one text.
fn words(output: &egui::FullOutput) -> String {
    plain(Screen::texts(output)).join("\n")
}

/// One request, and two behind it.
fn with_queue<'a>(activity: &'a VecDeque<Row>, job: u64, prompt: &'a Prompt) -> View<'a> {
    View {
        prompt: Some((JobId(job), prompt)),
        queued: 2,
        ..accepted_view(activity)
    }
}

#[test]
fn the_queue_is_counted_and_declined_at_once() {
    let activity = VecDeque::new();
    let prompt = gathered(3, 1);
    let mut view = with_queue(&activity, 1, &prompt);
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    assert!(words(&output).contains("2 more requests wait"), "{}", words(&output));
    let all = Screen::at(&output, tr!("agent-link-decline-all")).expect("the button");
    assert_eq!(screen.click(&view, all), Some(Action::DeclineAll));
    // alone, it has no such button
    view.queued = 0;
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    assert!(Screen::at(&output, tr!("agent-link-decline-all")).is_none());
    // while a change runs, they are still told
    let running = View {
        prompt: None,
        queued: 2,
        ..accepted_view(&activity)
    };
    screen.frame(&running, 1.0, vec![]);
    let (_, output) = screen.frame(&running, 1.0, vec![]);
    assert!(words(&output).contains("2 more requests wait"));
    let all = Screen::at(&output, tr!("agent-link-decline-all")).expect("the button");
    assert_eq!(screen.click(&running, all), Some(Action::DeclineAll));
}

/// The next request stands where the last one stood: a second click on
/// Decline is not for it.
#[test]
fn the_next_request_of_the_queue_takes_no_click_for_a_moment() {
    let activity = VecDeque::new();
    let prompt = gathered(3, 1);
    let mut screen = Screen::new();
    let first = with_queue(&activity, 1, &prompt);
    screen.frame(&first, 0.0, vec![]);
    let (_, output) = screen.frame(&first, 0.05, vec![]);
    let decline = Screen::at(&output, tr!("agent-link-decline")).expect("the button");
    let declined = |job, done| Some(Action::Answer(JobId(job), done));
    assert_eq!(screen.click(&first, decline), declined(1, false), "the first one can go at once");
    // whether the user answered it, or it was left without an answer
    for (job, answered) in [(2, true), (3, false)] {
        if answered {
            screen.ui.answered(screen.start + Duration::from_secs_f64(screen.time));
        } else {
            screen.ui.answered = None;
        }
        let next = with_queue(&activity, job, &prompt);
        let (_, output) = screen.frame(&next, 0.01, vec![]);
        assert!(Screen::at(&output, tr!("agent-link-new-request")).is_some());
        let (_, output) = screen.frame(&next, 0.01, vec![]);
        for label in [tr!("agent-link-decline"), tr!("agent-link-decline-all"), tr!("agent-link-approve")] {
            let at = Screen::at(&output, label).expect("the button");
            assert_eq!(screen.click(&next, at), None, "{label}");
        }
        screen.frame(&next, 1.6, vec![]);
        let at = Screen::at(&output, tr!("agent-link-decline")).expect("the button");
        assert_eq!(screen.click(&next, at), declined(job, false));
    }
}

#[test]
fn undo_says_what_it_takes_back() {
    let label = |tool, things, more| {
        let undo = undoing(tool, things, more).expect("one");
        plain(vec![undo_label(&undo)]).remove(0)
    };
    assert_eq!(label("inventory_move", 1, 0), "Undo: moved 1 thing");
    assert_eq!(label("inventory_organize", 9, 1), "Undo: reorganized 9 things (1 more)");
    assert_eq!(label("outfit_take_off", 2, 7), "Undo: took off 2 things (7 more)");
    assert_eq!(label("tags_create", 1, 0), "Undo: made 1 tag");
    assert_eq!(label("tags_assign", 2306, 2), "Undo: tagged 2,306 items (2 more)");
    assert_eq!(label("tags_unassign", 1, 0), "Undo: took tags off 1 item");
    assert_eq!(label("tags_change", 2, 0), "Undo: changed the tags of 2 items");
    assert_eq!(label("tags_rename", 1, 0), "Undo: renamed 1 tag");
    assert_eq!(label("tags_merge", 1, 0), "Undo: merged 1 tag into another one");
    assert_eq!(label("tags_delete", 3, 0), "Undo: deleted 3 tags");
    assert_eq!(label("scripts_edit", 2, 0), "Undo: changed 2 things");
    let several = NextUndo {
        tool: None,
        changes: 3,
        things: 8,
        more: 0,
        failed: false,
    };
    assert_eq!(plain(vec![undo_label(&several)])[0], "Undo: changed 8 things");
}

/// Who said no, and why, in words: never the codes the assistant gets.
#[test]
fn the_activity_says_who_refused() {
    let row = |event| plain(vec![Row::from(&Record { unix: 0, event }).text]).remove(0);
    let answered = |answer| row(Event::Answered { job: job(), answer });
    assert_eq!(answered(Answer::Declined), "You declined its request");
    assert_eq!(answered(Answer::Expired), "A request expired without an answer");
    let refused = row(Event::Refused {
        tool: "inventory_items".into(),
        why: Refusal::UnknownSet(MissingSet::Gone(3)),
    });
    assert_eq!(
        refused,
        "The viewer refused inventory_items: the search results it named are no longer kept"
    );
    let ended = |state, why| Event::JobEnded { job: job(), state, why };
    assert_eq!(
        row(ended("failed", Some(Refusal::NothingToChange))),
        "The viewer refused: there was nothing to change"
    );
    assert_eq!(row(ended("done", None)), "Its work is done");
    // the answer says already that those are over
    assert!(!Row::is_shown(&ended("declined", None)) && !Row::is_shown(&ended("expired", None)));
    assert!(Row::is_shown(&ended("cancelled", None)));
}

#[test]
fn the_user_can_undo_without_a_connection() {
    let activity = VecDeque::new();
    let view = View {
        listening: false,
        session: None,
        undo: undoing("inventory_move", 12, 2),
        ..asking(&activity)
    };
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 0.1, vec![]);
    let texts = plain(Screen::texts(&output));
    let label = texts.iter().find(|text| text.starts_with("Undo: ")).expect("the button is drawn");
    assert_eq!(label, "Undo: moved 12 things (2 more)");
    let undo = undo_at(&output);
    assert_eq!(screen.click(&view, undo), Some(Action::Undo));
}

#[test]
fn small_changes_are_a_choice_that_starts_off() {
    let activity = VecDeque::new();
    let view = accepted_view(&activity);
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 0.1, vec![]);
    let label = Screen::at(&output, tr!("agent-link-small-changes")).expect("the switch is drawn");
    assert_eq!(screen.click(&view, label), Some(Action::Choose(Choice::SmallChanges, true)));
}

#[test]
fn the_hint_of_the_small_changes_says_the_one_rule_and_what_is_left() {
    let activity = VecDeque::new();
    let mut view = accepted_view(&activity);
    let texts = |view: &View<'_>| {
        let mut screen = Screen::new();
        screen.frame(view, 0.0, vec![]);
        plain(Screen::texts(&screen.frame(view, 0.1, vec![]).1)).join("\n")
    };
    let hint = plain(vec![tr!("agent-link-small-changes-tags-rule", cap = 25)]).remove(0);
    assert!(hint.contains("25"), "{hint}");
    // the tags follow it, and the one exception among them is said
    assert!(hint.contains("its tags") && hint.contains("merging two tags"), "{hint}");
    let left = plain(vec![tr!("agent-link-small-changes-left", count = 19)]).remove(0);
    let off = texts(&view);
    assert!(off.contains(&hint) && !off.contains(&left), "{off}");
    if let Some(session) = &mut view.session {
        (session.small_changes, session.small_changes_left) = (true, 19);
    }
    let on = texts(&view);
    assert!(on.contains(&hint) && on.contains(&left), "{on}");
}

/// No request showed the names of what an assistant made unasked.
#[test]
fn the_activity_quotes_the_names_given_without_a_request() {
    let row = |names: &[&str]| {
        let event = Event::Unasked {
            job: job(),
            tool: "inventory_organize",
            cost: 5,
            names: names.iter().map(|name| (*name).to_owned()).collect(),
        };
        plain(vec![Row::from(&Record { unix: 0, event }).text]).remove(0)
    };
    let told = row(&["Work", "Done"]);
    for name in ["Work", "Done"] {
        let quoted = plain(vec![tr!("agent-link-quoted", text = name)]).remove(0);
        assert!(told.contains(&quoted), "{told}");
    }
    assert!(told.contains("inventory_organize") && told.contains('5'), "{told}");
    assert!(!row(&[]).contains("Work"));
}

/// A request that expires under the pointer leaves the switches where its
/// buttons were: the click meant for Approve turns nothing on.
#[test]
fn what_takes_the_place_of_a_request_waits_before_it_takes_a_click() {
    let activity = VecDeque::new();
    let prompt = gathered(12, 2);
    let asked = View {
        prompt: Some((job(), &prompt)),
        ..accepted_view(&activity)
    };
    let view = accepted_view(&activity);
    let mut screen = Screen::new();
    screen.frame(&asked, 0.0, vec![]);
    screen.frame(&asked, 1.0, vec![]);
    let (_, output) = screen.frame(&view, 0.01, vec![]);
    for label in [
        tr!("agent-link-world-read"),
        tr!("agent-link-small-changes"),
        tr!("agent-link-disconnect"),
    ] {
        let at = Screen::at(&output, label).expect("drawn");
        assert_eq!(screen.click(&view, at), None, "{label}: the request has just left");
    }
    screen.frame(&view, 1.0, vec![]);
    let world = Screen::at(&output, tr!("agent-link-world-read")).expect("drawn");
    assert_eq!(screen.click(&view, world), Some(Action::Choose(Choice::WorldRead, true)));
}

/// The window keeps its size with a long activity.
#[test]
fn the_window_keeps_its_size() {
    crate::ui::widgets::steady_tests::assert_window_steady(
        WINDOW,
        &[Vec2::new(440.0, 560.0)],
        tr!("agent-link-activity"),
        || {
            let record = |n: u64| {
                Row::from(&Record {
                    unix: n * 60,
                    event: Event::Called {
                        tool: format!("tool_{n}"),
                        arguments: String::new(),
                    },
                })
            };
            ((0..60).map(record).collect::<VecDeque<_>>(), AgentLinkUi::default())
        },
        |(activity, ui), ctx, p| {
            let mut open = true;
            ui.show(ctx, p, &mut open, &asking(activity), Instant::now());
        },
    );
}

fn plain(texts: Vec<String>) -> Vec<String> {
    texts.iter().map(|text| text.replace(['\u{2068}', '\u{2069}'], "")).collect()
}

fn made_in(name: &str, within: Place) -> Place {
    Place::NewFolder {
        name: Shown::FromAssistant {
            quoted: name.into(),
            characters: name.len(),
        },
        within: Box::new(within),
    }
}

/// A request for a whole plan.
fn plan(diff: Vec<Delta>, makes: &[Place]) -> Prompt {
    Prompt {
        places: by_place(&diff, makes),
        ..change("organize", diff)
    }
}

fn folders(mut diff: Vec<Delta>) -> Vec<Delta> {
    for delta in &mut diff {
        delta.holds = Some(Holds {
            items: 10,
            ..Holds::default()
        });
    }
    diff
}

#[test]
fn a_plan_opens_with_its_counts() {
    let backlog = made_in("Backlog", folder(900));
    let older = made_in("2023", backlog.clone());
    let newer = made_in("2024", backlog.clone());
    let makes = [backlog, older.clone(), newer.clone()];
    let mut six = folders(moves(6, &older));
    six[3..].iter_mut().for_each(|delta| delta.to = newer.clone());
    let one = [made_in("One", folder(900))];
    let mut both = moves(3, &one[0]);
    both[0] = folders(moves(1, &one[0])).remove(0);
    let mut some_there = both.clone();
    some_there[2].to = folder(901);
    let mut two_there = moves(40, &folder(901));
    two_there[0].to = folder(902);
    let titles: Vec<String> = [
        plan(six, &makes),
        plan(both, &one),
        plan(some_there, &one),
        plan(two_there, &[]),
        plan(folders(moves(1, &folder(901))), &[]),
        plan(Vec::new(), &makes),
        plan(Vec::new(), &one),
    ]
    .iter()
    .map(|prompt| plain(read(prompt)).remove(0))
    .collect();
    let expected = [
        "Reorganize: 6 folders into 3 new folders",
        "Reorganize: 1 folder and 2 items into 1 new folder",
        "Reorganize: 1 folder and 2 items, with 1 new folder",
        "Reorganize: 40 items into 2 folders",
        "Reorganize: 1 folder into 1 folder",
        "Make 3 new folders",
        "Make 1 new folder",
    ];
    assert_eq!(titles, expected);
}

#[test]
fn new_folders_read_as_a_tree_with_what_arrives_in_each() {
    let backlog = made_in("Backlog", folder(900));
    let older = made_in("2023", backlog.clone());
    let newer = made_in("2024", backlog.clone());
    let mut diff = moves(6, &older);
    diff[3..].iter_mut().for_each(|delta| delta.to = newer.clone());
    let prompt = plan(folders(diff), &[backlog, older, newer]);
    let activity = VecDeque::new();
    let view = View {
        prompt: Some((job(), &prompt)),
        ..accepted_view(&activity)
    };
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    let at = |name: &str| Screen::at(&output, &tr!("agent-link-quoted", text = name)).unwrap_or_else(|| panic!("{name}"));
    let (backlog, older, newer) = (at("Backlog"), at("2023"), at("2024"));
    assert!(backlog.y < older.y && older.y < newer.y);
    assert!(older.x > backlog.x && older.x == newer.x, "inside: {backlog:?} {older:?} {newer:?}");
    // where they come from is one line, and all of them are in sight
    let texts = plain(Screen::texts(&output));
    assert_eq!(
        (count_of(&texts, "From Folder 800"), count_of(&texts, "\u{2212}")),
        (1, 0),
        "{texts:?}"
    );
    let texts = &texts[texts.iter().position(|text| text.contains("2023")).expect("it")..];
    let things: Vec<&str> = texts.iter().map(String::as_str).filter(|text| text.starts_with("Thing ")).collect();
    assert_eq!(things, ["Thing 1", "Thing 2", "Thing 3", "Thing 4", "Thing 5", "Thing 6"]);
}

#[test]
fn a_plan_for_a_thousand_things_keeps_its_title_and_its_buttons() {
    let top = made_in("Sorted", folder(900));
    let mut makes = vec![top.clone()];
    makes.extend((0..8).map(|n| made_in(&format!("Part {n}"), top.clone())));
    let mut diff = moves(1000, &top);
    for (n, delta) in diff.iter_mut().enumerate() {
        delta.from = folder(1000 + n as u128 % 300);
        delta.to = makes[1 + n % 8].clone();
    }
    let prompt = plan(diff, &makes);
    let layout = diff::Layout::of(&prompt);
    assert_eq!(
        (layout.more_lose.places, layout.gain.len()),
        (300, 9),
        "every new folder is in sight"
    );
    let activity = VecDeque::new();
    let view = View {
        prompt: Some((job(), &prompt)),
        ..accepted_view(&activity)
    };
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    let texts = plain(Screen::texts(&output));
    assert_eq!(count_of(&texts, "Reorganize: 1000 items into 9 new folders"), 1, "{texts:?}");
    let rect = screen
        .ctx
        .memory(|memory| memory.area_rect(egui::Id::unique(WINDOW)))
        .expect("the window");
    let approve = Screen::at(&output, tr!("agent-link-approve")).expect("the button");
    assert!(rect.contains(approve) && rect.height() < 580.0, "{approve:?} in {rect:?}");
    assert_eq!(screen.click(&view, approve), Some(Action::Answer(job(), true)));
}

#[test]
fn a_name_in_the_title_is_marked_as_the_assistants() {
    let new = made_in("2023", folder(900));
    let prompt = change("move_folders", folders(moves(3, &new)));
    let (text, theirs) = title(&prompt, &|_| String::new());
    assert_eq!(text.replace(['\u{2068}', '\u{2069}'], ""), "Move 3 folders to a new folder “2023”");
    assert!(text.contains(&theirs) && theirs.contains("2023"), "{theirs}");
    // and one of the user's own is not
    let prompt = change("move_folders", folders(moves(3, &folder(900))));
    assert_eq!(title(&prompt, &|_| "2023".into()).1, "");
}

/// A line of the search the things come from.
fn under(depth: u8, label: &'static str, how: &'static str, value: Shown) -> Outline {
    Outline {
        depth,
        how,
        line: Line { label, value },
    }
}

#[test]
fn a_search_reads_as_an_outline() {
    let quoted = |text: &str| Shown::FromAssistant {
        quoted: text.into(),
        characters: text.chars().count(),
    };
    let things = |count, some: u128| Shown::Things {
        count,
        some: (1..=some).map(Uuid::from_u128).collect(),
    };
    let drawn = |query: Vec<Outline>| {
        let mut prompt = change("move_items", moves(1, &folder(900)));
        prompt.query = query;
        let activity = VecDeque::new();
        let names = |id: Uuid| format!("Thing {}", id.as_u128());
        let view = View {
            prompt: Some((job(), &prompt)),
            names: &names,
            ..accepted_view(&activity)
        };
        let mut screen = Screen::new();
        screen.frame(&view, 0.0, vec![]);
        screen.frame(&view, 1.0, vec![]).1
    };
    let at =
        |output: &egui::FullOutput, text: &str| Screen::at(output, text).unwrap_or_else(|| panic!("{text}: {:?}", Screen::texts(output)));

    // each step further to the right; the words stand in the sentence
    let output = drawn(vec![
        under(0, "name", "word", quoted("demo")),
        under(0, "not", "", Shown::Bare),
        under(1, "beside", "", Shown::Bare),
        under(2, "folder_name", "contains", quoted("Jake")),
    ]);
    at(&output, tr!("agent-link-line-search"));
    at(&output, "demo");
    let (field, op) = (tr!("agent-link-line-folder-name"), tr!("inventory-smart-op-contains"));
    let folder_name = at(&output, &format!("{field} {op} \u{201c}"));
    let [not, beside, jake] = [tr!("agent-link-line-not"), tr!("agent-link-line-beside"), "Jake"].map(|text| at(&output, text));
    assert!(not.x < beside.x && beside.x < folder_name.x);
    // (a wrapped line gives all its texts its own left edge)
    assert!((jake.y - folder_name.y).abs() < 8.0);
    assert!(not.y < beside.y && beside.y < folder_name.y);

    // the values that are not the assistant's words
    let output = drawn(vec![
        under(0, "name", "ends_in_number", Shown::Bare),
        under(0, "named_as_folder", "", Shown::Label("outside")),
        under(0, "in_set", "", things(214, 3)),
        under(0, "id", "", things(1, 1)),
    ]);
    let (field, op) = (tr!("inventory-smart-field-name"), tr!("inventory-smart-op-ends-in-number"));
    at(&output, &tr!("inventory-smart-chip-bare", field = field, op = op));
    at(&output, tr!("agent-link-value-outside"));
    at(
        &output,
        &tr!("agent-link-things-among", count = 214, names = "Thing 1, Thing 2, Thing 3"),
    );
    at(&output, tr!("agent-link-line-id"));

    // tags, as the window's own rules say them
    let output = drawn(vec![
        under(0, "tag", "branch", quoted("fit.legacy")),
        under(0, "tag", "own", quoted("fit")),
        under(0, "tag", "pattern", quoted("fit.*.petite")),
        under(0, "tagged", "", Shown::Label("no")),
    ]);
    for op in ["is or under", "is exactly", "matches"] {
        at(&output, &format!("Tag {op} \u{201c}"));
    }
    at(&output, "fit.*.petite");
    at(&output, tr!("agent-link-line-tagged"));
}

#[test]
fn an_age_reads_as_a_day() {
    // 2012-07-20, 13:00 UTC
    let mut prompt = change("move_items", moves(3, &folder(900)));
    prompt.query = vec![
        under(0, "acquired_before", "", Shown::Day(1_342_789_200)),
        under(0, "acquired_after", "", Shown::Day(1_342_742_399)),
    ];
    let texts = plain(read(&prompt));
    let after = |label: &str| {
        let at = texts.iter().position(|text| text == label).unwrap_or_else(|| panic!("{texts:?}"));
        [texts.get(at.wrapping_sub(1)), texts.get(at + 1)]
            .into_iter()
            .flatten()
            .any(|text| text.ends_with("Jul 2012"))
    };
    assert!(after("Acquired before:") && after("Acquired since:"), "{texts:?}");
    assert!(
        texts.contains(&"20 Jul 2012".to_owned()) && texts.contains(&"19 Jul 2012".to_owned()),
        "{texts:?}"
    );
}

#[test]
fn a_count_stays_with_the_folder_it_goes_to() {
    for name in ["A", "Objects of early 2012", "A name of forty characters, all of them."] {
        let texts = plain(read(&change("move_items", moves(50, &made_in(name, folder(900))))));
        assert!(texts.contains(&"in Folder 900\u{a0}\u{a0}+50".to_owned()), "{name}: {texts:?}");
    }
}

fn tag(path: &str, known: &str) -> Place {
    Place::Tag(aurora_mcp::diff::TagPlace::new(path, known))
}

/// `count` things in folders of ten that get `to`.
fn tagged(count: u128, to: &Place) -> Prompt {
    let diff: Vec<Delta> = (1..=count)
        .map(|n| Delta::own(Uuid::from_u128(n), Place::Nowhere, to.clone()))
        .collect();
    let sources = (0..count.div_ceil(10))
        .map(|n| aurora_mcp::diff::Source {
            folder: Uuid::from_u128(70_000 + n),
            things: (n as usize * 10..(n as usize * 10 + 10).min(count as usize)).collect(),
        })
        .collect();
    Prompt {
        sources,
        ..change("tags_assign", diff)
    }
}

fn unmarked(text: &str) -> String {
    text.replace(['\u{2068}', '\u{2069}'], "")
}

#[test]
fn a_request_about_tags_opens_with_the_exact_count() {
    let made = Prompt {
        count: 12,
        ..change("tags_create", Vec::new())
    };
    let off = |tags: &[&str]| {
        let own = |tag: &&str| Delta::own(Uuid::from_u128(1), self::tag(tag, tag), Place::Nowhere);
        Prompt {
            count: 1,
            ..change("tags_unassign", tags.iter().map(own).collect())
        }
    };
    let mixed = Prompt {
        count: 2,
        ..change("tags_change", Vec::new())
    };
    let prompts = [
        tagged(3412, &tag("object.prim", "object.prim")),
        tagged(1, &tag("object.prim", "object.prim")),
        off(&["a"]),
        off(&["a", "b"]),
        made,
        mixed,
    ];
    let titles = prompts.each_ref().map(|prompt| unmarked(&read(prompt).remove(0)));
    assert_eq!(
        titles,
        [
            "Tag 3,412 items",
            "Tag 1 item",
            "Remove a tag from 1 item",
            "Remove 2 tags from 1 item",
            "Make 12 tags",
            "Change the tags of 2 items"
        ]
    );
}

#[test]
fn a_new_tag_is_drawn_after_the_one_it_goes_under_and_quoted() {
    let texts = read(&tagged(11_400, &tag("object.pre-animesh", "object")));
    let has = |wanted: &str| texts.iter().any(|text| unmarked(text) == wanted);
    for wanted in [
        "object",
        tr!("agent-link-diff-new"),
        "“.pre-animesh”",
        "+11,400",
        "In 1,140 folders",
    ] {
        assert!(has(wanted), "{wanted}: {texts:?}");
    }
    assert!(count_of(&texts, "Thing ") < 40, "only what is in sight is drawn");
    let texts = read(&tagged(1, &tag("object.prim", "object.prim")));
    assert!(texts.iter().any(|text| text == "object.prim"));
    assert!(!texts.iter().any(|text| text == tr!("agent-link-diff-new")));
}

/// One tag that an item gets and another one loses is one place.
#[test]
fn a_change_of_tags_shows_both_sides_and_what_a_tag_adds_nothing_to() {
    let own = |n, from: &Place, to: &Place| Delta::own(Uuid::from_u128(n), from.clone(), to.clone());
    let (old, new) = (tag("style.old", "style.old"), tag("style.new", "style"));
    let diff = vec![
        own(1, &old, &Place::Nowhere),
        own(1, &Place::Nowhere, &new),
        own(2, &old, &Place::Nowhere),
        own(3, &Place::Nowhere, &old),
    ];
    let line = |label, n| Line {
        label,
        value: Shown::Number(n),
    };
    let prompt = Prompt {
        count: 3,
        given: Some(5),
        lines: vec![line("tag_and_under", 68), line("left_as_asked", 2)],
        ..change("tags_change", diff)
    };
    let texts: Vec<String> = read(&prompt).iter().map(|text| unmarked(text)).collect();
    assert_eq!(count_of(&texts, "style.old"), 1, "{texts:?}");
    // (that one above the list, what was left out below it)
    let at = |wanted: &str| {
        texts
            .iter()
            .position(|text| text == wanted)
            .unwrap_or_else(|| panic!("{wanted}: {texts:?}"))
    };
    let list = at("style.old");
    assert!(at("Items that end up with a tag and one under it:") < list && list < at("Left out, already as asked:"));
    for wanted in [
        "“.new”",
        "Out of 5 it named; the others stay as they are.",
        "Items that end up with a tag and one under it:",
        "68",
        "Left out, already as asked:",
    ] {
        assert!(texts.iter().any(|text| text == wanted), "{wanted}: {texts:?}");
    }
}

#[test]
fn a_change_of_tags_the_user_came_over_is_said() {
    let activity = VecDeque::new();
    let view = View {
        undo_superseded: true,
        ..accepted_view(&activity)
    };
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    assert!(Screen::at(&output, tr!("agent-link-undo-superseded")).is_some());
    assert!(
        !Screen::texts(&output).iter().any(|text| text.starts_with("Undo: ")),
        "nothing else to undo"
    );
    // the change before it can still go
    let view = View {
        undo: undoing("tags_assign", 2306, 0),
        ..view
    };
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    assert!(Screen::at(&output, tr!("agent-link-undo-superseded")).is_some());
    let undo = undo_at(&output);
    assert_eq!(screen.click(&view, undo), Some(Action::Undo));
}

/// A request about whole tags.
fn whole(action: &'static str, tags: Vec<aurora_mcp::diff::TagChange>) -> Prompt {
    Prompt {
        count: tags.len(),
        tags,
        ..change(action, Vec::new())
    }
}

fn becomes(tag: &str, becomes: aurora_mcp::diff::Becomes, under: usize, items: usize) -> aurora_mcp::diff::TagChange {
    aurora_mcp::diff::TagChange {
        tag: tag.into(),
        becomes,
        under,
        items,
    }
}

#[test]
fn a_request_about_whole_tags_says_what_becomes_of_each() {
    use aurora_mcp::diff::{Becomes, TagPlace};
    let all = |prompt: &Prompt| read(prompt).iter().map(|text| unmarked(text)).collect::<Vec<_>>();
    let holds = |texts: &[String], wanted: &[&str]| {
        for wanted in wanted {
            assert!(texts.iter().any(|text| text == wanted), "{wanted}: {texts:?}");
        }
    };
    let texts = all(&whole(
        "tags_delete",
        vec![becomes("object", Becomes::Gone, 5, 3412), becomes("style.old", Becomes::Gone, 0, 0)],
    ));
    assert_eq!(texts[0], "Delete 2 tags");
    holds(
        &texts,
        &[
            "object",
            "3,412 items lose a tag.",
            "The 5 tags under it are deleted too.",
            "style.old",
            "No item has it.",
        ],
    );

    let to = Becomes::Renamed(TagPlace::new("object.mesh", "object"));
    let texts = all(&whole("tags_rename", vec![becomes("object.prim", to, 1, 0)]));
    assert_eq!(texts[0], "Rename 1 tag");
    let new = tr!("agent-link-diff-new");
    holds(&texts, &["object.prim", new, "object", "“.mesh”", "The tag under it moves along."]);

    let into = || Becomes::Merged(TagPlace::new("style.rustic", "style.rustic"));
    let texts = all(&whole("tags_merge", vec![becomes("rustic", into(), 2, 40)]));
    assert_eq!(texts[0], "Merge a tag into another one");
    holds(
        &texts,
        &[
            "rustic",
            "style.rustic",
            "40 items go to “style.rustic” or a tag under it.",
            "“rustic” and the 2 tags under it are then removed.",
            tr!("agent-link-tag-merged-searches"),
        ],
    );
    assert!(!texts.iter().any(|text| text == new), "{texts:?}");
    let texts = all(&whole("tags_merge", vec![becomes("rustic", into(), 0, 1)]));
    holds(&texts, &["1 item goes to “style.rustic”.", "“rustic” is then removed."]);
}

#[test]
fn a_hundred_whole_tags_scroll_between_the_title_and_the_buttons() {
    use aurora_mcp::diff::Becomes;
    let tags = (0..100).map(|n| becomes(&format!("tag{n}"), Becomes::Gone, 0, 7)).collect();
    let prompt = whole("tags_delete", tags);
    let activity = VecDeque::new();
    let view = View {
        prompt: Some((job(), &prompt)),
        ..accepted_view(&activity)
    };
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 1.0, vec![]);
    let rect = screen.ctx.memory(|memory| memory.area_rect(egui::Id::unique(WINDOW)));
    let approve = Screen::at(&output, tr!("agent-link-approve")).expect("the button");
    assert!(
        rect.is_some_and(|rect| rect.contains(approve) && rect.height() < 580.0),
        "{approve:?} in {rect:?}"
    );
}
