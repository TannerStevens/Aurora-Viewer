//! The build area the user draws, and the boxes checked against it: a prim
//! is taken with its rotation, never by its middle or its size alone.

use crate::land::{CELL, CellMask, Region};

/// What a box may stick out by, in metres: the rounding of the simulator's
/// own numbers, far under anything seen.
const TOLERANCE: f32 = 0.001;

/// A box in a region: the bounding box of a prim, turned as the prim is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrientedBox {
    centre: [f32; 3],
    /// The three half sides, as vectors of the region.
    half: [[f32; 3]; 3],
}

impl OrientedBox {
    /// `size` in metres, `rotation` a quaternion (x, y, z, w) of any length.
    /// None for numbers that make no box.
    pub fn new(centre: [f32; 3], size: [f32; 3], rotation: [f32; 4]) -> Option<OrientedBox> {
        let length = rotation.iter().map(|c| c * c).sum::<f32>().sqrt();
        let sound = centre.iter().all(|c| c.is_finite()) && size.iter().all(|s| s.is_finite() && *s >= 0.0);
        if !sound || !length.is_finite() || length < 1e-6 {
            return None;
        }
        let [x, y, z, w] = rotation.map(|c| c / length);
        let axes = [
            [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * w), 2.0 * (x * z - y * w)],
            [2.0 * (x * y - z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + x * w)],
            [2.0 * (x * z + y * w), 2.0 * (y * z - x * w), 1.0 - 2.0 * (x * x + y * y)],
        ];
        let mut half = axes;
        for (axis, side) in half.iter_mut().zip(size) {
            *axis = axis.map(|c| c * side * 0.5);
        }
        Some(OrientedBox { centre, half })
    }

    /// The lowest and highest it reaches along an axis of the region.
    fn span(&self, axis: usize) -> (f32, f32) {
        let reach: f32 = self.half.iter().map(|h| h[axis].abs()).sum();
        (self.centre[axis] - reach, self.centre[axis] + reach)
    }

    /// How far the shadow on the ground reaches from the middle along `n`.
    fn shadow(&self, n: [f32; 2]) -> f32 {
        self.half.iter().map(|h| (h[0] * n[0] + h[1] * n[1]).abs()).sum()
    }

    /// Every cell its shadow on the ground touches. None when some of it is
    /// out of the region.
    pub fn footprint(&self, region: Region) -> Option<CellMask> {
        let ((west, east), (south, north)) = (self.span(0), self.span(1));
        if west < -TOLERANCE || south < -TOLERANCE || east > region.width as f32 + TOLERANCE || north > region.height as f32 + TOLERANCE {
            return None;
        }
        let mut cells = CellMask::empty(region);
        let cell = |metres: f32| (metres / CELL).max(0.0) as u32;
        for row in cell(south + TOLERANCE)..=cell(north - TOLERANCE) {
            for col in cell(west + TOLERANCE)..=cell(east - TOLERANCE) {
                if self.touches(col, row) {
                    cells.insert(col, row);
                }
            }
        }
        Some(cells)
    }

    /// Whether the shadow meets a cell already within its spans: separating
    /// axes, those of the shadow's own edges (the cell's are the spans).
    fn touches(&self, col: u32, row: u32) -> bool {
        let middle = [(col as f32 + 0.5) * CELL, (row as f32 + 0.5) * CELL];
        let apart = [middle[0] - self.centre[0], middle[1] - self.centre[1]];
        self.half.iter().all(|edge| {
            let length = edge[0].hypot(edge[1]);
            if length < 1e-6 {
                return true;
            }
            let n = [-edge[1] / length, edge[0] / length];
            let distance = (apart[0] * n[0] + apart[1] * n[1]).abs();
            distance < self.shadow(n) + CELL * 0.5 * (n[0].abs() + n[1].abs()) - TOLERANCE
        })
    }
}

/// The box the user drew: whole 4 m cells of one region, and a height range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BuildArea {
    region: Region,
    /// First and last cell, both in.
    from: (u32, u32),
    to: (u32, u32),
    floor: f32,
    ceiling: f32,
}

impl BuildArea {
    /// From two opposite corners on the ground and two heights, in any
    /// order: grown to whole cells. None when it is not in the region or
    /// has no height.
    pub fn new(region: Region, a: [f32; 2], b: [f32; 2], heights: [f32; 2]) -> Option<BuildArea> {
        if !a.iter().chain(&b).chain(&heights).all(|c| c.is_finite()) {
            return None;
        }
        let low = [a[0].min(b[0]), a[1].min(b[1])];
        let high = [a[0].max(b[0]), a[1].max(b[1])];
        let (floor, ceiling) = (heights[0].min(heights[1]), heights[0].max(heights[1]));
        if low[0] < 0.0 || low[1] < 0.0 || high[0] > region.width as f32 || high[1] > region.height as f32 || ceiling <= floor {
            return None;
        }
        let first = |metres: f32| (metres / CELL).floor() as u32;
        let from = (first(low[0]), first(low[1]));
        // an edge on the line between two cells belongs to the lower one
        let last = |metres: f32, from: u32| ((metres / CELL).ceil() as u32).saturating_sub(1).max(from);
        let to = (last(high[0], from.0), last(high[1], from.1));
        let area = BuildArea {
            region,
            from,
            to,
            floor,
            ceiling,
        };
        let count = |from: u32, to: u32| (to - from + 1) as usize;
        // a corner on the far edge of the region has no cell
        (area.cells().count() == count(from.0, to.0) * count(from.1, to.1)).then_some(area)
    }

    pub fn region(&self) -> Region {
        self.region
    }

    /// The south-west and north-east corners, in metres.
    pub fn corners(&self) -> ([f32; 3], [f32; 3]) {
        let metres = |cell: u32| cell as f32 * CELL;
        (
            [metres(self.from.0), metres(self.from.1), self.floor],
            [metres(self.to.0 + 1), metres(self.to.1 + 1), self.ceiling],
        )
    }

    pub fn cells(&self) -> CellMask {
        let mut cells = CellMask::empty(self.region);
        for row in self.from.1..=self.to.1 {
            for col in self.from.0..=self.to.0 {
                cells.insert(col, row);
            }
        }
        cells
    }

    /// Whether all of `object`, turned as it is, is in the area.
    pub fn contains(&self, object: &OrientedBox) -> bool {
        let (low, high) = self.corners();
        (0..3).all(|axis| {
            let (from, to) = object.span(axis);
            from >= low[axis] - TOLERANCE && to <= high[axis] + TOLERANCE
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::land::tests::{REGION, cells};

    const UPRIGHT: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

    fn turned(axis: usize, degrees: f32) -> [f32; 4] {
        let half = degrees.to_radians() * 0.5;
        let mut q = [0.0, 0.0, 0.0, half.cos()];
        q[axis] = half.sin();
        q
    }

    fn block(centre: [f32; 3], size: [f32; 3], rotation: [f32; 4]) -> OrientedBox {
        OrientedBox::new(centre, size, rotation).expect("a box")
    }

    /// 8 to 16 m each way, 20 to 30 m high.
    fn area() -> BuildArea {
        BuildArea::new(REGION, [8.0, 8.0], [16.0, 16.0], [20.0, 30.0]).expect("an area")
    }

    #[test]
    fn an_area_grows_to_whole_cells() {
        let drawn = BuildArea::new(REGION, [15.0, 9.0], [8.5, 15.9], [30.0, 20.0]).expect("an area");
        assert_eq!(drawn, area(), "corners in any order");
        assert_eq!(drawn.corners(), ([8.0, 8.0, 20.0], [16.0, 16.0, 30.0]));
        assert_eq!(drawn.cells(), cells(&[(2, 2), (3, 2), (2, 3), (3, 3)]));
        // the whole region, and a single click
        let whole = BuildArea::new(REGION, [0.0, 0.0], [256.0, 256.0], [0.0, 1.0]).expect("the region");
        assert_eq!(whole.cells().count(), 64 * 64);
        let click = BuildArea::new(REGION, [8.0, 8.0], [8.0, 8.0], [0.0, 1.0]).expect("a cell");
        assert_eq!(click.cells(), cells(&[(2, 2)]));
    }

    #[test]
    fn an_area_out_of_the_region_is_none() {
        let new = |a, b, heights| BuildArea::new(REGION, a, b, heights);
        assert_eq!(new([-1.0, 0.0], [8.0, 8.0], [0.0, 9.0]), None);
        assert_eq!(new([0.0, 0.0], [257.0, 8.0], [0.0, 9.0]), None);
        assert_eq!(new([256.0, 0.0], [256.0, 8.0], [0.0, 9.0]), None);
        assert_eq!(new([0.0, 0.0], [8.0, 8.0], [9.0, 9.0]), None);
        assert_eq!(new([0.0, f32::NAN], [8.0, 8.0], [0.0, 9.0]), None);
    }

    #[test]
    fn numbers_that_make_no_box() {
        assert!(OrientedBox::new([0.0; 3], [1.0; 3], [0.0; 4]).is_none());
        assert!(OrientedBox::new([f32::NAN, 0.0, 0.0], [1.0; 3], UPRIGHT).is_none());
        assert!(OrientedBox::new([0.0; 3], [1.0, -1.0, 1.0], UPRIGHT).is_none());
        assert!(OrientedBox::new([0.0; 3], [1.0, f32::INFINITY, 1.0], UPRIGHT).is_none());
        // a rotation of another length is the same rotation
        assert_eq!(
            OrientedBox::new([1.0; 3], [2.0; 3], [0.0, 0.0, 0.0, 9.0]),
            OrientedBox::new([1.0; 3], [2.0; 3], UPRIGHT)
        );
    }

    #[test]
    fn containment_follows_the_rotation() {
        let fits = |centre, size, rotation| area().contains(&block(centre, size, rotation));
        let middle = [12.0, 12.0, 25.0];
        assert!(fits(middle, [8.0, 8.0, 10.0], UPRIGHT), "exactly the area");
        assert!(!fits(middle, [8.1, 8.0, 10.0], UPRIGHT));
        assert!(!fits(middle, [8.0, 8.0, 10.0], turned(2, 45.0)), "its corners stick out");
        assert!(fits(middle, [5.6, 5.6, 10.0], turned(2, 45.0)));
        // 10 m high upright; lying down it is 10 m long
        assert!(fits(middle, [1.0, 1.0, 10.0], UPRIGHT));
        assert!(!fits(middle, [1.0, 1.0, 10.0], turned(0, 90.0)));
        assert!(!fits(middle, [1.0, 1.0, 10.0], turned(1, 90.0)));
        assert!(fits(middle, [10.0, 1.0, 1.0], turned(1, 90.0)), "stood up it fits");
        // the middle alone is not enough
        assert!(!fits([8.1, 12.0, 25.0], [1.0; 3], UPRIGHT));
        assert!(!fits([12.0, 12.0, 20.1], [1.0; 3], UPRIGHT));
    }

    #[test]
    fn a_footprint_is_the_cells_the_shadow_touches() {
        let shadow = |centre, size, rotation| block(centre, size, rotation).footprint(REGION);
        assert_eq!(
            shadow([10.0, 10.0, 0.0], [4.0; 3], UPRIGHT),
            Some(cells(&[(2, 2)])),
            "exactly a cell"
        );
        assert_eq!(
            shadow([12.0, 10.0, 0.0], [1.0; 3], UPRIGHT),
            Some(cells(&[(2, 2), (3, 2)])),
            "across a line"
        );
        // a long thin prim at 45 degrees crosses the diagonal cells, not
        // the far corners of the square around it
        let long = shadow([12.0, 12.0, 0.0], [16.0, 0.1, 0.1], turned(2, 45.0)).expect("inside");
        assert!(long.contains(2, 2) && long.contains(3, 3) && long.contains(1, 1));
        assert!(!long.contains(1, 4) && !long.contains(4, 1));
        // out of the region: no footprint, so no land covers it
        assert_eq!(shadow([0.2, 10.0, 0.0], [1.0; 3], UPRIGHT), None);
        assert_eq!(shadow([255.9, 10.0, 0.0], [1.0; 3], UPRIGHT), None);
        assert!(!cells(&[(0, 2)]).covers(&block([0.2, 10.0, 0.0], [1.0; 3], UPRIGHT)));
    }

    #[test]
    fn land_covers_an_object_only_whole() {
        let land = cells(&[(2, 2)]);
        assert!(land.covers(&block([10.0, 10.0, 0.0], [1.0; 3], UPRIGHT)));
        assert!(!land.covers(&block([11.8, 10.0, 0.0], [1.0; 3], UPRIGHT)));
        assert!(land.covers(&block([10.0, 10.0, 0.0], [0.0; 3], UPRIGHT)), "a point");
    }
}
