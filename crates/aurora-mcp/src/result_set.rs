//! The whole result of a search, kept so that an action can take it: the
//! assistant saw twenty rows, the user approves two hundred. The list is
//! frozen: what the user approves is what was found, even if the inventory
//! changes meanwhile. It belongs to one session and goes away with it.

use crate::Refusal;
use crate::spec::EntityKind;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// The sets kept: a new one takes the place of the oldest.
pub const MAX_SETS: usize = 8;
/// The ids of one set.
pub const MAX_IDS: usize = 50_000;
/// The ids a call may list itself.
pub const MAX_LISTED: usize = 1_000;
/// How long a set can be used.
pub const LIFETIME: Duration = Duration::from_secs(30 * 60);

/// One condition of a search, as the tool understood it.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub field: &'static str,
    pub value: ConditionValue,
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
    /// Freezes what was found and gives its handle.
    pub fn keep(&mut self, found: Found, now: Instant) -> Result<(String, usize), Refusal> {
        if found.ids.len() > MAX_IDS {
            return Err(Refusal::TooManyIds);
        }
        self.expire(now);
        if self.kept.len() >= MAX_SETS {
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
        Ok((format!("s{}", self.last), count))
    }

    pub fn get(&mut self, handle: &str, now: Instant) -> Result<ResultSet, Refusal> {
        self.expire(now);
        self.kept
            .iter()
            .find(|(n, ..)| handle.strip_prefix('s').is_some_and(|h| h == n.to_string()))
            .map(|(_, _, set)| set.clone())
            .ok_or(Refusal::UnknownSet)
    }

    fn expire(&mut self, now: Instant) {
        self.kept.retain(|(_, made, _)| now.saturating_duration_since(*made) < LIFETIME);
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
            query: vec![Condition {
                field: "type",
                value: ConditionValue::Label("texture"),
            }],
        }
    }

    #[test]
    fn a_set_is_kept_as_it_was_found() {
        let (now, mut sets) = (Instant::now(), ResultSets::default());
        let mut twice = found(0..3);
        twice.ids.push(Uuid::from_u128(1));
        let (handle, count) = sets.keep(twice, now).expect("kept");
        assert_eq!((handle.as_str(), count), ("s1", 3), "each id once");
        let set = sets.get("s1", now).expect("there");
        assert_eq!(set.ids().len(), 3);
        assert_eq!(set.query()[0].field, "type");
        // one held outlives the store: an approval keeps its list
        drop(sets);
        assert_eq!(set.ids()[0], Uuid::from_u128(0));
    }

    #[test]
    fn a_set_expires_and_the_oldest_gives_its_place() {
        let (start, mut sets) = (Instant::now(), ResultSets::default());
        for _ in 0..=MAX_SETS {
            sets.keep(found(0..1), start).expect("kept");
        }
        assert_eq!(sets.len(), MAX_SETS);
        assert_eq!(sets.get("s1", start), Err(Refusal::UnknownSet));
        assert!(sets.get("s2", start).is_ok());
        assert!(sets.get("s2", start + LIFETIME - Duration::from_secs(1)).is_ok());
        assert_eq!(sets.get("s2", start + LIFETIME), Err(Refusal::UnknownSet));
        assert!(sets.is_empty());
        // a handle is never given twice
        assert_eq!(sets.keep(found(0..1), start + LIFETIME).expect("kept").0, "s10");
    }

    #[test]
    fn a_handle_must_be_exact_and_a_set_is_bounded() {
        let (now, mut sets) = (Instant::now(), ResultSets::default());
        sets.keep(found(0..1), now).expect("kept");
        for handle in ["", "1", "s", "s01", "s+1", "S1", "s1 "] {
            assert_eq!(sets.get(handle, now), Err(Refusal::UnknownSet), "{handle:?}");
        }
        assert!(sets.keep(found(0..MAX_IDS as u128), now).is_ok());
        assert_eq!(sets.keep(found(0..MAX_IDS as u128 + 1), now), Err(Refusal::TooManyIds));
    }
}
