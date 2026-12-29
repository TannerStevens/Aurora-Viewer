//! What a change does, thing by thing: what it is about, the place it is in
//! now, the place it will be in. Each tool that changes something fills it
//! from its own plan, and the viewer draws every one the same way, as text,
//! by place: these leave here, those arrive there.
//!
//! It says before a change what a row of the log says after it
//! (`history::Part::things`: an id, `from`, `to`, and whether it came along).
//! A tool makes both from the same facts of its plan.
//!
//! No value here is a word of the assistant's. What the user owns is an id:
//! its name is looked up when it is drawn. The names that exist nowhere yet
//! are [`Shown`], which `approval` marks when they come from the arguments.

use crate::approval::Shown;
use std::collections::HashMap;
use uuid::Uuid;

/// Where a thing is, before or after a change. A tool with places of another
/// kind (a tag, by its path) adds one here, then its name and its icon where
/// the viewer draws them: nothing else knows them apart.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Place {
    /// Not made yet, or gone; or, for something to wear, not worn: it lies in
    /// the inventory, where nothing changes. Nothing is drawn as leaving it
    /// or arriving there.
    Nowhere,
    Folder(Uuid),
    /// A folder the change makes, in one that is there or in another one it
    /// makes.
    NewFolder {
        name: Shown,
        within: Box<Place>,
    },
    Worn(Worn),
}

impl Place {
    /// See [`Delta::each_text`].
    pub(crate) fn each_text(&mut self, change: &mut dyn FnMut(&mut Shown)) {
        match self {
            Place::NewFolder { name, within } => {
                change(name);
                within.each_text(change);
            }
            Place::Nowhere | Place::Folder(_) | Place::Worn(_) => {}
        }
    }

    /// The folders to make that it is in, itself left out.
    pub fn depth(&self) -> usize {
        match self {
            Place::NewFolder { within, .. } if matches!(**within, Place::NewFolder { .. }) => 1 + within.depth(),
            _ => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Worn {
    /// On an attachment point.
    Point(u8),
    /// Clothing or a body part: its type.
    Layer(u8),
    /// Where the object was last worn, which only the simulator knows.
    WhereLast,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Thing {
    /// One of the user's own.
    Own(Uuid),
    /// One without an id: a folder to make, an object without an item.
    Other(Shown),
}

/// What a folder holds, at any depth: it goes where the folder goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Holds {
    pub items: usize,
    pub folders: usize,
    /// Some of it is not loaded: there is more, nobody knows how much.
    pub partly: bool,
}

impl std::ops::AddAssign for Holds {
    fn add_assign(&mut self, other: Holds) {
        self.items += other.items;
        self.folders += other.folders;
        self.partly |= other.partly;
    }
}

/// One thing that changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub thing: Thing,
    pub from: Place,
    pub to: Place,
    /// The call did not name it: the viewer found that the change takes it
    /// along.
    pub along: bool,
    /// For a folder that changes place: what goes with it. Moving 6 folders
    /// is moving the 60 things in them, and the user is told so.
    pub holds: Option<Holds>,
}

impl Delta {
    /// One of the user's own things, which the call named.
    pub fn own(id: Uuid, from: Place, to: Place) -> Delta {
        Delta {
            thing: Thing::Own(id),
            from,
            to,
            along: false,
            holds: None,
        }
    }

    /// Never left out of what the user sees at once: they could not have known
    /// that it comes along, or its name is not one of their things'.
    pub fn in_sight(&self) -> bool {
        self.along || matches!(self.thing, Thing::Other(_))
    }

    /// Passes each of its values that are a text through `change`: those the
    /// assistant may have chosen.
    pub(crate) fn each_text(&mut self, change: &mut dyn FnMut(&mut Shown)) {
        if let Thing::Other(name) = &mut self.thing {
            change(name);
        }
        self.from.each_text(change);
        self.to.each_text(change);
    }
}

/// What a change does to one place: the numbers of its [`Delta`]s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct At {
    pub place: Place,
    /// Those that must be in sight first ([`Delta::in_sight`]).
    pub leaves: Vec<usize>,
    pub arrives: Vec<usize>,
}

impl At {
    fn new(place: &Place) -> At {
        At {
            place: place.clone(),
            leaves: Vec::new(),
            arrives: Vec::new(),
        }
    }

    /// It only loses things: neither does it gain one, nor is it made.
    pub fn only_loses(&self) -> bool {
        self.arrives.is_empty() && !matches!(self.place, Place::NewFolder { .. })
    }
}

/// `diff` by place: those that only lose things, then the folders made
/// (`makes`, in their order), then the others that gain some, each in the
/// order of the plan.
pub fn by_place(diff: &[Delta], makes: &[Place]) -> Vec<At> {
    let mut places: Vec<At> = makes.iter().map(At::new).collect();
    let mut known: HashMap<&Place, usize> = makes.iter().enumerate().map(|(n, place)| (place, n)).collect();
    for (n, delta) in diff.iter().enumerate() {
        for (place, arrives) in [(&delta.from, false), (&delta.to, true)] {
            if *place == Place::Nowhere {
                continue;
            }
            let at = *known.entry(place).or_insert_with(|| {
                places.push(At::new(place));
                places.len() - 1
            });
            let at = &mut places[at];
            if arrives { &mut at.arrives } else { &mut at.leaves }.push(n);
        }
    }
    for at in &mut places {
        for side in [&mut at.leaves, &mut at.arrives] {
            side.sort_by_key(|n| !diff[*n].in_sight());
        }
    }
    places.sort_by_key(|at| !at.only_loses());
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn folder(n: u128) -> Place {
        Place::Folder(id(n))
    }

    #[test]
    fn a_change_is_told_by_place_those_that_lose_things_first() {
        let new = Place::NewFolder {
            name: Shown::Name("Summer".into()),
            within: Box::new(folder(9)),
        };
        let diff = [
            Delta::own(id(1), folder(10), new.clone()),
            Delta::own(id(2), folder(11), new.clone()),
            Delta::own(id(3), folder(10), new.clone()),
        ];
        let places = by_place(&diff, &[]);
        let told: Vec<_> = places.iter().map(|at| (&at.place, &at.leaves[..], &at.arrives[..])).collect();
        assert_eq!(
            told,
            [
                (&folder(10), &[0, 2][..], &[][..]),
                (&folder(11), &[1][..], &[][..]),
                (&new, &[][..], &[0, 1, 2][..]),
            ]
        );
    }

    #[test]
    fn what_comes_along_is_first_and_nothing_leaves_nowhere() {
        let point = |n| Place::Worn(Worn::Point(n));
        let mut hair = Delta::own(id(3), point(2), Place::Nowhere);
        hair.along = true;
        let diff = [
            Delta::own(id(1), Place::Nowhere, point(2)),
            Delta::own(id(2), point(2), point(5)),
            hair,
        ];
        let places = by_place(&diff, &[]);
        assert_eq!(places.len(), 2, "not worn is no place");
        assert_eq!((&places[0].place, &places[0].leaves), (&point(2), &vec![2, 1]));
        assert_eq!(places[0].arrives, [0]);
        assert_eq!((&places[1].place, &places[1].arrives), (&point(5), &vec![1]));
        assert!(by_place(&[], &[]).is_empty());
    }

    #[test]
    fn folders_to_make_come_in_their_order_whatever_goes_in() {
        let new = |name: &str, within: &Place| Place::NewFolder {
            name: Shown::Name(name.into()),
            within: Box::new(within.clone()),
        };
        let backlog = new("Backlog", &folder(9));
        let (older, newer) = (new("2023", &backlog), new("2024", &backlog));
        let diff = [
            Delta::own(id(1), folder(10), folder(11)),
            Delta::own(id(2), folder(10), newer.clone()),
            Delta::own(id(3), folder(10), older.clone()),
        ];
        let makes = [backlog.clone(), older.clone(), newer.clone()];
        let places = by_place(&diff, &makes);
        let told: Vec<_> = places.iter().map(|at| (&at.place, &at.arrives[..])).collect();
        let expected = [
            (&folder(10), &[][..]),
            (&backlog, &[]),
            (&older, &[2]),
            (&newer, &[1]),
            (&folder(11), &[0]),
        ];
        assert_eq!(told, expected);
        assert_eq!([&folder(9), &backlog, &newer].map(Place::depth), [0, 0, 1]);
    }
}
