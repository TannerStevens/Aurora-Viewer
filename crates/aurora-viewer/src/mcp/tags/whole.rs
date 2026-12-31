//! What a call asks for whole tags, each with what is under it: delete them,
//! rename them, join one to another. The tags' own rules judge it, on a copy
//! of the paths alone, before the user is asked, and once more when they have
//! answered: what is done is what they read, or nothing.

use super::plan::{HIDDEN, MAX_TAGS, PATH, UNKNOWN, known, read, readable};
use super::{Did, Word, kinds};
use crate::world::inventory::Inventory;
use crate::world::inventory::tags::{Change, PathError, Refused, StepId, TagId, TagPath, Tags};
use aurora_mcp::approval::Proposal;
use aurora_mcp::diff::{Becomes, TagChange, TagPlace};
use aurora_mcp::{ApprovedCall, Refusal};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

const NEW_PATH: Refusal = Refusal::BadArguments(
    "One of `to` is not a tag: a whole path of 1 to 8 parts between dots, each of letters, digits, - and _, 48 characters at \
most, 200 in all.",
);
const TOO_MANY: Refusal = Refusal::BadArguments("One call renames 100 tags at most.");
const NO_TAG: Refusal = Refusal::BadArguments("One of the tags to change is not a tag of the user's: tags_list gives those there are.");
const NO_INTO: Refusal =
    Refusal::BadArguments("`into` is not a tag of the user's. To give `from` a name that no tag has, use tags_rename.");
const EXISTS: Refusal = Refusal::BadArguments("A tag has one of the new names already. To join the two, use tags_merge.");
const INTO_ITSELF: Refusal = Refusal::BadArguments("A tag cannot go under itself.");
const TOO_DEEP: Refusal = Refusal::BadArguments("A tag, or one under it, would be more than 8 levels deep.");
const TOO_LONG: Refusal = Refusal::BadArguments("The path of a tag, or of one under it, would be longer than 200 characters.");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Act {
    Delete,
    Rename,
    Merge,
}

/// One tag, and what becomes of it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Move {
    tag: TagPath,
    /// Its new name, or the tag it joins.
    to: Option<TagPath>,
    /// The tags under it, by path.
    under: Vec<TagPath>,
    /// The items that have it or a tag under it, each once: what the user is
    /// told of. 0 for a rename, which leaves them their tags.
    items: usize,
    /// The tags these items lose, one for each on each; 0 for a rename.
    lost: usize,
    /// The tags a rename makes, to go under them.
    made: Vec<TagPath>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Whole {
    act: Act,
    moves: Vec<Move>,
}

/// Why the tags refuse it, for the assistant.
fn told(why: Refused) -> Refusal {
    match why {
        Refused::NotReady => super::LOADING,
        Refused::ReadOnly => super::READ_ONLY,
        Refused::UnknownTag => NO_TAG,
        Refused::Exists => EXISTS,
        Refused::IntoItself => INTO_ITSELF,
        Refused::TooDeep => TOO_DEEP,
        Refused::TooLong => TOO_LONG,
    }
}

fn path(value: Option<&Value>, bad: Refusal) -> Result<TagPath, Refusal> {
    let text = value.and_then(Value::as_str).ok_or(bad)?;
    TagPath::parse(text).map_err(|why| match why {
        PathError::TooDeep => TOO_DEEP,
        PathError::TooLong => TOO_LONG,
        _ => bad,
    })
}

/// The tags without their items: a change is tried on them first.
fn outline(tags: &Tags) -> Result<Tags, Refusal> {
    let mut outline = Tags::memory();
    let all = tags.roots().iter().flat_map(|root| tags.subtree(*root));
    let all = all.map(|tag| Change::Create {
        tag: tags.path(tag).clone(),
    });
    outline.step(all.collect(), false).map_err(told)?;
    Ok(outline)
}

fn under(tags: &Tags, tag: TagId) -> Vec<TagPath> {
    tags.subtree(tag).into_iter().skip(1).map(|tag| tags.path(tag).clone()).collect()
}

/// The items that have the tag or one under it, each once, and how many of
/// these tags they have in all: exact, in the inventory or not.
fn on_items(tags: &Tags, tag: TagId) -> (usize, usize) {
    let branch = tags.subtree(tag);
    let on = || branch.iter().flat_map(|tag| tags.items(*tag));
    (on().collect::<HashSet<_>>().len(), on().count())
}

impl Whole {
    pub fn is_for(tool: &str) -> bool {
        matches!(tool, "tags_delete" | "tags_rename" | "tags_merge")
    }

    pub fn of(tags: &Tags, call: &ApprovedCall) -> Result<Whole, Refusal> {
        let args = call.arguments();
        match call.tool() {
            "tags_delete" => Whole::delete(tags, args),
            "tags_rename" => Whole::rename(tags, args),
            "tags_merge" => Whole::merge(tags, args),
            _ => Err(Refusal::UnknownTool),
        }
    }

    fn delete(tags: &Tags, args: &Value) -> Result<Whole, Refusal> {
        let mut wanted = read(args.get("tags"))?;
        if wanted.iter().any(|tag| tags.find(tag).is_none()) {
            return Err(UNKNOWN);
        }
        // (by path, a tag comes before what is under it, which goes with it)
        wanted.sort_unstable();
        wanted.dedup_by(|tag, above| tag.is_or_under(above));
        let gone = |tag: TagPath| {
            let id = tags.find(&tag)?;
            let (items, lost) = on_items(tags, id);
            Some(Move {
                under: under(tags, id),
                items,
                lost,
                tag,
                to: None,
                made: Vec::new(),
            })
        };
        Ok(Whole {
            act: Act::Delete,
            moves: wanted.into_iter().filter_map(gone).collect(),
        })
    }

    fn rename(tags: &Tags, args: &Value) -> Result<Whole, Refusal> {
        let list = args.get("renames").and_then(Value::as_array).filter(|list| !list.is_empty());
        let list = list.ok_or(Refusal::BadArguments("Give `renames`: each `tag`, and the path it goes `to`."))?;
        if list.len() > MAX_TAGS {
            return Err(TOO_MANY);
        }
        let mut outline = outline(tags)?;
        let mut moves = Vec::with_capacity(list.len());
        for entry in list {
            let (tag, to) = (path(entry.get("tag"), PATH)?, path(entry.get("to"), NEW_PATH)?);
            let id = outline.find(&tag).ok_or(NO_TAG)?;
            if tag == to {
                continue;
            }
            if !readable(to.as_str().strip_prefix(known(tags, &to)).unwrap_or(to.as_str())) {
                return Err(HIDDEN);
            }
            let under = under(&outline, id);
            let mut made: Vec<TagPath> = std::iter::successors(to.parent(), TagPath::parent)
                .take_while(|above| outline.find(above).is_none())
                .collect();
            made.reverse();
            let change = Change::Rename {
                tag: tag.clone(),
                to: to.clone(),
            };
            outline.step(vec![change], false).map_err(told)?;
            moves.push(Move {
                tag,
                to: Some(to),
                under,
                items: 0,
                lost: 0,
                made,
            });
        }
        if moves.is_empty() {
            return Err(Refusal::NothingToChange);
        }
        Ok(Whole { act: Act::Rename, moves })
    }

    fn merge(tags: &Tags, args: &Value) -> Result<Whole, Refusal> {
        let (from, into) = (path(args.get("from"), PATH)?, path(args.get("into"), PATH)?);
        let id = tags.find(&from).ok_or(NO_TAG)?;
        if tags.find(&into).is_none() {
            return Err(NO_INTO);
        }
        if from == into {
            return Err(Refusal::NothingToChange);
        }
        outline(tags)?.merge(&from, &into).map_err(told)?;
        let (items, lost) = on_items(tags, id);
        let only = Move {
            under: under(tags, id),
            items,
            lost,
            tag: from,
            to: Some(into),
            made: Vec::new(),
        };
        Ok(Whole {
            act: Act::Merge,
            moves: vec![only],
        })
    }

    pub fn request(&self, tags: &Tags) -> Proposal {
        // (what is there now is the user's own text, even once it is renamed)
        let place = |to: &TagPath| TagPlace::new(to.as_str(), known(tags, to));
        let change = |change: &Move| TagChange {
            tag: change.tag.as_str().into(),
            becomes: match &change.to {
                None => Becomes::Gone,
                Some(to) if self.act == Act::Merge => Becomes::Merged(place(to)),
                Some(to) => Becomes::Renamed(place(to)),
            },
            under: change.under.len(),
            items: change.items,
        };
        Proposal {
            action: match self.act {
                Act::Delete => "tags_delete",
                Act::Rename => "tags_rename",
                Act::Merge => "tags_merge",
            },
            diff: Some(Vec::new()),
            tags: self.moves.iter().map(change).collect(),
            // (the core counts the tags themselves; a merge, never run without
            // a request, has nothing to add)
            carried: u32::try_from(match self.act {
                Act::Delete => self.moves.iter().map(|change| change.lost).sum(),
                Act::Rename => self.moves.iter().map(|change| change.made.len()).sum(),
                Act::Merge => 0,
            })
            .unwrap_or(u32::MAX),
            ..Proposal::default()
        }
    }

    /// Makes it, as one step of the tags' journal.
    pub fn make(&self, tags: &mut Tags) -> Result<Option<StepId>, Refused> {
        if let (Act::Merge, [Move { tag, to: Some(into), .. }]) = (self.act, &self.moves[..]) {
            return tags.merge(tag, into);
        }
        let change = |change: &Move| match change.to.clone() {
            None => Change::Delete { tag: change.tag.clone() },
            Some(to) => Change::Rename {
                tag: change.tag.clone(),
                to,
            },
        };
        tags.step(self.moves.iter().map(change).collect(), true)
    }

    /// The tags that go or change name, those under them included.
    pub fn count(&self) -> usize {
        self.moves.iter().map(|change| 1 + change.under.len()).sum()
    }

    /// The tags whose items a delete or a merge changes; none for a rename,
    /// whose items follow it.
    pub fn touches(&self) -> HashSet<TagPath> {
        if self.act == Act::Rename {
            return HashSet::new();
        }
        let of = |change: &Move| {
            let mut all: Vec<TagPath> = std::iter::once(&change.tag).chain(&change.under).cloned().collect();
            if let Some(into) = &change.to {
                all.extend(change.under.iter().filter_map(|tag| tag.renamed(&change.tag, into)));
                all.push(into.clone());
            }
            all
        };
        self.moves.iter().flat_map(of).collect()
    }

    /// The rows of the log for the tags that were given a new name, or joined
    /// to another one.
    pub fn rows(&self) -> Vec<Value> {
        let word = if self.act == Act::Merge {
            Word::TagMerged
        } else {
            Word::TagRenamed
        };
        let mut rows = Vec::new();
        for change in &self.moves {
            rows.extend(change.made.iter().map(|tag| Did::tag(Word::TagMade, tag)));
            rows.extend(change.to.iter().map(|to| Did::tag_to(word, &change.tag, to)));
        }
        rows
    }

    /// The same once they have their first names again.
    pub fn rows_back(&self) -> Vec<Value> {
        let mut rows = Vec::new();
        for change in self.moves.iter().rev().filter(|_| self.act == Act::Rename) {
            rows.extend(change.to.iter().map(|to| Did::tag_to(Word::TagRenamed, to, &change.tag)));
            rows.extend(change.made.iter().rev().map(|tag| Did::tag(Word::TagRemoved, tag)));
        }
        rows
    }

    /// The tags it was about, when an undo came too late.
    pub fn rows_left(&self) -> Vec<Value> {
        self.moves.iter().map(|change| Did::tag(Word::Left, &change.tag)).collect()
    }
}

/// Some tags at one moment, with the items that have them, in the order of
/// their ids, whether or not the inventory has them.
pub(super) struct Held {
    tags: BTreeMap<TagPath, Vec<Uuid>>,
    /// Those that are on calling cards and landmarks only, as far as is known.
    private: HashSet<TagPath>,
    /// What is known of the items ([`kinds`]).
    kinds: HashMap<Uuid, bool>,
}

impl Held {
    pub fn of(inv: &Inventory, wanted: &HashSet<TagPath>) -> Held {
        let tags = &inv.tags;
        let found: Vec<(TagId, &TagPath)> = wanted.iter().filter_map(|path| Some((tags.find(path)?, path))).collect();
        // (what is under a tag says too whether it is a private one)
        let around: HashSet<TagId> = found.iter().flat_map(|(tag, _)| tags.subtree(*tag)).collect();
        let items: HashSet<Uuid> = around.iter().flat_map(|tag| tags.items(*tag)).copied().collect();
        let kinds = kinds(inv, &items);
        let (mut theirs, mut others): (HashSet<TagId>, HashSet<TagId>) = Default::default();
        for tag in around {
            for (side, personal) in [(&mut theirs, true), (&mut others, false)] {
                if tags.items(tag).iter().any(|id| kinds.get(id) == Some(&personal)) {
                    side.extend(std::iter::successors(Some(tag), |tag| tags.parent(*tag)));
                }
            }
        }
        let sorted = |tag: TagId| {
            let mut items: Vec<Uuid> = tags.items(tag).iter().copied().collect();
            items.sort_unstable();
            items
        };
        Held {
            tags: found.iter().map(|(tag, path)| ((*path).clone(), sorted(*tag))).collect(),
            private: found
                .iter()
                .filter(|(tag, _)| theirs.contains(tag) && !others.contains(tag))
                .map(|(_, path)| (*path).clone())
                .collect(),
            kinds,
        }
    }

    /// The rows of the log for what is not the same `after`: the tags gone and
    /// made, and the items that lost or got one. The opposite of each puts
    /// everything back; `tags_assign` takes an item that is not in the
    /// inventory only once it is there, and until then its row says that it is
    /// not ([`super::describe`]).
    pub fn changes(&self, after: &Held, rows: &mut Vec<Value>) {
        let sides = [
            (self, after, Word::TagRemoved, Word::Untagged),
            (after, self, Word::TagMade, Word::Tagged),
        ];
        for (these, those, whole, word) in sides {
            for (tag, items) in &these.tags {
                let other = those.tags.get(tag);
                if other.is_none() {
                    let mut row = Did::tag(whole, tag);
                    if these.private.contains(tag) {
                        row["personal"] = json!(true);
                    }
                    rows.push(row);
                }
                let had = |id: &&Uuid| other.is_some_and(|items| items.binary_search(id).is_ok());
                Did::things(rows, &these.kinds, word, tag, items.iter().filter(|id| !had(id)).copied());
            }
        }
    }
}
