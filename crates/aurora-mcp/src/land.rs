//! Where a call may look or build: its target as 4 m cells of one region,
//! and what the viewer knows of the user's right to build on them. The rule
//! itself is the viewer's; here it is only cells allowed, refused or not
//! known, and a cell not known is never allowed.

use crate::Refusal;
use crate::area::{BuildArea, OrientedBox};
use serde_json::{Value, json};

/// The side of a parcel cell, in metres.
pub const CELL: f32 = 4.0;
/// The largest radius a call may ask for, in metres.
pub const MAX_RADIUS: f32 = 64.0;
/// The largest region side read, in metres (variable regions of OpenSim).
const MAX_REGION: u32 = 8192;

/// A region and its size in metres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub handle: u64,
    pub width: u32,
    pub height: u32,
}

impl Region {
    fn cells(self) -> (u32, u32) {
        let cells = |metres: u32| metres.min(MAX_REGION).div_ceil(CELL as u32);
        (cells(self.width), cells(self.height))
    }
}

/// A set of 4 m cells of one region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellMask {
    region: Region,
    bits: Vec<u64>,
}

impl CellMask {
    pub fn empty(region: Region) -> CellMask {
        let (cols, rows) = region.cells();
        CellMask {
            region,
            bits: vec![0; (cols as usize * rows as usize).div_ceil(64)],
        }
    }

    pub fn region(&self) -> Region {
        self.region
    }

    fn index(&self, col: u32, row: u32) -> Option<usize> {
        let (cols, rows) = self.region.cells();
        (col < cols && row < rows).then(|| row as usize * cols as usize + col as usize)
    }

    /// Adds a cell; one outside the region is left out.
    pub fn insert(&mut self, col: u32, row: u32) {
        if let Some(i) = self.index(col, row) {
            self.bits[i / 64] |= 1 << (i % 64);
        }
    }

    pub fn contains(&self, col: u32, row: u32) -> bool {
        self.index(col, row).is_some_and(|i| self.bits[i / 64] & (1 << (i % 64)) != 0)
    }

    pub fn is_empty(&self) -> bool {
        self.bits.iter().all(|word| *word == 0)
    }

    pub fn count(&self) -> usize {
        self.bits.iter().map(|word| word.count_ones() as usize).sum()
    }

    /// The cells, row by row from the south-west.
    pub fn iter(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        let cols = self.region.cells().0.max(1) as usize;
        self.bits.iter().enumerate().flat_map(move |(w, word)| {
            (0..64)
                .filter(move |bit| word & (1 << bit) != 0)
                .map(move |bit| (((w * 64 + bit) % cols) as u32, ((w * 64 + bit) / cols) as u32))
        })
    }

    /// The cells of both. Of two regions: none.
    pub fn and(&self, other: &CellMask) -> CellMask {
        let mut out = CellMask::empty(self.region);
        if self.region == other.region {
            for (o, (a, b)) in out.bits.iter_mut().zip(self.bits.iter().zip(&other.bits)) {
                *o = a & b;
            }
        }
        out
    }

    /// The cells of this one that are not in `other`.
    pub fn without(&self, other: &CellMask) -> CellMask {
        let mut out = self.clone();
        if self.region == other.region {
            for (o, b) in out.bits.iter_mut().zip(&other.bits) {
                *o &= !b;
            }
        }
        out
    }

    pub fn is_subset_of(&self, other: &CellMask) -> bool {
        self.without(other).is_empty()
    }

    /// Whether the whole footprint of `object`, turned as it is, lies in
    /// these cells.
    pub fn covers(&self, object: &OrientedBox) -> bool {
        object.footprint(self.region).is_some_and(|cells| cells.is_subset_of(self))
    }
}

/// Whether the target must be allowed whole, or is narrowed to what is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    /// Refused unless every cell is allowed: for what changes something.
    All,
    /// Narrowed to the cells allowed, and the answer says so: for questions.
    Clip,
}

/// Where the user is.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub region: Region,
    /// Local to the region, in metres.
    pub position: [f32; 3],
    /// The cells of the parcel they stand on, those known.
    pub parcel: CellMask,
}

/// Where a call wants to look or act, in the region the user is in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    /// The parcel the user stands on.
    Parcel,
    /// The build area.
    Area,
    Point([f32; 2]),
    /// A disc, around the user when no centre is given.
    Radius {
        centre: Option<[f32; 2]>,
        metres: f32,
    },
}

/// The cells of a target, and whether some of it falls out of the region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub cells: CellMask,
    pub cut: bool,
}

impl Target {
    pub fn schema() -> Value {
        json!({
            "type": "object",
            "description": "Where, in the region the user is in, and only on land where the user may build.",
            "properties": {
                "where": { "type": "string", "enum": ["parcel", "area", "point", "radius"],
                    "description": "The user's parcel, the build area, one point, or a disc." },
                "at": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2,
                    "description": "Region x and y in metres; a disc without it is around the user." },
                "metres": { "type": "number", "exclusiveMinimum": 0, "maximum": MAX_RADIUS },
            },
            "required": ["where"],
            "additionalProperties": false,
        })
    }

    pub fn read(value: &Value) -> Result<Target, Refusal> {
        const BAD: Refusal = Refusal::BadArguments("`target` is not a place this tool reads.");
        let object = value.as_object().ok_or(BAD)?;
        if !object.keys().all(|k| matches!(k.as_str(), "where" | "at" | "metres")) {
            return Err(BAD);
        }
        let at = match object.get("at") {
            None => None,
            Some(at) => {
                let at = at.as_array().filter(|a| a.len() == 2).ok_or(BAD)?;
                Some([number(&at[0]).ok_or(BAD)?, number(&at[1]).ok_or(BAD)?])
            }
        };
        match object.get("where").and_then(Value::as_str).ok_or(BAD)? {
            "parcel" => Ok(Target::Parcel),
            "area" => Ok(Target::Area),
            "point" => at.map(Target::Point).ok_or(BAD),
            "radius" => {
                let metres = object.get("metres").and_then(number).ok_or(BAD)?;
                if !(metres > 0.0 && metres <= MAX_RADIUS) {
                    return Err(Refusal::BadArguments("The radius must be more than 0 and at most 64 metres."));
                }
                Ok(Target::Radius { centre: at, metres })
            }
            _ => Err(BAD),
        }
    }

    /// The cells it covers. `area` is the build area, if it is valid.
    pub fn cells(&self, place: &Place, area: Option<&BuildArea>) -> Result<Wanted, Refusal> {
        let region = place.region;
        let whole = |cells| Ok(Wanted { cells, cut: false });
        match *self {
            // the parcel under the user is not known yet
            Target::Parcel if place.parcel.is_empty() => Err(Refusal::LandUnresolved),
            Target::Parcel => whole(place.parcel.clone()),
            Target::Area => match area {
                Some(area) if area.region() == region => whole(area.cells()),
                Some(_) => Err(Refusal::BuildAreaInvalid),
                None => Err(Refusal::NoBuildArea),
            },
            Target::Point([x, y]) => {
                if !(x >= 0.0 && y >= 0.0 && x < region.width as f32 && y < region.height as f32) {
                    return Err(Refusal::BadArguments("That point is outside the region the user is in."));
                }
                let mut cells = CellMask::empty(region);
                cells.insert((x / CELL) as u32, (y / CELL) as u32);
                whole(cells)
            }
            Target::Radius { centre, metres } => {
                let [x, y] = centre.unwrap_or([place.position[0], place.position[1]]);
                let wanted = disc(region, x, y, metres);
                if wanted.cells.is_empty() {
                    return Err(Refusal::BadArguments("That place is outside the region the user is in."));
                }
                Ok(wanted)
            }
        }
    }
}

fn number(value: &Value) -> Option<f32> {
    value.as_f64().map(|n| n as f32).filter(|n| n.is_finite())
}

/// Every cell a disc touches.
fn disc(region: Region, x: f32, y: f32, metres: f32) -> Wanted {
    let mut cells = CellMask::empty(region);
    let (cols, rows) = region.cells();
    // the cells of an interval, those of the region (a cast of a negative
    // number to an unsigned one gives 0)
    let span = |middle: f32, count: u32| {
        let from = ((middle - metres) / CELL).floor().max(0.0) as u32;
        let to = ((middle + metres) / CELL).floor();
        if to < 0.0 { from..from } else { from..(to as u32 + 1).min(count) }
    };
    let away = |middle: f32, cell: u32| {
        let low = cell as f32 * CELL;
        (low - middle).max(middle - (low + CELL)).max(0.0)
    };
    for row in span(y, rows) {
        for col in span(x, cols) {
            let (dx, dy) = (away(x, col), away(y, row));
            if dx * dx + dy * dy <= metres * metres {
                cells.insert(col, row);
            }
        }
    }
    let cut = x - metres < 0.0 || y - metres < 0.0 || x + metres > region.width as f32 || y + metres > region.height as f32;
    Wanted { cells, cut }
}

/// What the viewer knows of the user's right to build, for the cells asked.
/// A cell in neither is not known; one in both is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandFacts {
    pub allowed: CellMask,
    pub denied: CellMask,
}

/// The cells wanted, sorted by what is known of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sorted {
    pub allowed: CellMask,
    pub denied: CellMask,
    pub unknown: CellMask,
}

impl LandFacts {
    pub fn sort(&self, wanted: &CellMask) -> Sorted {
        let denied = wanted.and(&self.denied);
        let allowed = wanted.and(&self.allowed).without(&denied);
        let unknown = wanted.without(&allowed).without(&denied);
        Sorted { allowed, denied, unknown }
    }
}

/// The land a call was granted. Only the core makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandGrant {
    cells: CellMask,
    clipped: bool,
    unresolved: bool,
}

impl LandGrant {
    /// Everything the tool may read or touch, and nothing else.
    pub fn cells(&self) -> &CellMask {
        &self.cells
    }

    /// Whether an object lies whole on the land granted: one that sticks out
    /// does not count.
    pub fn covers(&self, object: &OrientedBox) -> bool {
        self.cells.covers(object)
    }

    /// Some of the target was left out: other people's land, or past the
    /// region's edge.
    pub fn clipped(&self) -> bool {
        self.clipped
    }

    /// Some of the target could not be looked up.
    pub fn unresolved(&self) -> bool {
        self.unresolved
    }

    /// The same grant, for a part of its cells.
    pub(crate) fn narrowed(self, to: &CellMask) -> LandGrant {
        LandGrant {
            cells: self.cells.and(to),
            ..self
        }
    }

    pub(crate) fn decide(coverage: Coverage, cut: bool, sorted: Sorted) -> Result<LandGrant, Refusal> {
        let (denied, unresolved) = (!sorted.denied.is_empty(), !sorted.unknown.is_empty());
        let refused = coverage == Coverage::All && (denied || unresolved || cut);
        if refused || sorted.allowed.is_empty() {
            // what is known to be refused comes first: trying again is no use
            return Err(if unresolved && !denied {
                Refusal::LandUnresolved
            } else {
                Refusal::NoBuildRight
            });
        }
        Ok(LandGrant {
            cells: sorted.allowed,
            clipped: denied || cut,
            unresolved,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const REGION: Region = Region {
        handle: 7,
        width: 256,
        height: 256,
    };

    pub fn cells(list: &[(u32, u32)]) -> CellMask {
        let mut mask = CellMask::empty(REGION);
        for (col, row) in list {
            mask.insert(*col, *row);
        }
        mask
    }

    fn place() -> Place {
        Place {
            region: REGION,
            position: [128.0, 128.0, 25.0],
            parcel: cells(&[(32, 32), (33, 32)]),
        }
    }

    #[test]
    fn masks_combine_and_stay_in_their_region() {
        let a = cells(&[(0, 0), (63, 63), (5, 6)]);
        assert_eq!(a.iter().collect::<Vec<_>>(), [(0, 0), (5, 6), (63, 63)]);
        assert_eq!(a.count(), 3);
        let b = cells(&[(5, 6)]);
        assert_eq!(a.and(&b), b);
        assert_eq!(a.without(&b), cells(&[(0, 0), (63, 63)]));
        assert!(b.is_subset_of(&a) && !a.is_subset_of(&b));
        // outside: left out, never wrapped to another row
        assert!(cells(&[(64, 0), (0, 64), (u32::MAX, u32::MAX)]).is_empty());
        // another region's cells never stand for these
        let mut other = CellMask::empty(Region { handle: 8, ..REGION });
        other.insert(5, 6);
        assert!(b.and(&other).is_empty());
        assert_eq!(b.without(&other), b);
        assert!(!b.is_subset_of(&other));
        assert_eq!(
            CellMask::empty(Region {
                handle: 1,
                width: 0,
                height: 0
            })
            .iter()
            .count(),
            0
        );
    }

    #[test]
    fn a_target_is_read_strictly() {
        let read = |v: Value| Target::read(&v);
        assert_eq!(read(json!({ "where": "parcel" })), Ok(Target::Parcel));
        assert_eq!(read(json!({ "where": "area" })), Ok(Target::Area));
        assert_eq!(read(json!({ "where": "point", "at": [1, 2.5] })), Ok(Target::Point([1.0, 2.5])));
        assert_eq!(
            read(json!({ "where": "radius", "metres": 64 })),
            Ok(Target::Radius {
                centre: None,
                metres: 64.0
            })
        );
        for bad in [
            json!(null),
            json!("parcel"),
            json!({}),
            json!({ "where": "region" }),
            json!({ "where": "point" }),
            json!({ "where": "point", "at": [1] }),
            json!({ "where": "point", "at": ["1", 2] }),
            json!({ "where": "point", "at": [1e300, 2] }),
            json!({ "where": "radius" }),
            json!({ "where": "radius", "metres": 0 }),
            json!({ "where": "radius", "metres": -5 }),
            json!({ "where": "radius", "metres": 64.5 }),
            json!({ "where": "parcel", "region": 8 }),
        ] {
            assert!(matches!(read(bad.clone()), Err(Refusal::BadArguments(_))), "{bad}");
        }
    }

    #[test]
    fn a_target_covers_every_cell_it_touches() {
        let point = Target::Point([4.0, 7.9]).cells(&place(), None).expect("inside");
        assert_eq!(point.cells, cells(&[(1, 1)]));
        for at in [[-0.1, 3.0], [256.0, 3.0], [3.0, 300.0]] {
            assert!(Target::Point(at).cells(&place(), None).is_err(), "{at:?}");
        }
        // one metre around the corner of four cells touches the four
        let corner = Target::Radius {
            centre: Some([8.0, 8.0]),
            metres: 1.0,
        };
        let wanted = corner.cells(&place(), None).expect("inside");
        assert_eq!(wanted.cells, cells(&[(1, 1), (2, 1), (1, 2), (2, 2)]));
        assert!(!wanted.cut);
        // the corners of the square around a disc are not in it
        let disc = Target::Radius {
            centre: None,
            metres: 10.0,
        };
        let wanted = disc.cells(&place(), None).expect("inside");
        assert!(wanted.cells.contains(29, 32) && !wanted.cells.contains(29, 29));
        assert_eq!(Target::Parcel.cells(&place(), None).expect("known").cells, place().parcel);
    }

    #[test]
    fn a_disc_past_the_edge_is_cut_and_says_so() {
        let edge = Target::Radius {
            centre: Some([1.0, 1.0]),
            metres: 6.0,
        };
        let wanted = edge.cells(&place(), None).expect("touches");
        assert!(wanted.cut && wanted.cells.contains(0, 0));
        let far = |centre| {
            Target::Radius {
                centre: Some(centre),
                metres: 5.0,
            }
            .cells(&place(), None)
        };
        assert!(far([-50.0, 10.0]).is_err() && far([10.0, 900.0]).is_err());
    }

    #[test]
    fn a_cell_refused_and_allowed_is_refused_and_one_in_neither_is_unknown() {
        let facts = LandFacts {
            allowed: cells(&[(1, 1), (2, 1)]),
            denied: cells(&[(2, 1), (9, 9)]),
        };
        let sorted = facts.sort(&cells(&[(1, 1), (2, 1), (3, 1)]));
        assert_eq!(sorted.allowed, cells(&[(1, 1)]));
        assert_eq!(sorted.denied, cells(&[(2, 1)]));
        assert_eq!(sorted.unknown, cells(&[(3, 1)]));
    }

    fn decide(
        coverage: Coverage,
        cut: bool,
        allowed: &[(u32, u32)],
        denied: &[(u32, u32)],
        unknown: &[(u32, u32)],
    ) -> Result<LandGrant, Refusal> {
        let sorted = Sorted {
            allowed: cells(allowed),
            denied: cells(denied),
            unknown: cells(unknown),
        };
        LandGrant::decide(coverage, cut, sorted)
    }

    #[test]
    fn all_refuses_what_clip_narrows() {
        use Coverage::{All, Clip};
        let (a, d, u): (&[_], &[_], &[_]) = (&[(1, 1)], &[(2, 1)], &[(3, 1)]);
        assert!(decide(All, false, a, &[], &[]).is_ok_and(|g| !g.clipped() && !g.unresolved()));
        assert_eq!(decide(All, false, a, d, &[]), Err(Refusal::NoBuildRight));
        assert_eq!(decide(All, false, a, &[], u), Err(Refusal::LandUnresolved));
        assert_eq!(decide(All, false, a, d, u), Err(Refusal::NoBuildRight));
        assert_eq!(decide(All, true, a, &[], &[]), Err(Refusal::NoBuildRight));

        let clip = decide(Clip, false, a, d, &[]).expect("narrowed");
        assert!(clip.clipped() && !clip.unresolved());
        assert_eq!(*clip.cells(), cells(a), "only what is allowed");
        let clip = decide(Clip, false, a, &[], u).expect("narrowed");
        assert!(!clip.clipped() && clip.unresolved());
        assert_eq!(*clip.cells(), cells(a), "what is not known is not granted");
        assert!(decide(Clip, true, a, &[], &[]).is_ok_and(|g| g.clipped()));
        // nothing left
        assert_eq!(decide(Clip, false, &[], d, &[]), Err(Refusal::NoBuildRight));
        assert_eq!(decide(Clip, false, &[], &[], u), Err(Refusal::LandUnresolved));
        assert_eq!(decide(Clip, false, &[], &[], &[]), Err(Refusal::NoBuildRight));
    }
}
