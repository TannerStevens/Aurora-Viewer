use super::*;
use aurora_mcp::approval::Kind;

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
            client: "Some program",
            accepted: false,
            world_read: false,
            friends_and_places: false,
            small_changes: false,
            small_changes_left: 25,
        }),
        prompt: None,
        running: None,
        undo: None,
        names: &|_| "A thing".to_owned(),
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
    assert_eq!(screen.click(&view, allow), Some(Action::Accept));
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
            assert_ne!(action, Some(Action::Accept), "{key:?}");
        }
    }
}

#[test]
fn another_request_or_another_opening_waits_again() {
    let mut ui = AgentLinkUi::default();
    let start = Instant::now();
    let later = |ms| start + Duration::from_millis(ms);
    assert!(!ui.settled(Some(Asked::Connection), start));
    assert!(!ui.settled(Some(Asked::Connection), later(600)));
    assert!(ui.settled(Some(Asked::Connection), later(700)));
    let job = Asked::Job(job());
    assert!(!ui.settled(Some(job), later(701)));
    assert!(ui.settled(Some(job), later(1500)));
    assert!(!ui.settled(None, later(1501)));
    assert!(!ui.settled(Some(job), later(1502)));
}

fn job() -> JobId {
    JobId(1)
}

fn prompt(quoted: &str, characters: usize) -> Prompt {
    Prompt {
        tool: "a_tool",
        kind: Kind::Batch,
        irreversible: false,
        count: 12,
        given: Some(20),
        lines: vec![Line {
            label: "tag",
            value: Shown::FromAssistant {
                quoted: quoted.into(),
                characters,
            },
        }],
        query: Vec::new(),
        samples: vec!["Red Dress".into()],
        ids: None,
        also: Vec::new(),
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
        count: 2,
        given: None,
        lines: vec![angle("right"), angle("face")],
        query: Vec::new(),
        samples: Vec::new(),
        also: Vec::new(),
        ids: None,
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
        tr!("agent-link-value-right"),
        tr!("agent-link-value-face"),
        // the ones sent, in the activity
        tr!("agent-link-value-left"),
        tr!("agent-link-value-front"),
        tr!("agent-link-value-back"),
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

fn accepted_view(activity: &VecDeque<Row>) -> View<'_> {
    View {
        session: Some(SessionView {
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

#[test]
fn the_user_can_undo_without_a_connection() {
    let activity = VecDeque::new();
    let view = View {
        listening: false,
        session: None,
        undo: Some(12),
        ..asking(&activity)
    };
    let mut screen = Screen::new();
    screen.frame(&view, 0.0, vec![]);
    let (_, output) = screen.frame(&view, 0.1, vec![]);
    let undo = Screen::at(&output, tr!("agent-link-undo")).expect("the button is drawn");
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
