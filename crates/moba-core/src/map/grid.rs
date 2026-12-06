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

/// Cell containing `p`, or `None` outside the map.
pub(crate) fn cell_of(p: Vec2) -> Option<(usize, usize)> {
    if !(p.x >= 0.0 && p.y >= 0.0 && p.x < MAP_SIZE && p.y < MAP_SIZE) {
        return None;
    }
    let ix = ((p.x / CELL).floor() as usize).min(GRID_W - 1);
    let iy = ((p.y / CELL).floor() as usize).min(GRID_W - 1);
    Some((ix, iy))
}

pub(crate) fn cell_center(ix: usize, iy: usize) -> Vec2 {
    Vec2::new((ix as f32 + 0.5) * CELL, (iy as f32 + 0.5) * CELL)
}

/// Even-odd point in polygon test.
fn inside_polygon(p: Vec2, poly: &[Vec2]) -> bool {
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
    fn cell_open_signed(&self, cx: i32, cy: i32) -> bool {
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
    /// side cells so it cannot slip between two diagonal walls.
    fn first_blocked(&self, a: Vec2, b: Vec2) -> Option<f32> {
        let (ax, ay) = (a.x / CELL, a.y / CELL);
        let (bx, by) = (b.x / CELL, b.y / CELL);
        let (mut cx, mut cy) = (ax.floor() as i32, ay.floor() as i32);
        let (ex, ey) = (bx.floor() as i32, by.floor() as i32);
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
            let t = tmax_x.min(tmax_y);
            if t > 1.0 {
                break;
            }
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

    pub fn nearest_walkable(&self, p: Vec2) -> Vec2 {
        let max = MAP_SIZE - 0.5;
        let p = Vec2::new(p.x.clamp(0.0, max), p.y.clamp(0.0, max));
        let Some((cx, cy)) = cell_of(p) else {
            return p;
        };
        if self.cell_open(cx, cy) {
            return p;
        }
        let (cx, cy) = (cx as i32, cy as i32);
        let mut best: Option<(f32, Vec2)> = None;
        for r in 1..GRID_W as i32 {
            // Every cell in ring `r` is at least (r - 1) cells from `p`.
            if let Some((d, _)) = best {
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
                        let d = c.distance_sq(p);
                        if best.is_none_or(|(bd, _)| d < bd) {
                            best = Some((d, c));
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
    #[test]
    fn diagonal_sight_does_not_slip_between_wall_corners() {
        let mut g = NavGrid::new_open();
        g.add_wall_polygon(&rect(1000.0, 1050.0, 1050.0, 1100.0));
        g.add_wall_polygon(&rect(1050.0, 1000.0, 1100.0, 1050.0));
        assert!(!g.line_of_sight(Vec2::new(1010.0, 1010.0), Vec2::new(1140.0, 1140.0)));
    }
}
