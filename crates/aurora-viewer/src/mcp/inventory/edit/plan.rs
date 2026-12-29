//! What a call asks for, checked and turned into one plan: the folders to
//! make, then what moves, and the request the user reads. `inventory_organize`
//! gives all of it; `inventory_move` and `inventory_create_folder` are the
//! plans with one destination and with one folder.

use super::super::id;
use super::{CLOSED, FetchState, Judge, Left, kind, open_destination};
use crate::world::inventory::Inventory;
use crate::world::inventory::actions as rules;
use aurora_mcp::approval::{Line, Proposal, QUOTE, Shown};
use aurora_mcp::diff::{Delta, Holds, Place, Thing};
use aurora_mcp::spec::EntityKind;
use aurora_mcp::{ApprovedCall, Refusal};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// The things one plan moves.
const MAX_THINGS: usize = 1000;
/// The things looked at for one plan: what is left out counts.
const MAX_GIVEN: usize = 5000;
/// The folders one plan makes.
pub(super) const MAX_FOLDERS: usize = 100;

const NO_FOLDER: Refusal = Refusal::BadArguments("There is no such folder.");
pub(super) const ENTRY: Refusal =
    Refusal::BadArguments("Each of `new_folders` is an object with `key`, `name` and `in`, all three texts, and nothing else.");
pub(super) const TOO_MANY_FOLDERS: Refusal = Refusal::BadArguments("One plan makes 100 folders at most.");
pub(super) const KEY: Refusal =
    Refusal::BadArguments("Each `key` of `new_folders` is a short word of your own, used once, that is not an id.");
pub(super) const NOWHERE: Refusal = Refusal::BadArguments(
    "`in` and `to` take the id of a folder that exists, or the `key` of one of `new_folders`: one of them is neither.",
);
pub(super) const RING: Refusal =
    Refusal::BadArguments("Some of `new_folders` are inside each other: follow their `in`, it must end in a folder that exists.");
pub(super) const SAME_NAME: Refusal =
    Refusal::BadArguments("Two of `new_folders` have the same name in the same folder: make one of them.");
pub(super) const TWICE: Refusal = Refusal::BadArguments(
    "Something is in `moves` twice: name each item and each folder once, with one destination. Two sets may share items.",
);
pub(super) const ITSELF: Refusal =
    Refusal::BadArguments("One of `moves` puts a folder into itself or into a folder it holds: leave it out, or give it another `to`.");
pub(super) const TANGLED: Refusal = Refusal::BadArguments(
    "The moves of folders depend on each other: one would go into a folder that itself goes into, or comes out of, the first. \
Ask for them in two calls.",
);

/// Where a plan puts something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Spot {
    Folder(Uuid),
    /// A folder the plan makes, by its number in [`Plan::make`].
    New(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct NewFolder {
    pub within: Spot,
    pub name: String,
}

/// What the answer says of folders, once the job is done.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Tells {
    /// Where all of it went.
    Folder(Spot),
    /// Those it made, in the order the call gave them.
    Made(Vec<usize>),
}

/// What the user is asked to approve.
#[derive(Debug)]
pub(super) struct Plan {
    /// Each one after the one that holds it.
    pub make: Vec<NewFolder>,
    /// Each thing, the folder it was in, and where it goes.
    pub moves: Vec<(Uuid, Uuid, Spot)>,
    pub tells: Tells,
}

fn text<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name).and_then(Value::as_str)
}

/// A folder's name from the assistant, exactly as the server will keep it:
/// what the user approves is what they get.
fn folder_name(given: &str) -> Result<&str, Refusal> {
    let name = given.trim();
    let clean = || rules::clean_name(name).is_ok_and(|clean| clean == name) && crate::text_validation::generated_name(name, 63) == name;
    if name.chars().count() > QUOTE || name.starts_with('#') || !clean() {
        return Err(Refusal::BadArguments(
            "The name of a folder is 1 to 40 plain ASCII characters, without \"|\", and does not start with \"#\".",
        ));
    }
    Ok(name)
}

/// [`folder_name`], for a folder made in one that is there.
fn new_name(inv: &Inventory, parent: Uuid, given: &str) -> Result<String, Refusal> {
    let name = folder_name(given)?;
    // (an assistant that tries again makes no second one)
    let same = |id: &Uuid| inv.folders.get(id).is_some_and(|f| f.info.name.eq_ignore_ascii_case(name));
    if inv.folders.get(&parent).is_some_and(|f| f.children.iter().any(same)) {
        return Err(Refusal::Tool("There is a folder of that name there already: give its id as `to`."));
    }
    Ok(name.to_owned())
}

/// `folder`, when an assistant may put something in it.
fn open(inv: &Inventory, folder: Uuid) -> Result<Uuid, Refusal> {
    if !inv.folders.contains_key(&folder) {
        return Err(NO_FOLDER);
    }
    if !open_destination(inv, folder) {
        return Err(CLOSED);
    }
    Ok(folder)
}

/// The folder that is there, in which `spot` is or will be.
fn near(make: &[NewFolder], mut spot: Spot) -> Uuid {
    loop {
        match spot {
            Spot::Folder(id) => return id,
            // (each comes after the one that holds it: this ends)
            Spot::New(n) => spot = make[n].within,
        }
    }
}

/// The folders to make, as the request names them.
fn places(make: &[NewFolder]) -> Vec<Place> {
    let mut places: Vec<Place> = Vec::with_capacity(make.len());
    for new in make {
        let within = place(&places, new.within);
        places.push(Place::NewFolder {
            name: Shown::Name(new.name.clone()),
            within: Box::new(within),
        });
    }
    places
}

fn place(new: &[Place], spot: Spot) -> Place {
    match spot {
        Spot::Folder(id) => Place::Folder(id),
        Spot::New(n) => new[n].clone(),
    }
}

/// All that a folder holds, at any depth, `apart` left out: what the same
/// plan sends elsewhere does not come along.
fn contents(inv: &Inventory, folder: Uuid, apart: &HashSet<Uuid>) -> Holds {
    let (mut todo, mut seen, mut holds) = (vec![folder], HashSet::new(), Holds::default());
    while let Some(id) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(folder) = inv.folders.get(&id) else {
            holds.partly = true;
            continue;
        };
        holds.partly |= folder.state != FetchState::Fetched;
        holds.items += folder.items.iter().filter(|id| !apart.contains(id)).count();
        let along = folder.children.iter().filter(|id| !apart.contains(id));
        holds.folders += along.clone().count();
        todo.extend(along);
    }
    holds
}

/// Things of one kind that go to one place.
struct Goes<'a> {
    ids: &'a [Uuid],
    kind: EntityKind,
    to: Spot,
}

type Moves = Vec<(Uuid, Uuid, Spot)>;
type Stays = HashMap<Left, i64>;

/// What moves, and why the rest stays. `several`: the call says of each thing
/// where it goes, so what contradicts itself is refused rather than left out.
fn gather(
    inv: &Inventory,
    protected: &HashSet<Uuid>,
    call: &ApprovedCall,
    make: &[NewFolder],
    goes: &[Goes<'_>],
    several: bool,
) -> Result<(Moves, Stays), Refusal> {
    let given: usize = goes.iter().map(|goes| goes.ids.len()).sum();
    if given > MAX_GIVEN {
        return Err(Refusal::TooManyIds);
    }
    let mut seen = HashSet::new();
    if several && !goes.iter().flat_map(|goes| goes.ids).all(|id| seen.insert(*id)) {
        return Err(TWICE);
    }
    let mut judged = Vec::with_capacity(given);
    // the folders that move, for what is in them
    let mut around: HashMap<Uuid, Spot> = HashMap::new();
    for Goes { ids, kind, to } in goes {
        let judge = Judge {
            inv,
            protected,
            kind: *kind,
            friends_and_places: call.friends_and_places(),
        };
        let near = near(make, *to);
        for id in *ids {
            let verdict = judge.thing(*id, *to, near);
            if several && verdict == Err(Left::Inside) {
                return Err(ITSELF);
            }
            if *kind == EntityKind::Folder && (!several || verdict.is_ok()) {
                around.insert(*id, *to);
            }
            judged.push((*id, *to, verdict));
        }
    }
    // it comes along with the folder it is in
    let along = |id, to| rules::ancestors(inv, id).skip(1).find_map(|at| around.get(&at)) == Some(&to);
    let (mut moves, mut left) = (Moves::new(), Stays::new());
    for (id, to, verdict) in judged {
        match verdict {
            Ok(_) if along(id, to) => *left.entry(Left::Inside).or_default() += 1,
            Ok(from) => moves.push((id, from, to)),
            Err(why) => *left.entry(why).or_default() += 1,
        }
    }
    if moves.len() > MAX_THINGS {
        return Err(Refusal::TooManyIds);
    }
    if several && tangled(inv, make, &moves) {
        return Err(TANGLED);
    }
    Ok((moves, left))
}

/// A folder would go into itself in some order of the moves, there or on the
/// way back. Followed through both where each folder is and where it goes: a
/// plan without such a ring can be done, stopped and undone at any point.
fn tangled(inv: &Inventory, make: &[NewFolder], moves: &Moves) -> bool {
    let folders = moves.iter().filter(|(id, ..)| inv.folders.contains_key(id));
    let goes: HashMap<Uuid, Spot> = folders.map(|(id, _, to)| (*id, *to)).collect();
    goes.iter().any(|(id, to)| {
        let (mut todo, mut seen) = (vec![*to], HashSet::new());
        while let Some(at) = todo.pop() {
            if at == Spot::Folder(*id) {
                return true;
            }
            if !seen.insert(at) {
                continue;
            }
            match at {
                Spot::New(n) => todo.push(make[n].within),
                Spot::Folder(at) => {
                    todo.extend(rules::parent(inv, at).map(Spot::Folder));
                    todo.extend(goes.get(&at));
                }
            }
        }
        false
    })
}

/// The request for a plan that moves things.
fn request(inv: &Inventory, action: &'static str, plan: &Plan, left: &Stays) -> Proposal {
    let makes = places(&plan.make);
    let apart: HashSet<Uuid> = plan.moves.iter().map(|(id, ..)| *id).collect();
    // a folder takes along all it holds: that counts as changed too
    let mut inside = Holds::default();
    let row = |(id, from, to): &(Uuid, Uuid, Spot)| {
        let holds = (kind(inv, *id) == EntityKind::Folder).then(|| contents(inv, *id, &apart));
        inside += holds.unwrap_or_default();
        Delta {
            holds,
            ..Delta::own(*id, Place::Folder(*from), place(&makes, *to))
        }
    };
    let diff = plan.moves.iter().map(row).collect();
    let reason = |(why, label)| {
        let value = Shown::Number(*left.get(&why)?);
        Some(Line { label, value })
    };
    Proposal {
        action,
        diff: Some(diff),
        lines: Left::ALL.into_iter().filter_map(reason).collect(),
        ask: !makes.is_empty() || inside.partly,
        carried: if inside.partly {
            u32::MAX
        } else {
            u32::try_from(inside.items + inside.folders).unwrap_or(u32::MAX)
        },
        grid_actions: (plan.moves.len() + makes.len()) as u32,
        makes,
        ..Proposal::default()
    }
}

/// `inventory_move`: one kind of things, one destination.
pub(super) fn of_move(inv: &Inventory, protected: &HashSet<Uuid>, call: &ApprovedCall) -> Result<(Plan, Proposal), Refusal> {
    const ONE: Refusal = Refusal::BadArguments("Give either `to`, or `new_folder_in` with `new_folder_name`.");
    let selection = call.selection().ok_or(Refusal::BadArguments("Say what to move."))?;
    let args = call.arguments();
    let (make, to) = match (id(args, "to")?, id(args, "new_folder_in")?, text(args, "new_folder_name")) {
        (Some(to), None, None) => (Vec::new(), Spot::Folder(open(inv, to)?)),
        (None, Some(parent), Some(name)) => {
            let within = Spot::Folder(open(inv, parent)?);
            let name = new_name(inv, parent, name)?;
            (vec![NewFolder { within, name }], Spot::New(0))
        }
        _ => return Err(ONE),
    };
    let goes = Goes {
        ids: &selection.ids,
        kind: selection.kind,
        to,
    };
    let (moves, left) = gather(inv, protected, call, &make, &[goes], false)?;
    let action = match selection.kind {
        EntityKind::Folder => "move_folders",
        _ => "move_items",
    };
    let tells = Tells::Folder(to);
    let plan = Plan { make, moves, tells };
    let proposal = request(inv, action, &plan, &left);
    Ok((plan, proposal))
}

/// `inventory_create_folder`: one folder, empty.
pub(super) fn of_folder(inv: &Inventory, args: &Value) -> Result<(Plan, Proposal), Refusal> {
    const BOTH: Refusal = Refusal::BadArguments("`in` and `name` say what to make.");
    let parent = open(inv, id(args, "in")?.ok_or(BOTH)?)?;
    let name = new_name(inv, parent, text(args, "name").ok_or(BOTH)?)?;
    let make = Delta {
        thing: Thing::Other(Shown::Name(name.clone())),
        from: Place::Nowhere,
        to: Place::Folder(parent),
        along: false,
        holds: None,
    };
    let proposal = Proposal {
        action: "create_folder",
        diff: Some(vec![make]),
        ask: true,
        grid_actions: 1,
        ..Proposal::default()
    };
    let within = Spot::Folder(parent);
    let plan = Plan {
        make: vec![NewFolder { within, name }],
        moves: Vec::new(),
        tells: Tells::Folder(Spot::New(0)),
    };
    Ok((plan, proposal))
}

/// `inventory_organize`: new folders, one inside another if need be, and
/// things of both kinds that go to several places.
pub(super) fn of_organize(inv: &Inventory, protected: &HashSet<Uuid>, call: &ApprovedCall) -> Result<(Plan, Proposal), Refusal> {
    let list = |name| call.arguments().get(name).and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    let (folders, entries) = (list("new_folders"), list("moves"));
    if folders.is_empty() && entries.is_empty() {
        return Err(Refusal::BadArguments("Give `moves`, `new_folders`, or both."));
    }
    let New { make, numbers, by_key } = New::read(inv, folders)?;
    let goes = entries.iter().zip(call.selections()).map(|(entry, selection)| {
        Ok(Goes {
            ids: &selection.ids,
            kind: selection.kind,
            to: spot(inv, &by_key, text(entry, "to").ok_or(NOWHERE)?)?,
        })
    });
    let goes = goes.collect::<Result<Vec<_>, Refusal>>()?;
    let (moves, left) = gather(inv, protected, call, &make, &goes, true)?;
    let tells = Tells::Made(numbers);
    let plan = Plan { make, moves, tells };
    let proposal = request(inv, "organize", &plan, &left);
    Ok((plan, proposal))
}

/// The folder an argument names: one of the plan's own, by its key, or one
/// that is there, by its id.
fn spot(inv: &Inventory, by_key: &HashMap<&str, usize>, given: &str) -> Result<Spot, Refusal> {
    if let Some(n) = by_key.get(given) {
        return Ok(Spot::New(*n));
    }
    let id = Uuid::try_parse(given).map_err(|_| NOWHERE)?;
    open(inv, id).map(Spot::Folder)
}

/// The folders of a call, in the order they are made and shown.
struct New<'a> {
    make: Vec<NewFolder>,
    /// Of each, in the order of the call, its number in `make`.
    numbers: Vec<usize>,
    by_key: HashMap<&'a str, usize>,
}

impl<'a> New<'a> {
    fn read(inv: &Inventory, given: &'a [Value]) -> Result<New<'a>, Refusal> {
        if given.len() > MAX_FOLDERS {
            return Err(TOO_MANY_FOLDERS);
        }
        let (mut read, mut places) = (Vec::with_capacity(given.len()), HashMap::new());
        for (n, entry) in given.iter().enumerate() {
            let alone = entry.as_object().is_some_and(|entry| entry.len() == 3);
            let (Some(key), Some(name), Some(within), true) = (text(entry, "key"), text(entry, "name"), text(entry, "in"), alone) else {
                return Err(ENTRY);
            };
            if key.trim().is_empty() || key.chars().count() > QUOTE || Uuid::try_parse(key).is_ok() || places.insert(key, n).is_some() {
                return Err(KEY);
            }
            read.push((folder_name(name)?, within));
        }
        // by the order of the call first: `Spot::New` is a number in `read`
        let mut within = Vec::with_capacity(read.len());
        let mut names = HashSet::new();
        for (name, parent) in &read {
            let parent = spot(inv, &places, parent)?;
            if let Spot::Folder(parent) = parent {
                new_name(inv, parent, name)?;
            }
            if !names.insert((parent, name.to_ascii_lowercase())) {
                return Err(SAME_NAME);
            }
            within.push(parent);
        }
        // then each right after the one that holds it, as a tree reads
        let (mut todo, mut inside) = (Vec::new(), vec![Vec::new(); read.len()]);
        for (n, spot) in within.iter().enumerate().rev() {
            match spot {
                Spot::Folder(_) => todo.push(n),
                Spot::New(parent) => inside[*parent].push(n),
            }
        }
        let mut numbers = vec![usize::MAX; read.len()];
        let mut make = Vec::with_capacity(read.len());
        while let Some(n) = todo.pop() {
            numbers[n] = make.len();
            let within = match within[n] {
                Spot::New(parent) => Spot::New(numbers[parent]),
                there => there,
            };
            let name = read[n].0.to_owned();
            make.push(NewFolder { within, name });
            todo.extend(&inside[n]);
        }
        // those that hang from nothing are inside each other
        if make.len() < read.len() {
            return Err(RING);
        }
        let by_key = places.into_iter().map(|(key, n)| (key, numbers[n])).collect();
        Ok(New { make, numbers, by_key })
    }
}
