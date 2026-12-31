//! What a call asks for the tags, checked and turned into one plan, and the
//! request the user reads.

use super::{Word, personal};
use crate::world::inventory::Inventory;
use crate::world::inventory::tags::{self, TagPath, Tags};
use aurora_mcp::approval::{Line, Proposal, Shown};
use aurora_mcp::diff::{Delta, Place, Source, TagPlace};
use aurora_mcp::result_set::MAX_IDS;
use aurora_mcp::{ApprovedCall, Refusal};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// The tags one call names, or makes with those above them.
pub(super) const MAX_TAGS: usize = 100;
/// The things one call looks at: as many as the largest result set.
const MAX_THINGS: usize = MAX_IDS;
/// The tags put on or taken off by one call, one for each thing and tag.
const MAX_PAIRS: usize = 100_000;
/// The accents and vowel signs on one letter: Thai and Hindi words have up to
/// two or three, a pile of them runs over the lines above and below.
const MAX_MARKS: usize = 3;

pub(super) const PATH: Refusal = Refusal::BadArguments(
    "One of the tags given is not a tag: a path of 1 to 8 parts between dots, each of letters, digits, - and _, 48 characters at most, \
200 in all.",
);
pub(super) const HIDDEN: Refusal =
    Refusal::BadArguments("A new tag may not hold a letter that shows nothing, nor a pile of accents on one letter.");
const TOO_MANY: Refusal = Refusal::BadArguments("One call names, or makes with those above them, 100 tags at most.");
const TOO_MUCH: Refusal =
    Refusal::BadArguments("One call changes 50000 items at most, and 100000 tags on them in all: ask for the rest in another one.");
pub(super) const UNKNOWN: Refusal = Refusal::BadArguments("One of `tags` is not a tag of the user's: tags_list gives those there are.");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Act {
    Made,
    Tagged,
    Untagged,
}

impl Act {
    pub fn word(self) -> Word {
        match self {
            Act::Made => Word::TagMade,
            Act::Tagged => Word::Tagged,
            Act::Untagged => Word::Untagged,
        }
    }
}

/// Something the call gave, and the item whose tags it shows: itself, or what
/// it links to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Item {
    pub id: Uuid,
    pub subject: Uuid,
}

/// A tag and items.
#[derive(Debug, Clone)]
pub(super) struct Given {
    pub tag: TagPath,
    pub items: Vec<Item>,
}

/// What the user is asked to approve.
#[derive(Debug)]
pub(super) struct Plan {
    pub act: Act,
    /// The tags to make, by path: each after the one above it.
    pub makes: Vec<TagPath>,
    /// Those that must be there.
    pub uses: Vec<TagPath>,
    /// Each tag once, in the order of the call, and what it goes on or comes
    /// off.
    pub gives: Vec<Given>,
    /// The same for what is as asked already: for the log.
    pub already: Vec<Given>,
}

/// Why one of the things given is not touched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Left {
    /// It has, or lacks, all the tags asked for it already.
    Already,
    /// A folder, or in the Trash.
    CannotHave,
    Protected,
    Unknown,
}

/// The item a thing given stands for, when it may be tagged.
fn judge(inv: &Inventory, id: Uuid, friends_and_places: bool) -> Result<Uuid, Left> {
    let Some(item) = inv.items.get(&id) else {
        return Err(if inv.folders.contains_key(&id) {
            Left::CannotHave
        } else {
            Left::Unknown
        });
    };
    if !friends_and_places && personal(inv, item) {
        return Err(Left::Protected);
    }
    tags::taggable(inv, id).ok_or(Left::CannotHave)
}

fn holds(tags: &Tags, subject: Uuid, tag: Option<tags::TagId>) -> bool {
    tag.is_some_and(|tag| tags.of(subject).contains(&tag))
}

/// The paths of one list, as the tags write them.
pub(super) fn read(list: Option<&Value>) -> Result<Vec<TagPath>, Refusal> {
    let list = list.and_then(Value::as_array).filter(|list| !list.is_empty()).ok_or(PATH)?;
    if list.len() > MAX_TAGS {
        return Err(TOO_MANY);
    }
    let path = |value: &Value| value.as_str().and_then(|path| TagPath::parse(path).ok()).ok_or(PATH);
    list.iter().map(path).collect()
}

/// What the user reads is what the tag is: a letter that shows nothing, or
/// accents piled on one letter, is no word of any language.
pub(super) fn readable(text: &str) -> bool {
    let empty = |c: char| {
        matches!(c, '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{ffa0}' | '\u{e0100}'..='\u{e01ef}')
    };
    let mut marks = 0;
    text.chars().all(|c| {
        // (a tag holds letters, digits, `-`, `_`, dots, and marks)
        marks = if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
            0
        } else {
            marks + 1
        };
        !empty(c) && marks <= MAX_MARKS
    })
}

/// The part of `path` that is there: the nearest tag above it, or itself.
pub(super) fn known<'a>(tags: &Tags, path: &'a TagPath) -> &'a str {
    let mut at = Some(path.clone());
    while let Some(tag) = at {
        if tags.find(&tag).is_some() {
            return path.as_str().get(..tag.as_str().len()).unwrap_or_default();
        }
        at = tag.parent();
    }
    ""
}

/// The tags to make for `wanted`, those above them included, by path.
fn makes(tags: &Tags, wanted: &[TagPath]) -> Result<Vec<TagPath>, Refusal> {
    let mut makes: HashSet<TagPath> = HashSet::new();
    for path in wanted {
        if !readable(path.as_str().strip_prefix(known(tags, path)).unwrap_or(path.as_str())) {
            return Err(HIDDEN);
        }
        let mut at = Some(path.clone());
        while let Some(tag) = at.filter(|tag| tags.find(tag).is_none()) {
            at = tag.parent();
            makes.insert(tag);
        }
    }
    if makes.len() > MAX_TAGS {
        return Err(TOO_MANY);
    }
    let mut makes: Vec<TagPath> = makes.into_iter().collect();
    makes.sort_unstable();
    Ok(makes)
}

fn place(tags: &Tags, path: &TagPath) -> Place {
    Place::Tag(TagPlace::new(path.as_str(), known(tags, path)))
}

/// A line that counts what is left out, when something is.
fn left_line(label: &'static str, count: usize) -> Option<Line> {
    let value = Shown::Number(count as i64);
    (count > 0).then_some(Line { label, value })
}

impl Plan {
    pub fn of(inv: &Inventory, call: &ApprovedCall) -> Result<(Plan, Proposal), Refusal> {
        match call.tool() {
            "tags_create" => Plan::create(&inv.tags, call.arguments()),
            "tags_assign" => Plan::change(inv, call, Act::Tagged),
            "tags_unassign" => Plan::change(inv, call, Act::Untagged),
            _ => Err(Refusal::UnknownTool),
        }
    }

    fn create(tags: &Tags, args: &Value) -> Result<(Plan, Proposal), Refusal> {
        let mut wanted = read(args.get("tags"))?;
        wanted.sort_unstable();
        wanted.dedup();
        let makes = makes(tags, &wanted)?;
        if makes.is_empty() {
            return Err(Refusal::NothingToChange);
        }
        let there = wanted.iter().filter(|tag| tags.find(tag).is_some()).count();
        let proposal = Proposal {
            action: "tags_create",
            diff: Some(Vec::new()),
            makes: makes.iter().map(|tag| place(tags, tag)).collect(),
            lines: left_line("left_tag_there", there).into_iter().collect(),
            ask: true,
            ..Proposal::default()
        };
        let plan = Plan {
            act: Act::Made,
            uses: Vec::new(),
            makes,
            gives: Vec::new(),
            already: Vec::new(),
        };
        Ok((plan, proposal))
    }

    fn change(inv: &Inventory, call: &ApprovedCall, act: Act) -> Result<(Plan, Proposal), Refusal> {
        let tags = &inv.tags;
        let entries = call
            .arguments()
            .get("changes")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        if entries.is_empty() {
            return Err(Refusal::BadArguments("Give `changes`: the tags, and the items they are for."));
        }
        let lists = entries.iter().map(|entry| read(entry.get("tags"))).collect::<Result<Vec<_>, _>>()?;
        let mut wanted: Vec<TagPath> = Vec::new();
        for path in lists.iter().flatten() {
            if !wanted.contains(path) {
                wanted.push(path.clone());
                if wanted.len() > MAX_TAGS {
                    return Err(TOO_MANY);
                }
            }
        }
        let makes = makes(tags, &wanted)?;
        if act == Act::Untagged && !makes.is_empty() {
            return Err(UNKNOWN);
        }

        // each thing is judged once, however many tags and entries it is in
        let mut judged: HashMap<Uuid, Result<Uuid, Left>> = HashMap::new();
        let mut order: Vec<Uuid> = Vec::new();
        for id in call.selections().iter().flat_map(|selection| selection.ids.iter()) {
            judged.entry(*id).or_insert_with(|| {
                order.push(*id);
                judge(inv, *id, call.friends_and_places())
            });
            if judged.len() > MAX_THINGS {
                return Err(TOO_MUCH);
            }
        }
        let ids: Vec<Option<tags::TagId>> = wanted.iter().map(|tag| tags.find(tag)).collect();
        let empty = || -> Vec<Given> {
            wanted
                .iter()
                .map(|tag| Given {
                    tag: tag.clone(),
                    items: Vec::new(),
                })
                .collect()
        };
        let (mut gives, mut already) = (empty(), empty());
        // (a link and what it points at are one)
        let mut seen: HashSet<(usize, Uuid)> = HashSet::new();
        let mut pairs = 0;
        for (list, selection) in lists.iter().zip(call.selections()) {
            for path in list {
                let Some(n) = wanted.iter().position(|tag| tag == path) else {
                    continue;
                };
                for id in selection.ids.iter() {
                    let Some(Ok(subject)) = judged.get(id) else { continue };
                    if !seen.insert((n, *subject)) {
                        continue;
                    }
                    pairs += 1;
                    if pairs > MAX_PAIRS {
                        return Err(TOO_MUCH);
                    }
                    let as_asked = holds(tags, *subject, ids[n]) == (act == Act::Tagged);
                    let to = if as_asked { &mut already } else { &mut gives };
                    to[n].items.push(Item {
                        id: *id,
                        subject: *subject,
                    });
                }
            }
        }
        for list in [&mut gives, &mut already] {
            list.retain(|given| !given.items.is_empty());
        }

        let mut lefts: HashMap<Left, usize> = HashMap::new();
        for why in judged.values().filter_map(|verdict| verdict.err()) {
            *lefts.entry(why).or_default() += 1;
        }
        let changed: HashSet<Uuid> = gives.iter().flat_map(|given| &given.items).map(|item| item.subject).collect();
        let same: HashSet<Uuid> = already.iter().flat_map(|given| &given.items).map(|item| item.subject).collect();
        lefts.insert(Left::Already, same.difference(&changed).count());

        // a tag nothing goes on is not made: all its items have it, or none may
        let made: Vec<TagPath> = makes
            .into_iter()
            .filter(|tag| gives.iter().any(|given| given.tag.is_or_under(tag)))
            .collect();
        let proposal = request(inv, act, &gives, &made, &lefts, changed.len());
        let used = |given: &&Given| tags.find(&given.tag).is_some();
        let plan = Plan {
            act,
            uses: gives.iter().filter(used).map(|given| given.tag.clone()).collect(),
            makes: made,
            gives,
            already,
        };
        Ok((plan, proposal))
    }

    /// The tags the user read as new would be the ones made, and no other.
    pub fn still_holds(&self, tags: &Tags) -> bool {
        let there = |tag: &TagPath| tags.find(tag).is_some();
        let above = |tag: &TagPath| tag.parent().is_none_or(|above| there(&above) || self.makes.contains(&above));
        self.uses.iter().all(there) && self.makes.iter().all(|tag| !there(tag) && above(tag))
    }

    /// The same, by what the inventory and the tags are now: what the user put
    /// in the Trash, tagged or untagged while they read is left as it is.
    pub fn now(&self, inv: &Inventory, friends_and_places: bool) -> (Vec<Given>, Vec<Given>) {
        let (mut done, mut left) = (Vec::with_capacity(self.gives.len()), self.already.clone());
        for given in &self.gives {
            let tag = inv.tags.find(&given.tag);
            let (go, stay): (Vec<Item>, Vec<Item>) = given.items.iter().partition(|item| {
                judge(inv, item.id, friends_and_places) == Ok(item.subject)
                    && holds(&inv.tags, item.subject, tag) != (self.act == Act::Tagged)
            });
            for (list, items) in [(&mut done, go), (&mut left, stay)] {
                if !items.is_empty() {
                    let tag = given.tag.clone();
                    list.push(Given { tag, items });
                }
            }
        }
        (done, left)
    }
}

fn request(inv: &Inventory, act: Act, gives: &[Given], made: &[TagPath], lefts: &HashMap<Left, usize>, things: usize) -> Proposal {
    let pairs = gives.iter().map(|given| given.items.len()).sum::<usize>();
    let mut diff = Vec::with_capacity(pairs);
    let mut sources: Vec<Source> = Vec::new();
    let mut folders: HashMap<Uuid, usize> = HashMap::new();
    let mut seen: HashSet<Uuid> = HashSet::with_capacity(things);
    for given in gives {
        let tag = place(&inv.tags, &given.tag);
        for item in &given.items {
            // where each thing is, once: it stays there
            if let Some(it) = inv.items.get(&item.id).filter(|_| seen.insert(item.subject)) {
                let at = *folders.entry(it.parent).or_insert_with(|| {
                    sources.push(Source {
                        folder: it.parent,
                        things: Vec::new(),
                    });
                    sources.len() - 1
                });
                sources[at].things.push(diff.len());
            }
            diff.push(match act {
                Act::Untagged => Delta::own(item.id, tag.clone(), Place::Nowhere),
                Act::Made | Act::Tagged => Delta::own(item.id, Place::Nowhere, tag.clone()),
            });
        }
    }
    let left = [
        (if act == Act::Tagged { "left_tagged" } else { "left_not_tagged" }, Left::Already),
        ("left_not_taggable", Left::CannotHave),
        ("left_protected", Left::Protected),
        ("left_unknown", Left::Unknown),
    ];
    Proposal {
        action: if act == Act::Tagged { "tags_assign" } else { "tags_unassign" },
        diff: Some(diff),
        makes: made.iter().map(|tag| place(&inv.tags, tag)).collect(),
        sources,
        lines: left
            .into_iter()
            .filter_map(|(label, why)| left_line(label, lefts.get(&why).copied().unwrap_or(0)))
            .collect(),
        ask: !made.is_empty(),
        // each tag on each thing is one change, for the small ones
        carried: u32::try_from(pairs - things).unwrap_or(u32::MAX),
        ..Proposal::default()
    }
}
