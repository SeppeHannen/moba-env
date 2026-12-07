use super::{CELL, GRID_W, MAP_SIZE};
use crate::math::Vec2;

pub type BushId = u16;

/// Step used by `flash_destination` when backing out of a wall.
const FLASH_STEP: f32 = 25.0;
/// Distance kept short of a wall by `advance_until_wall`.
const WALL_MARGIN: f32 = 0.05;

/// 240 by 240 grid of 50-unit cells holding walls and bush membership.
#[derive(Clone, Debug)]
pub struct NavGrid {
    wall: Vec<bool>,
    bush: Vec<Option<BushId>>,
}

impl Default for NavGrid {
    fn default() -> NavGrid {
        NavGrid::new_open()
    }
}

/// Cell containing `p`, or `None` outside the map. A cell holds its left and top
/// edges, not its right and bottom ones, so the map spans `0 <= x < MAP_SIZE` and
/// `0 < y <= MAP_SIZE`. `mirror` turns left edges into top edges, so a point on a
/// cell edge or corner, as every authored map point is, and its mirror image fall in
/// mirror-image cells; with every cell holding its bottom edge instead, Red's paths
/// and sight lines from such points differed from Blue's.
pub(crate) fn cell_of(p: Vec2) -> Option<(usize, usize)> {
    if !(p.x >= 0.0 && p.y > 0.0 && p.x < MAP_SIZE && p.y <= MAP_SIZE) {
        return None;
    }
    let ix = (column(p.x / CELL) as usize).min(GRID_W - 1);
    let iy = (row(p.y / CELL) as usize).min(GRID_W - 1);
    Some((ix, iy))
}

/// The column holding `x`, in cells: a vertical edge belongs to the cell on its right.
fn column(x: f32) -> f32 {
    x.floor()
}

/// The row holding `y`, in cells: a horizontal edge belongs to the cell below it.
fn row(y: f32) -> f32 {
    y.ceil() - 1.0
}

pub(crate) fn cell_center(ix: usize, iy: usize) -> Vec2 {
    Vec2::new((ix as f32 + 0.5) * CELL, (iy as f32 + 0.5) * CELL)
}

/// Even-odd point in polygon test.
pub fn inside_polygon(p: Vec2, poly: &[Vec2]) -> bool {
    let mut inside = false;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

impl NavGrid {
    pub fn new_open() -> NavGrid {
        NavGrid {
            wall: vec![false; GRID_W * GRID_W],
            bush: vec![None; GRID_W * GRID_W],
        }
    }

    pub(crate) fn index(ix: usize, iy: usize) -> usize {
        iy * GRID_W + ix
    }

    /// Calls `f` for every cell whose centre lies inside `poly`.
    fn rasterize(poly: &[Vec2], mut f: impl FnMut(usize)) {
        if poly.len() < 3 {
            return;
        }
        let (mut lo, mut hi) = (poly[0], poly[0]);
        for p in poly {
            lo = Vec2::new(lo.x.min(p.x), lo.y.min(p.y));
            hi = Vec2::new(hi.x.max(p.x), hi.y.max(p.y));
        }
        let last = (GRID_W - 1) as f32;
        let x0 = (lo.x / CELL - 1.0).floor().clamp(0.0, last) as usize;
        let x1 = (hi.x / CELL + 1.0).ceil().clamp(0.0, last) as usize;
        let y0 = (lo.y / CELL - 1.0).floor().clamp(0.0, last) as usize;
        let y1 = (hi.y / CELL + 1.0).ceil().clamp(0.0, last) as usize;
        for iy in y0..=y1 {
            for ix in x0..=x1 {
                if inside_polygon(cell_center(ix, iy), poly) {
                    f(NavGrid::index(ix, iy));
                }
            }
        }
    }

    pub fn add_wall_polygon(&mut self, poly: &[Vec2]) {
        let wall = &mut self.wall;
        NavGrid::rasterize(poly, |i| wall[i] = true);
    }

    pub fn add_bush_polygon(&mut self, id: BushId, poly: &[Vec2]) {
        let bush = &mut self.bush;
        NavGrid::rasterize(poly, |i| bush[i] = Some(id));
    }

    pub(crate) fn cell_open(&self, ix: usize, iy: usize) -> bool {
        !self.wall[NavGrid::index(ix, iy)]
    }

    /// Signed-coordinate variant: cells outside the map are not open.
    pub(crate) fn cell_open_signed(&self, cx: i32, cy: i32) -> bool {
        let w = GRID_W as i32;
        cx >= 0 && cy >= 0 && cx < w && cy < w && self.cell_open(cx as usize, cy as usize)
    }

    pub fn is_walkable(&self, p: Vec2) -> bool {
        cell_of(p).is_some_and(|(ix, iy)| self.cell_open(ix, iy))
    }

    pub fn bush_at(&self, p: Vec2) -> Option<BushId> {
        cell_of(p).and_then(|(ix, iy)| self.bush[NavGrid::index(ix, iy)])
    }

    /// Parameter `t` in `[0, 1]` at which the segment `a -> b` first enters a
    /// non-walkable cell (`0.0` if it starts in one), or `None` if it never does.
    /// Grid DDA; a segment passing exactly through a cell corner checks both
    /// side cells so it cannot slip between two diagonal walls. Neither axis steps
    /// past the end cell's, so the walk always reaches the end cell, even when the
    /// crossing into it rounds to just past the segment's end (reported as `1.0`).
    fn first_blocked(&self, a: Vec2, b: Vec2) -> Option<f32> {
        let (ax, ay) = (a.x / CELL, a.y / CELL);
        let (bx, by) = (b.x / CELL, b.y / CELL);
        let (mut cx, mut cy) = (column(ax) as i32, row(ay) as i32);
        let (ex, ey) = (column(bx) as i32, row(by) as i32);
        if !self.cell_open_signed(cx, cy) {
            return Some(0.0);
        }
        let (dx, dy) = (bx - ax, by - ay);
        let sx: i32 = if dx > 0.0 { 1 } else { -1 };
        let sy: i32 = if dy > 0.0 { 1 } else { -1 };
        let mut tmax_x = if dx > 0.0 {
            ((cx + 1) as f32 - ax) / dx
        } else if dx < 0.0 {
            (ax - cx as f32) / -dx
        } else {
            f32::INFINITY
        };
        let mut tmax_y = if dy > 0.0 {
            ((cy + 1) as f32 - ay) / dy
        } else if dy < 0.0 {
            (ay - cy as f32) / -dy
        } else {
            f32::INFINITY
        };
        let tdelta_x = if dx != 0.0 {
            1.0 / dx.abs()
        } else {
            f32::INFINITY
        };
        let tdelta_y = if dy != 0.0 {
            1.0 / dy.abs()
        } else {
            f32::INFINITY
        };
        // In i64: a far end beyond the map saturates its cell to the edge of i32.
        let span = |from: i32, to: i32| (i64::from(to) - i64::from(from)).abs();
        let max_steps = span(cx, ex) + span(cy, ey) + 2;
        for _ in 0..max_steps {
            if cx == ex && cy == ey {
                break;
            }
            if cx == ex {
                tmax_x = f32::INFINITY;
            }
            if cy == ey {
                tmax_y = f32::INFINITY;
            }
            let t = tmax_x.min(tmax_y).min(1.0);
            if tmax_x < tmax_y {
                cx += sx;
                tmax_x += tdelta_x;
            } else if tmax_y < tmax_x {
                cy += sy;
                tmax_y += tdelta_y;
            } else {
                if !self.cell_open_signed(cx + sx, cy) || !self.cell_open_signed(cx, cy + sy) {
                    return Some(t);
                }
                cx += sx;
                cy += sy;
                tmax_x += tdelta_x;
                tmax_y += tdelta_y;
            }
            if !self.cell_open_signed(cx, cy) {
                return Some(t);
            }
        }
        None
    }

    pub fn line_of_sight(&self, a: Vec2, b: Vec2) -> bool {
        self.first_blocked(a, b).is_none()
    }

    pub fn advance_until_wall(&self, from: Vec2, to: Vec2) -> Vec2 {
        match self.first_blocked(from, to) {
            None => to,
            Some(t) => {
                let len = from.distance(to);
                let d = (t * len - WALL_MARGIN).max(0.0);
                from.move_towards(to, d)
            }
        }
    }

    /// `p` if walkable, else the centre of the open cell nearest it. Of cells equally
    /// near, as often happens from a point on a cell corner, the one nearer the line
    /// `mirror` reflects across wins, then the lower `ix - iy`. `mirror` keeps both, so
    /// a point and its mirror image get mirror-image answers; only a point on that line
    /// can have two, and it takes the one on Blue's side. A point off the map is first
    /// moved to the nearest point of the map, kept half a unit inside the right and
    /// bottom edges, which the map leaves out (see `cell_of`).
    pub fn nearest_walkable(&self, p: Vec2) -> Vec2 {
        let p = Vec2::new(p.x.clamp(0.0, MAP_SIZE - 0.5), p.y.clamp(0.5, MAP_SIZE));
        let Some((cx, cy)) = cell_of(p) else {
            return p;
        };
        if self.cell_open(cx, cy) {
            return p;
        }
        let axis = GRID_W as i32 - 1;
        let key = |ix: i32, iy: i32, d: f32| (d, (ix + iy - axis).abs(), ix - iy, ix + iy);
        let (cx, cy) = (cx as i32, cy as i32);
        let mut best: Option<((f32, i32, i32, i32), Vec2)> = None;
        for r in 1..GRID_W as i32 {
            // Every cell in ring `r` is at least (r - 1) cells from `p`.
            if let Some(((d, ..), _)) = best {
                let ring_min = (r - 1) as f32 * CELL;
                if ring_min * ring_min >= d {
                    break;
                }
            }
            for iy in (cy - r)..=(cy + r) {
                let edge_row = iy == cy - r || iy == cy + r;
                let step = if edge_row { 1 } else { 2 * r };
                let mut ix = cx - r;
                while ix <= cx + r {
                    if self.cell_open_signed(ix, iy) {
                        let c = cell_center(ix as usize, iy as usize);
                        let k = key(ix, iy, c.distance_sq(p));
                        if best.is_none_or(|(bk, _)| k < bk) {
                            best = Some((k, c));
                        }
                    }
                    ix += step;
                }
            }
        }
        best.map_or(p, |(_, c)| c)
    }

    pub fn flash_destination(&self, from: Vec2, to: Vec2) -> Vec2 {
        if self.is_walkable(to) {
            return to;
        }
        let back = from - to;
        let total = back.length();
        let dir = back.normalized();
        let mut dist = FLASH_STEP;
        while dist < total {
            let c = to + dir * dist;
            if self.is_walkable(c) {
                return c;
            }
            dist += FLASH_STEP;
        }
        from
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::mirror;
    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Vec2> {
        vec![
            Vec2::new(x0, y0),
            Vec2::new(x1, y0),
            Vec2::new(x1, y1),
            Vec2::new(x0, y1),
        ]
    }
    fn walled() -> NavGrid {
        let mut g = NavGrid::new_open();
        g.add_wall_polygon(&rect(5000.0, 0.0, 5100.0, 11000.0));
        g
    }
    #[test]
    fn outside_map_not_walkable() {
        let g = NavGrid::new_open();
        assert!(!g.is_walkable(Vec2::new(-1.0, 10.0)));
        assert!(!g.is_walkable(Vec2::new(12000.0, 10.0)));
    }
    #[test]
    fn sight_toward_a_far_off_map_point_is_blocked() {
        let g = NavGrid::new_open();
        let from = Vec2::new(6000.0, 6000.0);
        for far in [
            Vec2::new(1e12, 1e12),
            Vec2::new(-1e12, 1e12),
            Vec2::new(-1e30, -1e30),
        ] {
            assert!(!g.line_of_sight(from, far), "{far:?}");
        }
    }
    #[test]
    fn wall_blocks_walk_and_sight() {
        let g = walled();
        assert!(!g.is_walkable(Vec2::new(5050.0, 500.0)));
        assert!(!g.line_of_sight(Vec2::new(4000.0, 500.0), Vec2::new(6000.0, 500.0)));
        assert!(g.line_of_sight(Vec2::new(4000.0, 11500.0), Vec2::new(6000.0, 11500.0)));
    }
    #[test]
    fn bush_lookup() {
        let mut g = NavGrid::new_open();
        g.add_bush_polygon(3, &rect(100.0, 100.0, 400.0, 400.0));
        assert_eq!(g.bush_at(Vec2::new(250.0, 250.0)), Some(3));
        assert_eq!(g.bush_at(Vec2::new(600.0, 250.0)), None);
    }
    #[test]
    fn advance_until_wall_stops_short() {
        let p = walled().advance_until_wall(Vec2::new(4500.0, 500.0), Vec2::new(5500.0, 500.0));
        assert!(p.x < 5000.0 && p.x > 4900.0);
    }
    #[test]
    fn flash_destination_backs_out_of_wall() {
        let g = walled();
        let p = g.flash_destination(Vec2::new(4700.0, 500.0), Vec2::new(5060.0, 500.0));
        assert!(g.is_walkable(p) && p.x < 5000.0);
    }
    #[test]
    fn flash_onto_its_own_point_stays_there() {
        let g = walled();
        for p in [Vec2::new(4000.0, 500.0), Vec2::new(5050.0, 500.0)] {
            assert_eq!(g.flash_destination(p, p), p);
        }
    }

    /// On the standard map, `nearest_walkable` of points in walls and off the map is
    /// what its doc defines, found by a search of the open cells in a square around
    /// the point that grows until no cell outside it can be as near.
    #[test]
    fn nearest_walkable_matches_a_search_of_the_cells_around_the_point() {
        let map = crate::map::MapData::standard();
        let g = &map.grid;
        let blue_fountain = map.fountains[crate::types::Team::Blue.index()];
        // The nearest point of the map, half a unit inside the edges it leaves out.
        let onto_map =
            |p: Vec2| Vec2::new(p.x.max(0.0).min(MAP_SIZE - 0.5), p.y.max(0.5).min(MAP_SIZE));
        let expected = |p: Vec2| {
            let p = onto_map(p);
            if g.is_walkable(p) {
                return p;
            }
            // Nearer `p`, then nearer the line `mirror` reflects across (half the way
            // to the cell's mirror image), then the lower `ix - iy`, then Blue's side.
            let key = |ix: usize, iy: usize| {
                let c = cell_center(ix, iy);
                let to_line = c.distance_sq(mirror(c));
                let diagonal = ix as i32 - iy as i32;
                (
                    c.distance_sq(p),
                    to_line,
                    diagonal,
                    c.distance_sq(blue_fountain),
                )
            };
            let (cx, cy) = cell_of(p).expect("on the map");
            let mut half = 4;
            loop {
                let (xs, ys) = (
                    cx.saturating_sub(half)..=(cx + half).min(GRID_W - 1),
                    cy.saturating_sub(half)..=(cy + half).min(GRID_W - 1),
                );
                let best = (ys.flat_map(|iy| xs.clone().map(move |ix| (ix, iy))))
                    .filter(|&(ix, iy)| g.cell_open(ix, iy))
                    .map(|(ix, iy)| (key(ix, iy), cell_center(ix, iy)))
                    .min_by(|a, b| a.0.partial_cmp(&b.0).expect("finite keys"));
                // A cell outside the square is more than `half` cells from `p`.
                let reach = half as f32 * CELL;
                match best {
                    Some(((d, ..), c)) if d < reach * reach || half >= GRID_W => return c,
                    _ => half *= 2,
                }
            }
        };
        let (mut checked, mut off_map_onto_open_ground) = (0, 0);
        // Every 125 units, cell centres, edges, and corners included, from 500
        // outside the map.
        for i in -4..=100 {
            for j in -4..=100 {
                let p = Vec2::new(i as f32 * 125.0, j as f32 * 125.0);
                if g.is_walkable(p) {
                    continue;
                }
                assert_eq!(g.nearest_walkable(p), expected(p), "{p:?}");
                checked += 1;
                if cell_of(p).is_none() && g.is_walkable(onto_map(p)) {
                    off_map_onto_open_ground += 1;
                }
            }
        }
        assert!(checked > 2000, "{checked}");
        assert!(off_map_onto_open_ground > 0);
    }

    #[test]
    fn nearest_walkable_clamps_into_map() {
        let g = walled();
        assert!(g.is_walkable(g.nearest_walkable(Vec2::new(-500.0, 20000.0))));
        assert!(g.is_walkable(g.nearest_walkable(Vec2::new(5050.0, 500.0))));
    }
    #[test]
    fn mirrored_wall_polygons_both_block() {
        let mut g = NavGrid::new_open();
        let poly = rect(1000.0, 2000.0, 1500.0, 2600.0);
        g.add_wall_polygon(&poly);
        let mirrored: Vec<Vec2> = poly.iter().map(|p| mirror(*p)).collect();
        g.add_wall_polygon(&mirrored);
        for p in [Vec2::new(1225.0, 2325.0), mirror(Vec2::new(1225.0, 2325.0))] {
            assert!(!g.is_walkable(p));
        }
        assert!(g.is_walkable(Vec2::new(6000.0, 6000.0)));
    }
    /// `mirror` swaps x with y and reverses both, so the closed side of a cell must
    /// swap with it: a point on a cell edge or corner (every authored map point is
    /// one) falls in the mirror image of the cell its mirror image falls in.
    #[test]
    fn cell_of_commutes_with_mirror() {
        let flip = |(ix, iy): (usize, usize)| (GRID_W - 1 - iy, GRID_W - 1 - ix);
        for i in 0..=2 * GRID_W {
            for j in 0..=2 * GRID_W {
                let p = Vec2::new(i as f32 * CELL / 2.0, j as f32 * CELL / 2.0);
                assert_eq!(cell_of(mirror(p)), cell_of(p).map(flip), "{p:?}");
            }
        }
    }

    /// On a mirror-symmetric grid, walkability, bushes, the nearest walkable point, and
    /// sight from points on cell edges and corners next to a wall and a bush give the
    /// mirrored answers.
    #[test]
    fn grid_queries_on_cell_edges_commute_with_mirror() {
        let mut g = NavGrid::new_open();
        let wall = rect(1000.0, 2000.0, 1500.0, 2600.0);
        let bush = rect(1500.0, 2200.0, 1800.0, 2600.0);
        let flip = |poly: &[Vec2]| poly.iter().map(|&p| mirror(p)).collect::<Vec<_>>();
        g.add_wall_polygon(&wall);
        g.add_wall_polygon(&flip(&wall));
        g.add_bush_polygon(0, &bush);
        g.add_bush_polygon(1, &flip(&bush));
        let lattice: Vec<Vec2> = (36..=76)
            .flat_map(|i| (76..=108).map(move |j| Vec2::new(i as f32 * 25.0, j as f32 * 25.0)))
            .collect();
        let targets = [
            (900.0, 1900.0),
            (1250.0, 2800.0),
            (1900.0, 2400.0),
            (1650.0, 1900.0),
        ];
        for &a in &lattice {
            assert_eq!(g.is_walkable(a), g.is_walkable(mirror(a)), "{a:?}");
            assert_eq!(
                g.bush_at(a).is_some(),
                g.bush_at(mirror(a)).is_some(),
                "{a:?}"
            );
            assert_eq!(
                mirror(g.nearest_walkable(a)),
                g.nearest_walkable(mirror(a)),
                "{a:?}"
            );
            for b in targets.map(|(x, y)| Vec2::new(x, y)) {
                let (los, mirrored) =
                    (g.line_of_sight(a, b), g.line_of_sight(mirror(a), mirror(b)));
                assert_eq!(los, mirrored, "{a:?} to {b:?}");
            }
        }
    }

    /// A segment ending on the near edge of a wall cell ends inside the wall (a cell
    /// holds its left and top edges), though the crossing into that cell rounds to
    /// just past the segment's end.
    #[test]
    fn segment_ending_on_a_wall_cell_edge_is_blocked() {
        let mut g = NavGrid::new_open();
        g.add_wall_polygon(&rect(4150.0, 5700.0, 4200.0, 5750.0));
        let (a, b) = (Vec2::new(3675.0, 5750.0), Vec2::new(4150.0, 5725.0));
        assert!(g.is_walkable(a) && !g.is_walkable(b));
        assert_eq!(g.first_blocked(a, b), Some(1.0));
        assert!(!g.line_of_sight(a, b));
        assert!(g.is_walkable(g.advance_until_wall(a, b)));
    }

    #[test]
    fn diagonal_sight_does_not_slip_between_wall_corners() {
        let mut g = NavGrid::new_open();
        g.add_wall_polygon(&rect(1000.0, 1050.0, 1050.0, 1100.0));
        g.add_wall_polygon(&rect(1050.0, 1000.0, 1100.0, 1050.0));
        assert!(!g.line_of_sight(Vec2::new(1010.0, 1010.0), Vec2::new(1140.0, 1140.0)));
    }
}
