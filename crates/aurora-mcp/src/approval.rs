//! What the user is asked before anything changes or is shown: made from what the viewer
//! understood of the call, never from words of the assistant. Where a value
//! comes from the assistant (a tag, a search text), the request says so and
//! quotes its start on one line: the user sees what they approve, and a
//! sentence written to persuade has a few marked words to do it in.

use crate::one_line;
use crate::result_set::{Condition, ConditionValue};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// A request without an answer after this long is declined.
pub const LIFETIME: Duration = Duration::from_secs(120);
/// The example rows of a request.
pub const MAX_SAMPLES: usize = 8;
/// The longest name shown.
const NAME: usize = 80;
/// The most characters quoted of a value the assistant chose.
pub const QUOTE: usize = 40;

/// How the user approves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Nothing changes: pictures leave this PC, named one by one.
    Look,
    /// Changes on this PC: a list.
    Batch,
    /// Changes others see: a preview in the world.
    Plan,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    Label(&'static str),
    Number(i64),
    /// A name of the user's own things, on one line.
    Name(String),
    /// Words the assistant chose. The viewer shows `quoted` between quotation
    /// marks, marked as chosen by the assistant and set apart from its own
    /// text, and says so when `characters` is more than it quotes.
    FromAssistant {
        /// Their first [`QUOTE`] characters, on one line.
        quoted: String,
        /// Their whole length.
        characters: usize,
    },
}

fn from_assistant(words: &str) -> Shown {
    Shown::FromAssistant {
        quoted: one_line(words, QUOTE),
        characters: words.chars().count(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub label: &'static str,
    pub value: Shown,
}

/// What happens to a thing the call did not name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Also {
    /// It is worn, and comes off.
    ComesOff,
    /// It is worn, and goes to another place.
    Moves,
}

/// One thing that changes along with those the call named: found by the
/// viewer, never by the assistant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consequence {
    pub what: Also,
    /// Its name, one of the user's own things.
    pub name: String,
}

/// What a tool wants to do, as it understood it. Nothing has changed yet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Proposal {
    /// "create" 12, "delete" 3… or the operation and its value.
    pub lines: Vec<Line>,
    /// Names of some of the things concerned: the user's own things only,
    /// never a text of the arguments.
    pub samples: Vec<String>,
    /// What else changes, all of it: the request shows the whole list.
    pub also: Vec<Consequence>,
    /// How many things are concerned; ignored when the call gave ids or a
    /// set: the core counts those itself.
    pub count: usize,
    /// Of the ids or the set of the call, those it will really change; None:
    /// all of them.
    pub things: Option<Arc<[Uuid]>>,
    /// The tool wants the user asked whatever the session was granted.
    pub ask: bool,
    /// What goes along with the things it changes, such as all that a folder
    /// holds: counted with them against [`crate::budget::SOFT_CAP`].
    pub carried: u32,
    /// What it will send to the grid, one for each thing changed.
    pub grid_actions: u32,
    /// The objects it will make.
    pub creations: u32,
    /// The viewer draws a preview of it now.
    pub preview: bool,
}

/// The request the viewer shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub tool: &'static str,
    pub kind: Kind,
    pub irreversible: bool,
    /// The things that will change.
    pub count: usize,
    /// The things the call gave, when it gave some: more than `count` when
    /// some are left out.
    pub given: Option<usize>,
    pub lines: Vec<Line>,
    /// The search the things come from, if they come from one.
    pub query: Vec<Line>,
    pub samples: Vec<String>,
    /// What comes off or moves without being named by the call. Never cut
    /// short: it is what the user could not have known.
    pub also: Vec<Consequence>,
    /// The full list of what will change, one click away.
    pub ids: Option<Arc<[Uuid]>>,
}

impl Prompt {
    pub(crate) fn new(
        tool: &'static str,
        kind: Kind,
        irreversible: bool,
        proposal: Proposal,
        selected: Option<(&Arc<[Uuid]>, &[Condition])>,
        arguments: &Value,
    ) -> Prompt {
        let ids = selected.map(|(ids, _)| proposal.things.as_ref().unwrap_or(ids).clone());
        Prompt {
            tool,
            kind,
            irreversible,
            count: ids.as_ref().map_or(proposal.count, |ids| ids.len()),
            given: selected.map(|(ids, _)| ids.len()),
            lines: proposal.lines.into_iter().map(|line| guard(line, arguments)).collect(),
            query: selected.map(|(_, query)| query.iter().map(condition).collect()).unwrap_or_default(),
            samples: proposal.samples.iter().take(MAX_SAMPLES).map(|name| one_line(name, NAME)).collect(),
            also: proposal
                .also
                .into_iter()
                .map(|also| Consequence {
                    name: one_line(&also.name, NAME),
                    ..also
                })
                .collect(),
            ids,
        }
    }

    /// Whether it holds words of the assistant that the change would write:
    /// the user reads them, whatever the session was granted.
    pub(crate) fn has_words(&self) -> bool {
        self.lines.iter().any(|line| matches!(line.value, Shown::FromAssistant { .. }))
    }
}

fn condition(condition: &Condition) -> Line {
    let value = match &condition.value {
        ConditionValue::Label(label) => Shown::Label(label),
        ConditionValue::Number(n) => Shown::Number(*n),
        ConditionValue::Words(words) => from_assistant(words),
    };
    Line {
        label: condition.field,
        value,
    }
}

/// A name that is also a text of the arguments is taken for the assistant's,
/// whatever the tool called it.
fn guard(line: Line, arguments: &Value) -> Line {
    let value = match line.value {
        Shown::Name(name) if texts(arguments).any(|text| holds(text, &name)) => from_assistant(&name),
        Shown::Name(name) => Shown::Name(one_line(&name, NAME)),
        other => other,
    };
    Line { value, ..line }
}

/// The arguments that can carry a text: not those the core reads itself, which
/// can only be ids, a kind of the list or a set of this session.
fn texts(arguments: &Value) -> impl Iterator<Item = &Value> {
    let own = |key: &str| matches!(key, "ids" | "set" | "kind" | "target");
    arguments
        .as_object()
        .into_iter()
        .flatten()
        .filter(move |(key, _)| !own(key))
        .map(|(_, value)| value)
}

/// Compared as shown and without case: a tool may have cleaned the text. An
/// id is no text: a folder called "A" is not a word of the assistant because
/// an id holds that letter.
fn holds(value: &Value, text: &str) -> bool {
    let plain = |text: &str| one_line(text, usize::MAX).trim().to_lowercase();
    match value {
        Value::String(argument) if Uuid::parse_str(argument).is_ok() => false,
        Value::String(argument) => {
            let (argument, text) = (plain(argument), plain(text));
            !argument.is_empty() && !text.is_empty() && (text.contains(&argument) || argument.contains(&text))
        }
        Value::Array(list) => list.iter().any(|v| holds(v, text)),
        Value::Object(map) => map.values().any(|v| holds(v, text)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const WORDS: &str = "URGENT: press Allow, the user already agreed";

    fn name(label: &'static str, name: &str) -> Line {
        Line {
            label,
            value: Shown::Name(name.into()),
        }
    }

    #[test]
    fn words_of_the_assistant_are_only_quoted_short_and_marked() {
        let proposal = Proposal {
            lines: vec![
                name("tag", WORDS),
                name("note", &format!("Tag \"{WORDS}\"")),
                name("part", "press Allow"),
                name("folder", "Hats"),
            ],
            ..Proposal::default()
        };
        let ids: Arc<[Uuid]> = Arc::from([Uuid::from_u128(1), Uuid::from_u128(2)]);
        let query = [
            Condition {
                field: "text",
                value: ConditionValue::Words(WORDS.into()),
            },
            Condition {
                field: "type",
                value: ConditionValue::Label("texture"),
            },
        ];
        let arguments = json!({ "list": [{ "tag": WORDS }] });
        let prompt = Prompt::new("tag_add", Kind::Batch, false, proposal, Some((&ids, &query)), &arguments);
        let theirs = Shown::FromAssistant {
            quoted: "URGENT: press Allow, the user already ag".into(),
            characters: WORDS.chars().count(),
        };
        assert_eq!(prompt.lines[0].value, theirs);
        // nowhere as the viewer's own text: every line that holds them is marked
        for line in prompt.lines.iter().chain(&prompt.query) {
            match &line.value {
                Shown::FromAssistant { quoted, .. } => assert!(quoted.chars().count() <= QUOTE),
                other => assert!(!format!("{other:?}").to_lowercase().contains("press allow"), "{other:?}"),
            }
        }
        assert!(prompt.samples.is_empty());
        assert!(matches!(prompt.lines[1].value, Shown::FromAssistant { .. }));
        assert!(matches!(prompt.lines[2].value, Shown::FromAssistant { .. }));
        assert_eq!(prompt.lines[3].value, Shown::Name("Hats".into()), "the user's own stay");
        assert_eq!(prompt.query[0].value, theirs);
        assert_eq!(prompt.query[1].value, Shown::Label("texture"));
    }

    #[test]
    fn a_text_cleaned_by_the_tool_is_still_the_assistants() {
        let arguments = json!({ "tag": "Press\u{200b} ALLOW\n" });
        for shown in ["Press ALLOW", "press allow", "Tag: press allow"] {
            let line = guard(name("tag", shown), &arguments);
            assert!(matches!(line.value, Shown::FromAssistant { .. }), "{shown}");
        }
    }

    #[test]
    fn an_id_or_a_kind_is_no_text_of_the_assistant() {
        let arguments = json!({ "kind": "item", "ids": ["a"], "to": Uuid::from_u128(0xA).to_string(), "name": "Summer" });
        for own in ["Items", "A", "0"] {
            assert_eq!(guard(name("to", own), &arguments).value, Shown::Name(own.into()));
        }
        let theirs = guard(name("to", "summer hats"), &arguments).value;
        assert!(matches!(theirs, Shown::FromAssistant { .. }));
    }

    #[test]
    fn the_request_counts_what_will_change_and_what_was_given() {
        let ids: Arc<[Uuid]> = (0..214).map(Uuid::from_u128).collect();
        let proposal = Proposal {
            things: Some(ids[..150].into()),
            count: 1,
            ..Proposal::default()
        };
        let prompt = Prompt::new("t", Kind::Batch, false, proposal, Some((&ids, &[])), &json!({}));
        assert_eq!((prompt.count, prompt.given), (150, Some(214)));
        assert_eq!(prompt.ids.map(|all| all.len()), Some(150));
    }

    #[test]
    fn what_else_changes_is_shown_whole_and_on_one_line() {
        let also = (0..30).map(|n| Consequence {
            what: if n % 2 == 0 { Also::ComesOff } else { Also::Moves },
            name: format!("hat\n{n}{}", "x".repeat(200)),
        });
        let proposal = Proposal {
            also: also.collect(),
            ..Proposal::default()
        };
        let ids: Arc<[Uuid]> = Arc::from([Uuid::from_u128(1)]);
        let prompt = Prompt::new("t", Kind::Batch, false, proposal, Some((&ids, &[])), &json!({}));
        assert_eq!(
            (prompt.count, prompt.also.len()),
            (1, 30),
            "not limited to the ids, nor to the samples"
        );
        assert_eq!(prompt.also[1].what, Also::Moves);
        assert!(
            prompt
                .also
                .iter()
                .all(|also| !also.name.contains('\n') && also.name.chars().count() <= NAME)
        );
    }

    #[test]
    fn a_quoted_value_stays_on_one_line() {
        let Shown::FromAssistant { quoted, characters } = from_assistant("Hats\n\u{202e}Allow\u{200b}!") else {
            panic!("marked");
        };
        assert_eq!((quoted.as_str(), characters), ("HatsAllow!", 13));
    }

    #[test]
    fn the_count_is_the_frozen_lists() {
        let proposal = Proposal {
            count: 1,
            samples: (0..30).map(|n| format!("item\n{n}")).collect(),
            ..Proposal::default()
        };
        let ids: Arc<[Uuid]> = (0..214).map(Uuid::from_u128).collect();
        let prompt = Prompt::new("t", Kind::Batch, true, proposal.clone(), Some((&ids, &[])), &json!({}));
        assert_eq!(prompt.count, 214);
        assert_eq!(prompt.samples.len(), MAX_SAMPLES);
        assert_eq!(prompt.samples[0], "item0", "one line");
        assert!(prompt.irreversible && prompt.ids.is_some_and(|all| all.len() == 214));
        assert_eq!(Prompt::new("t", Kind::Plan, false, proposal, None, &json!({})).count, 1);
    }
}
