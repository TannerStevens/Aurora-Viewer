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
const UNKNOWN_REMOVED: Refusal =
    Refusal::BadArguments("One of the tags to `remove` is not a tag of the user's: tags_list gives those there are.");
const NEITHER: Refusal = Refusal::BadArguments("Each of `changes` needs tags to `add` or to `remove`.");
const BOTH: Refusal = Refusal::BadArguments("The same tag may not be in `add` and in `remove` of one entry, nor for one item in two.");

/// What becomes of a tag on some items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Act {
    Tagged,
    Untagged,
}

impl Act {
    pub fn word(self) -> Word {
        match self {
            Act::Tagged => Word::Tagged,
            Act::Untagged => Word::Untagged,
        }
    }

    /// The word of what an undo makes of it.
    pub fn back(self) -> Word {
        match self {
            Act::Tagged => Word::Untagged,
            Act::Untagged => Word::Tagged,
        }
    }

    /// An item that has the tag, or not (`held`), is as this leaves it.
    pub fn is_done(self, held: bool) -> bool {
        held == (self == Act::Tagged)
    }
}

/// Something the call gave, and the item whose tags it shows: itself, or what
/// it links to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Item {
    pub id: Uuid,
    pub subject: Uuid,
}

/// A tag, and the items it goes on or comes off.
#[derive(Debug, Clone)]
pub(super) struct Given {
    pub act: Act,
    pub tag: TagPath,
    pub items: Vec<Item>,
}

/// What the user is asked to approve.
#[derive(Debug)]
pub(super) struct Plan {
    /// The tags to make, by path: each after the one above it.
    pub makes: Vec<TagPath>,
    /// Those that must be there.
    pub uses: Vec<TagPath>,
    /// Each tag once on each side, in the order of the call. None: the call
    /// only makes tags.
    pub gives: Vec<Given>,
    /// The same for what is as asked already: for the log.
    pub already: Vec<Given>,
}

/// Why one of the things given is not touched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Left {
    /// It has, or lacks, the tags as asked already.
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

/// The tags that one entry of a call puts on its things, and takes off them.
fn sides(tool: &str, entry: &Value) -> Result<Vec<(Act, Vec<TagPath>)>, Refusal> {
    let one = |act| Ok(vec![(act, read(entry.get("tags"))?)]);
    let side = |name: &str| match entry.get(name) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(list)) if list.is_empty() => Ok(Vec::new()),
        list => read(list),
    };
    match tool {
        "tags_assign" => one(Act::Tagged),
        "tags_unassign" => one(Act::Untagged),
        _ => {
            let (add, remove) = (side("add")?, side("remove")?);
            match () {
                () if add.is_empty() && remove.is_empty() => Err(NEITHER),
                () if add.iter().any(|tag| remove.contains(tag)) => Err(BOTH),
                () => Ok(vec![(Act::Tagged, add), (Act::Untagged, remove)]),
            }
        }
    }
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
fn makes<'a>(tags: &Tags, wanted: impl IntoIterator<Item = &'a TagPath>) -> Result<Vec<TagPath>, Refusal> {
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

/// A line that counts something, when there is some.
fn count_line(label: &'static str, count: usize) -> Option<Line> {
    let value = Shown::Number(count as i64);
    (count > 0).then_some(Line { label, value })
}

impl Plan {
    pub fn of(inv: &Inventory, call: &ApprovedCall) -> Result<(Plan, Proposal), Refusal> {
        match call.tool() {
            "tags_create" => Plan::create(&inv.tags, call.arguments()),
            "tags_change" | "tags_assign" | "tags_unassign" => Plan::change(inv, call),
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
            lines: count_line("left_tag_there", there).into_iter().collect(),
            ..Proposal::default()
        };
        let plan = Plan {
            uses: Vec::new(),
            makes,
            gives: Vec::new(),
            already: Vec::new(),
        };
        Ok((plan, proposal))
    }

    /// `tags_change`, and its two short forms.
    fn change(inv: &Inventory, call: &ApprovedCall) -> Result<(Plan, Proposal), Refusal> {
        let tags = &inv.tags;
        let entries = call
            .arguments()
            .get("changes")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        if entries.is_empty() {
            return Err(Refusal::BadArguments("Give `changes`: the tags, and the items they are for."));
        }
        let entries = entries
            .iter()
            .map(|entry| sides(call.tool(), entry))
            .collect::<Result<Vec<_>, _>>()?;
        let mut wanted: Vec<(Act, TagPath)> = Vec::new();
        let mut named: HashSet<&TagPath> = HashSet::new();
        for (act, list) in entries.iter().flatten() {
            for path in list {
                if wanted.iter().any(|(its, tag)| its == act && tag == path) {
                    continue;
                }
                wanted.push((*act, path.clone()));
                named.insert(path);
                if named.len() > MAX_TAGS {
                    return Err(TOO_MANY);
                }
            }
        }
        let of = |act: Act| wanted.iter().filter(move |(its, _)| *its == act).map(|(_, tag)| tag);
        if of(Act::Untagged).any(|tag| tags.find(tag).is_none()) {
            return Err(if call.tool() == "tags_change" { UNKNOWN_REMOVED } else { UNKNOWN });
        }
        let makes = makes(tags, of(Act::Tagged))?;
        let action = match (of(Act::Tagged).next(), of(Act::Untagged).next()) {
            (_, None) => "tags_assign",
            (None, _) => "tags_unassign",
            _ => "tags_change",
        };

        // each thing is judged once, however many tags and entries it is in
        let mut judged: HashMap<Uuid, Result<Uuid, Left>> = HashMap::new();
        // a link and what it points at are one, by the one given first
        let mut first: HashMap<Uuid, Uuid> = HashMap::new();
        for id in call.selections().iter().flat_map(|selection| selection.ids.iter()) {
            judged.entry(*id).or_insert_with(|| {
                let verdict = judge(inv, *id, call.friends_and_places());
                if let Ok(subject) = verdict {
                    first.entry(subject).or_insert(*id);
                }
                verdict
            });
            if judged.len() > MAX_THINGS {
                return Err(TOO_MUCH);
            }
        }
        let ids: Vec<Option<tags::TagId>> = wanted.iter().map(|(_, tag)| tags.find(tag)).collect();
        // the same tag on the other side: for other items, or refused
        let other = |(act, tag): &(Act, TagPath)| wanted.iter().position(|(its, path)| its != act && path == tag);
        let others: Vec<Option<usize>> = wanted.iter().map(other).collect();
        let empty = || -> Vec<Given> {
            wanted
                .iter()
                .map(|(act, tag)| Given {
                    act: *act,
                    tag: tag.clone(),
                    items: Vec::new(),
                })
                .collect()
        };
        let (mut gives, mut already) = (empty(), empty());
        let mut seen: HashSet<(usize, Uuid)> = HashSet::new();
        for (entry, selection) in entries.iter().zip(call.selections()) {
            for (act, path) in entry.iter().flat_map(|(act, list)| list.iter().map(move |path| (*act, path))) {
                let Some(n) = wanted.iter().position(|(its, tag)| *its == act && tag == path) else {
                    continue;
                };
                for id in selection.ids.iter() {
                    let Some(Ok(subject)) = judged.get(id) else { continue };
                    if !seen.insert((n, *subject)) {
                        continue;
                    }
                    if others[n].is_some_and(|other| seen.contains(&(other, *subject))) {
                        return Err(BOTH);
                    }
                    if seen.len() > MAX_PAIRS {
                        return Err(TOO_MUCH);
                    }
                    let as_asked = act.is_done(holds(tags, *subject, ids[n]));
                    let to = if as_asked { &mut already } else { &mut gives };
                    to[n].items.push(Item {
                        id: first.get(subject).copied().unwrap_or(*id),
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
        let proposal = request(inv, action, &gives, &made, &lefts, changed.len());
        let used = |given: &&Given| tags.find(&given.tag).is_some();
        let plan = Plan {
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
                judge(inv, item.id, friends_and_places) == Ok(item.subject) && !given.act.is_done(holds(&inv.tags, item.subject, tag))
            });
            for (list, items) in [(&mut done, go), (&mut left, stay)] {
                if !items.is_empty() {
                    let (act, tag) = (given.act, given.tag.clone());
                    list.push(Given { act, tag, items });
                }
            }
        }
        (done, left)
    }
}

/// The items that will have a tag and one under it, at least one of the two
/// put on them by this change: the one above says nothing more. It is told,
/// not refused.
fn doubled(tags: &Tags, gives: &[Given]) -> usize {
    #[derive(Default)]
    struct Change<'a> {
        gets: Vec<&'a TagPath>,
        loses: Vec<&'a TagPath>,
    }
    let mut changes: HashMap<Uuid, Change<'_>> = HashMap::new();
    for given in gives {
        for item in &given.items {
            let change = changes.entry(item.subject).or_default();
            match given.act {
                Act::Tagged => change.gets.push(&given.tag),
                Act::Untagged => change.loses.push(&given.tag),
            }
        }
    }
    let twice = |a: &TagPath, b: &TagPath| a != b && (a.is_or_under(b) || b.is_or_under(a));
    let doubled = |(subject, change): &(&Uuid, &Change<'_>)| {
        let has = tags.of(**subject).iter().map(|tag| tags.path(*tag));
        let mut stays = has.filter(|tag| !change.loses.contains(tag)).chain(change.gets.iter().copied());
        stays.any(|tag| change.gets.iter().any(|got| twice(got, tag)))
    };
    changes.iter().filter(doubled).count()
}

fn request(
    inv: &Inventory,
    action: &'static str,
    gives: &[Given],
    made: &[TagPath],
    lefts: &HashMap<Left, usize>,
    things: usize,
) -> Proposal {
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
            diff.push(match given.act {
                Act::Untagged => Delta::own(item.id, tag.clone(), Place::Nowhere),
                Act::Tagged => Delta::own(item.id, Place::Nowhere, tag.clone()),
            });
        }
    }
    let as_asked = match action {
        "tags_assign" => "left_tagged",
        "tags_unassign" => "left_not_tagged",
        _ => "left_as_asked",
    };
    let left = [
        (as_asked, Left::Already),
        ("left_not_taggable", Left::CannotHave),
        ("left_protected", Left::Protected),
        ("left_unknown", Left::Unknown),
    ];
    Proposal {
        action,
        diff: Some(diff),
        makes: made.iter().map(|tag| place(&inv.tags, tag)).collect(),
        sources,
        lines: count_line("tag_and_under", doubled(&inv.tags, gives))
            .into_iter()
            .chain(
                left.into_iter()
                    .filter_map(|(label, why)| count_line(label, lefts.get(&why).copied().unwrap_or(0))),
            )
            .collect(),
        // each tag on each thing is one change, for the small ones; the core
        // counts the tags made
        carried: u32::try_from(pairs - things).unwrap_or(u32::MAX),
        ..Proposal::default()
    }
}
