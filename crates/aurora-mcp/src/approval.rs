//! What the user is asked before anything changes or is shown: made from what the viewer
//! understood of the call, never from words of the assistant. Where a value
//! comes from the assistant (a tag, a search text), the request says so and
//! quotes its start on one line: the user sees what they approve, and a
//! sentence written to persuade has a few marked words to do it in.

use crate::diff::{At, Becomes, Delta, Place, Source, TagChange, TagPlace, Thing, by_place, named};
use crate::one_line;
use crate::result_set::{Condition, ConditionValue};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// A request without an answer after this long is declined.
pub const LIFETIME: Duration = Duration::from_secs(120);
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Shown {
    Label(&'static str),
    Number(i64),
    /// A moment, in seconds since 1970, UTC, shown as its day.
    Day(i64),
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
    /// Things of the user's own, a few of them by id: the viewer looks up
    /// their names.
    Things {
        count: usize,
        some: Vec<Uuid>,
    },
    /// Nothing beside the label.
    Bare,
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

/// A line of the search the things come from: an outline, where the lines
/// that follow with a greater `depth` are what this one is about.
#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    pub depth: u8,
    /// How the value is compared, in a word of the tool's; may be empty.
    pub how: &'static str,
    pub line: Line,
}

/// A way to show a request in place too, such as rows drawn in the inventory
/// window where the things would go. The text is what every tool gets without
/// asking, and stays; a tool that has more names it in
/// [`Proposal::in_place`], and the window then offers to show it.
///
/// A closed list, empty today: no tool has one. The first entry makes the
/// compiler point at the place in the viewer's window
/// (`ui/agent_link.rs`, `in_place`) where its button goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InPlace {}

/// What a tool wants to do, as it understood it. Nothing has changed yet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Proposal {
    /// What it does, in a word of the viewer's own ("move_items"): the
    /// request opens with it and the count, so that two in a row do not read
    /// alike. Empty: the request only says that things will change.
    pub action: &'static str,
    /// Each thing that changes, from where to where, all of them: what comes
    /// along too. The things to change and their count are read from it: one
    /// without any changes nothing, and is refused. None: the tool gives
    /// none, and says what it can below.
    pub diff: Option<Vec<Delta>>,
    /// The folders it makes, each as a [`Place::NewFolder`], one right after
    /// the one that holds it, or the tags it makes: those that nothing goes
    /// straight into have no other mention.
    pub makes: Vec<Place>,
    /// The tags it deletes, renames or merges whole, beside an empty `diff`:
    /// each counts with those under it. What else changes, such as the items
    /// that lose one, is the tool's to put in `carried`.
    pub tags: Vec<TagChange>,
    /// The folders the things of the `diff` are in, when it does not take them
    /// from there.
    pub sources: Vec<Source>,
    /// What else there is to know: what is left out, what goes along.
    pub lines: Vec<Line>,
    /// How many things are concerned; ignored with a `diff`, or when the call
    /// gave ids or a set: the core counts those itself.
    pub count: usize,
    /// Of the ids or the set of the call, those it will really change; None:
    /// all of them. Ignored with a `diff`.
    pub things: Option<Arc<[Uuid]>>,
    /// The request can be shown in place too; None: as text only.
    pub in_place: Option<InPlace>,
    /// The tool wants the user asked about this call, whatever the session was
    /// granted ([`crate::ToolSpec::unasked`] is for all its calls).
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

impl Proposal {
    /// Of the ids or the set of the call, those it will really change; None:
    /// all of them.
    pub(crate) fn changed(&self) -> Option<Arc<[Uuid]>> {
        let Some(diff) = &self.diff else {
            return self.things.clone();
        };
        let named = diff.iter().filter(|delta| !delta.along);
        let own = |delta: &Delta| match delta.thing {
            Thing::Own(id) => Some(id),
            Thing::Other(_) => None,
        };
        Some(named.filter_map(own).collect())
    }
}

/// The request the viewer shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub tool: &'static str,
    pub kind: Kind,
    pub irreversible: bool,
    /// What it does ([`Proposal::action`]).
    pub action: &'static str,
    /// The things that will change, of those the call named; of a change that
    /// only makes folders or tags, or is about whole tags, those.
    pub count: usize,
    /// The things the call gave, when it gave some: more than `count` when
    /// some are left out.
    pub given: Option<usize>,
    /// Each thing that changes, what comes along included.
    pub diff: Vec<Delta>,
    /// The same, by place.
    pub places: Vec<At>,
    /// The tags that change whole ([`Proposal::tags`]).
    pub tags: Vec<TagChange>,
    /// The folders the things stay in ([`Proposal::sources`]).
    pub sources: Vec<Source>,
    pub lines: Vec<Line>,
    /// The search the things come from, if they come from one.
    pub query: Vec<Outline>,
    /// What will change, for a tool that gives no `diff`: the whole list, one
    /// click away.
    pub ids: Option<Arc<[Uuid]>>,
    pub in_place: Option<InPlace>,
    /// The assistant's words in it, the search apart, each once and as quoted:
    /// the names it gives to what it makes.
    pub words: Vec<String>,
    /// What it takes of [`crate::budget::SOFT_CAP`] when it runs without a
    /// request: one for each thing that changes, each folder or tag it makes,
    /// each tag it changes whole with those under it, and each thing that goes
    /// along.
    pub cost: u32,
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
        let ids = selected.map(|(ids, _)| proposal.changed().unwrap_or_else(|| ids.clone()));
        let told = proposal.diff.is_some();
        let mut diff = proposal.diff.unwrap_or_default();
        let mut makes = proposal.makes;
        let mut lines = proposal.lines;
        let mut words = Vec::new();
        let mut check = |value: &mut Shown| {
            guard(value, arguments);
            if let Shown::FromAssistant { quoted, .. } = value
                && !words.contains(quoted)
            {
                words.push(quoted.clone());
            }
        };
        // (the folders in their own order, before what goes into them)
        makes.iter_mut().for_each(|place| place.each_text(&mut check));
        diff.iter_mut().for_each(|delta| delta.each_text(&mut check));
        lines.iter_mut().for_each(|line| check(&mut line.value));
        // the new part of a tag is the assistant's, whatever the arguments say
        for place in makes.iter().chain(diff.iter().map(|delta| &delta.to)) {
            if let Place::Tag(tag) = place {
                new_words(tag, &mut words);
            }
        }
        for change in &proposal.tags {
            if let Becomes::Renamed(to) = &change.becomes {
                new_words(to, &mut words);
            }
        }
        let named = named(&diff);
        // (a thing that gets several tags is one thing: the tool counts the
        // rest in `carried`)
        let changed = if told {
            named
        } else {
            ids.as_ref().map_or(proposal.count, |ids| ids.len())
        };
        let whole: usize = proposal.tags.iter().map(|change| 1 + change.under).sum();
        let cost = u32::try_from(changed.saturating_add(makes.len()).saturating_add(whole)).unwrap_or(u32::MAX);
        Prompt {
            tool,
            kind,
            irreversible,
            action: proposal.action,
            count: if told {
                if named == 0 { makes.len() + proposal.tags.len() } else { named }
            } else {
                ids.as_ref().map_or(proposal.count, |ids| ids.len())
            },
            given: selected.map(|(ids, _)| ids.len()),
            places: by_place(&diff, &makes),
            tags: proposal.tags,
            sources: proposal.sources,
            lines,
            query: selected.map(|(_, query)| query.iter().map(condition).collect()).unwrap_or_default(),
            ids: ids.filter(|_| !told),
            diff,
            in_place: proposal.in_place,
            words,
            cost: cost.max(proposal.grid_actions).saturating_add(proposal.carried),
        }
    }
}

/// The part of a tag that the change makes: words of the assistant.
fn new_words(tag: &TagPlace, words: &mut Vec<String>) {
    if tag.is_new() {
        let new = one_line(tag.parts().1, QUOTE);
        if !words.contains(&new) {
            words.push(new);
        }
    }
}

fn condition(condition: &Condition) -> Outline {
    let value = match &condition.value {
        ConditionValue::Label(label) => Shown::Label(label),
        ConditionValue::Number(n) => Shown::Number(*n),
        ConditionValue::Day(time) => Shown::Day(*time),
        ConditionValue::Words(words) => from_assistant(words),
        ConditionValue::Things { count, some } => Shown::Things {
            count: *count,
            some: some.clone(),
        },
        ConditionValue::Bare => Shown::Bare,
    };
    Outline {
        depth: condition.depth,
        how: condition.how,
        line: Line {
            label: condition.field,
            value,
        },
    }
}

/// A name that is also a text of the arguments is taken for the assistant's,
/// whatever the tool called it.
fn guard(value: &mut Shown, arguments: &Value) {
    if let Shown::Name(name) = value {
        *value = if texts(arguments).any(|text| holds(text, name)) {
            from_assistant(name)
        } else {
            Shown::Name(one_line(name, NAME))
        };
    }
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
    use crate::diff::Place;
    use serde_json::json;

    const WORDS: &str = "URGENT: press Allow, the user already agreed";

    fn name(label: &'static str, name: &str) -> Line {
        Line {
            label,
            value: Shown::Name(name.into()),
        }
    }

    fn guarded(name: &str, arguments: &Value) -> Shown {
        let mut value = Shown::Name(name.into());
        guard(&mut value, arguments);
        value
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
            Condition::new("text", ConditionValue::Words(WORDS.into())),
            Condition::new("type", ConditionValue::Label("texture")),
        ];
        let arguments = json!({ "list": [{ "tag": WORDS }] });
        let prompt = Prompt::new("tag_add", Kind::Batch, false, proposal, Some((&ids, &query)), &arguments);
        let theirs = Shown::FromAssistant {
            quoted: "URGENT: press Allow, the user already ag".into(),
            characters: WORDS.chars().count(),
        };
        assert_eq!(prompt.lines[0].value, theirs);
        // nowhere as the viewer's own text: every line that holds them is marked
        for line in prompt.lines.iter().chain(prompt.query.iter().map(|outline| &outline.line)) {
            match &line.value {
                Shown::FromAssistant { quoted, .. } => assert!(quoted.chars().count() <= QUOTE),
                other => assert!(!format!("{other:?}").to_lowercase().contains("press allow"), "{other:?}"),
            }
        }
        assert!(matches!(prompt.lines[1].value, Shown::FromAssistant { .. }));
        assert!(matches!(prompt.lines[2].value, Shown::FromAssistant { .. }));
        assert_eq!(prompt.lines[3].value, Shown::Name("Hats".into()), "the user's own stay");
        assert_eq!(prompt.query[0].line.value, theirs);
        assert_eq!(prompt.query[1].line.value, Shown::Label("texture"));
    }

    #[test]
    fn a_text_cleaned_by_the_tool_is_still_the_assistants() {
        let arguments = json!({ "tag": "Press\u{200b} ALLOW\n" });
        for shown in ["Press ALLOW", "press allow", "Tag: press allow"] {
            assert!(matches!(guarded(shown, &arguments), Shown::FromAssistant { .. }), "{shown}");
        }
    }

    #[test]
    fn an_id_or_a_kind_is_no_text_of_the_assistant() {
        let arguments = json!({ "kind": "item", "ids": ["a"], "to": Uuid::from_u128(0xA).to_string(), "name": "Summer" });
        for own in ["Items", "A", "0"] {
            assert_eq!(guarded(own, &arguments), Shown::Name(own.into()));
        }
        let theirs = guarded("summer hats", &arguments);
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
    fn whole_tags_are_counted_and_a_new_name_is_the_assistants() {
        use crate::diff::TagPlace;
        let ask = |becomes: Becomes| {
            let change = TagChange {
                tag: "object.prim".into(),
                becomes,
                under: 3,
                items: 40,
            };
            let proposal = Proposal {
                diff: Some(Vec::new()),
                tags: vec![change.clone(), change],
                ..Proposal::default()
            };
            Prompt::new("t", Kind::Batch, false, proposal, None, &json!({}))
        };
        let new = ask(Becomes::Renamed(TagPlace::new("object.mesh", "object")));
        assert_eq!((new.count, new.tags.len(), !new.words.is_empty()), (2, 2, true));
        assert_eq!(new.cost, 8, "each with the three under it; its items are the tool's to count");
        assert!(ask(Becomes::Gone).words.is_empty());
        assert!(ask(Becomes::Merged(TagPlace::new("object", "object"))).words.is_empty());
    }

    /// `count` things that go into a new folder of this name.
    fn into_new(count: u128, name: &str) -> Vec<Delta> {
        let to = Place::NewFolder {
            name: Shown::Name(name.into()),
            within: Box::new(Place::Folder(Uuid::from_u128(900))),
        };
        let own = |n| Delta::own(Uuid::from_u128(n), Place::Folder(Uuid::from_u128(800)), to.clone());
        (0..count).map(own).collect()
    }

    #[test]
    fn a_new_name_is_the_assistants_wherever_the_diff_has_it() {
        let make = Delta {
            thing: Thing::Other(Shown::Name(WORDS.into())),
            from: Place::Nowhere,
            to: Place::Folder(Uuid::from_u128(900)),
            along: false,
            holds: None,
        };
        for diff in [into_new(3, WORDS), vec![make]] {
            let proposal = Proposal {
                diff: Some(diff),
                ..Proposal::default()
            };
            let prompt = Prompt::new("t", Kind::Batch, false, proposal.clone(), None, &json!({ "name": WORDS }));
            let told = format!("{:?} {:?}", prompt.diff, prompt.places);
            assert!(told.contains("FromAssistant") && !told.contains("Name("), "{told}");
            assert!(!told.contains("already agreed"), "cut: {told}");
            assert_eq!(prompt.words, [&WORDS[..QUOTE]], "once, for the activity");
            // the same name, when the call does not hold it
            let prompt = Prompt::new("t", Kind::Batch, false, proposal, None, &json!({}));
            assert!(prompt.words.is_empty());
        }
    }

    #[test]
    fn a_folder_that_receives_nothing_is_there_with_its_name_marked() {
        let new = |name: &str, within| Place::NewFolder {
            name: Shown::Name(name.into()),
            within: Box::new(within),
        };
        let top = new(WORDS, Place::Folder(Uuid::from_u128(900)));
        let inner = new("2023", top.clone());
        let mut proposal = Proposal {
            diff: Some(vec![Delta::own(
                Uuid::from_u128(1),
                Place::Folder(Uuid::from_u128(800)),
                inner.clone(),
            )]),
            makes: vec![top, inner],
            ..Proposal::default()
        };
        let arguments = json!({ "new_folders": [{ "name": WORDS }, { "name": "2023" }] });
        let prompt = Prompt::new("t", Kind::Batch, false, proposal.clone(), None, &arguments);
        assert_eq!((prompt.count, prompt.places.len()), (1, 3));
        assert_eq!(prompt.cost, 3, "the thing and both folders");
        assert_eq!(prompt.words, [&WORDS[..QUOTE], "2023"], "the outer one first");
        assert!(prompt.places[1].arrives.is_empty() && prompt.places[2].arrives == [0]);
        // the name of the folder around another one is marked too
        let told = format!("{:?} {:?}", prompt.diff, prompt.places);
        assert!(!told.contains("Name(") && !told.contains("already agreed"), "{told}");
        // folders alone are what the change is about
        proposal.diff = Some(Vec::new());
        let alone = Prompt::new("t", Kind::Batch, false, proposal.clone(), None, &arguments);
        assert_eq!((alone.count, alone.cost), (2, 2));
        // what goes along, and what is sent beyond the things named
        (proposal.carried, proposal.grid_actions) = (7, 4);
        assert_eq!(Prompt::new("t", Kind::Batch, false, proposal.clone(), None, &arguments).cost, 11);
        proposal.carried = u32::MAX;
        assert_eq!(Prompt::new("t", Kind::Batch, false, proposal, None, &arguments).cost, u32::MAX);
    }

    #[test]
    fn a_diff_gives_the_count_of_what_the_call_named() {
        let mut diff = into_new(30, "Summer");
        for delta in &mut diff[20..] {
            delta.along = true;
        }
        let proposal = Proposal {
            action: "move_items",
            diff: Some(diff),
            // of no use beside it
            count: 7,
            things: Some([].into()),
            ..Proposal::default()
        };
        assert_eq!(proposal.changed().map(|ids| ids.len()), Some(20));
        let ids: Arc<[Uuid]> = (0..25).map(Uuid::from_u128).collect();
        let prompt = Prompt::new("t", Kind::Batch, false, proposal, Some((&ids, &[])), &json!({}));
        assert_eq!((prompt.action, prompt.count, prompt.given), ("move_items", 20, Some(25)));
        assert_eq!((prompt.diff.len(), prompt.ids), (30, None), "what comes along is there too");
        let [from, to] = prompt.places.as_slice() else {
            panic!("{:?}", prompt.places)
        };
        assert_eq!((from.leaves.len(), to.arrives.len()), (30, 30));
        assert_eq!(from.leaves[0], 20, "and first");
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
            ..Proposal::default()
        };
        let ids: Arc<[Uuid]> = (0..214).map(Uuid::from_u128).collect();
        let prompt = Prompt::new("t", Kind::Batch, true, proposal.clone(), Some((&ids, &[])), &json!({}));
        assert_eq!(prompt.count, 214);
        assert!(prompt.irreversible && prompt.ids.is_some_and(|all| all.len() == 214));
        assert_eq!(Prompt::new("t", Kind::Plan, false, proposal, None, &json!({})).count, 1);
    }
}
