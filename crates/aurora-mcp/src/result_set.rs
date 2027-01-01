//! The whole result of a search, kept so that an action can take it: the
//! assistant saw twenty rows, the user approves two hundred. The list is
//! frozen: what the user approves is what was found, even if the inventory
//! changes meanwhile. It belongs to one session and lasts as long.

use crate::Refusal;
use crate::refusal::MissingSet;
use crate::spec::EntityKind;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;
use uuid::Uuid;

/// The sets kept: a new one takes the place of the oldest.
pub const MAX_SETS: usize = 64;
/// The ids of one set.
pub const MAX_IDS: usize = 50_000;
/// The ids a call may list itself.
pub const MAX_LISTED: usize = 1_000;

/// One line of a search, as the tool understood it. The lines are an outline:
/// those that follow with a greater `depth` are what this one is about.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub depth: u8,
    pub field: &'static str,
    /// How `value` is compared ("contains"); empty: nothing to say.
    pub how: &'static str,
    pub value: ConditionValue,
}

impl Condition {
    /// A condition on its own.
    pub fn new(field: &'static str, value: ConditionValue) -> Condition {
        Condition {
            depth: 0,
            field,
            how: "",
            value,
        }
    }

    pub fn at(mut self, depth: u8) -> Condition {
        self.depth = depth;
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConditionValue {
    Label(&'static str),
    Number(i64),
    /// A moment, in seconds since 1970, UTC: the user reads the day.
    Day(i64),
    /// Words the assistant chose. A request to the user says that there are
    /// some, never what they are (`approval`).
    Words(String),
    /// Things of the user's own: how many, and a few of them by id. A request
    /// shows their names of the moment.
    Things {
        count: usize,
        some: Vec<Uuid>,
    },
    /// Nothing: the field says it all, or the lines under it do.
    Bare,
}

/// The things named of a [`ConditionValue::Things`].
pub const SAMPLE: usize = 3;

/// A set that is kept, as an answer lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kept {
    pub number: u64,
    pub count: usize,
    /// The seconds since it was made.
    pub age: u64,
}

/// What a tool found, before the core freezes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub kind: EntityKind,
    pub ids: Vec<Uuid>,
    pub query: Vec<Condition>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResultSet {
    kind: EntityKind,
    ids: Arc<[Uuid]>,
    query: Arc<[Condition]>,
}

impl ResultSet {
    pub fn kind(&self) -> EntityKind {
        self.kind
    }
    pub fn ids(&self) -> &Arc<[Uuid]> {
        &self.ids
    }
    pub fn query(&self) -> &Arc<[Condition]> {
        &self.query
    }
}

#[derive(Debug, Default)]
pub struct ResultSets {
    kept: Vec<(u64, Instant, ResultSet)>,
    last: u64,
}

impl ResultSets {
    /// Freezes what was found. Gives its handle, its count, and whether the
    /// oldest set was dropped for it.
    pub fn keep(&mut self, found: Found, now: Instant) -> Result<(String, usize, bool), Refusal> {
        if found.ids.len() > MAX_IDS {
            return Err(Refusal::TooManyIds);
        }
        let full = self.kept.len() >= MAX_SETS;
        if full {
            self.kept.remove(0);
        }
        self.last += 1;
        let ids: Arc<[Uuid]> = once_each(found.ids).into();
        let count = ids.len();
        let set = ResultSet {
            kind: found.kind,
            ids,
            query: found.query.into(),
        };
        self.kept.push((self.last, now, set));
        Ok((format!("s{}", self.last), count, full))
    }

    pub fn get(&self, handle: &str) -> Result<ResultSet, Refusal> {
        let missing = |why| Refusal::UnknownSet(why);
        let number = handle.strip_prefix('s').and_then(|number| {
            let read: u64 = number.parse().ok()?;
            // ("s01" and "s+1" are no handles)
            (read.to_string() == number).then_some(read)
        });
        let number = number.ok_or(missing(MissingSet::NoHandle))?;
        let found = self.kept.iter().find(|(n, ..)| *n == number);
        found
            .map(|(_, _, set)| set.clone())
            .ok_or(missing(if (1..=self.last).contains(&number) {
                MissingSet::Gone(number)
            } else {
                MissingSet::NeverMade(number)
            }))
    }

    /// The sets kept, the newest first.
    pub fn list(&self, now: Instant) -> impl Iterator<Item = Kept> {
        self.kept.iter().rev().map(move |(number, made, set)| Kept {
            number: *number,
            count: set.ids.len(),
            age: now.saturating_duration_since(*made).as_secs(),
        })
    }

    pub fn len(&self) -> usize {
        self.kept.len()
    }

    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }
}

/// The ids without repeats, in their order.
pub(crate) fn once_each(ids: Vec<Uuid>) -> Vec<Uuid> {
    let mut seen = HashSet::with_capacity(ids.len());
    ids.into_iter().filter(|id| seen.insert(*id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(ids: std::ops::Range<u128>) -> Found {
        Found {
            kind: EntityKind::Item,
            ids: ids.map(Uuid::from_u128).collect(),
            query: vec![Condition::new("type", ConditionValue::Label("texture"))],
        }
    }

    #[test]
    fn a_set_is_kept_as_it_was_found() {
        let (now, mut sets) = (Instant::now(), ResultSets::default());
        let mut twice = found(0..3);
        twice.ids.push(Uuid::from_u128(1));
        let (handle, count, dropped) = sets.keep(twice, now).expect("kept");
        assert_eq!((handle.as_str(), count, dropped), ("s1", 3, false), "each id once");
        let set = sets.get("s1").expect("there");
        assert_eq!(set.ids().len(), 3);
        assert_eq!(set.query()[0].field, "type");
        // one held outlives the store: an approval keeps its list
        drop(sets);
        assert_eq!(set.ids()[0], Uuid::from_u128(0));
    }

    #[test]
    fn the_oldest_set_gives_its_place_and_the_rest_last() {
        let (start, mut sets) = (Instant::now(), ResultSets::default());
        for n in 0..MAX_SETS {
            let (_, _, dropped) = sets.keep(found(0..n as u128 + 1), start).expect("kept");
            assert!(!dropped);
        }
        let later = start + std::time::Duration::from_secs(5 * 60 * 60);
        assert!(sets.get("s1").is_ok(), "no time makes one go");
        // a handle is never given twice
        let (handle, _, dropped) = sets.keep(found(0..1), later).expect("kept");
        assert_eq!((handle, dropped), (format!("s{}", MAX_SETS + 1), true));
        assert_eq!(sets.len(), MAX_SETS);
        assert_eq!(sets.get("s1"), Err(Refusal::UnknownSet(MissingSet::Gone(1))));
        assert!(sets.get("s2").is_ok());
        let kept: Vec<Kept> = sets.list(later).collect();
        assert_eq!(kept.len(), MAX_SETS);
        let newest = MAX_SETS as u64 + 1;
        assert_eq!((kept[0].number, kept[0].count, kept[0].age), (newest, 1, 0));
        let oldest = kept[MAX_SETS - 1];
        assert_eq!((oldest.number, oldest.count, oldest.age), (2, 2, 5 * 60 * 60));
    }

    #[test]
    fn a_handle_must_be_exact_and_a_set_is_bounded() {
        let (now, mut sets) = (Instant::now(), ResultSets::default());
        sets.keep(found(0..1), now).expect("kept");
        for handle in ["", "1", "s", "s01", "s+1", "S1", "s1 "] {
            let missing = Err(Refusal::UnknownSet(MissingSet::NoHandle));
            assert_eq!(sets.get(handle), missing, "{handle:?}");
        }
        for never in [0, 2, u64::MAX] {
            let missing = Err(Refusal::UnknownSet(MissingSet::NeverMade(never)));
            assert_eq!(sets.get(&format!("s{never}")), missing);
        }
        assert!(sets.keep(found(0..MAX_IDS as u128), now).is_ok());
        assert_eq!(sets.keep(found(0..MAX_IDS as u128 + 1), now), Err(Refusal::TooManyIds));
    }
}
