use super::GRID_W;
use super::grid::{NavGrid, cell_center, cell_of};
use crate::math::Vec2;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::f32::consts::SQRT_2;

const NONE: u32 = u32::MAX;

/// Octile distance between two cells, in cell units.
fn octile(a: (usize, usize), b: (usize, usize)) -> f32 {
    let dx = a.0.abs_diff(b.0) as f32;
    let dy = a.1.abs_diff(b.1) as f32;
    dx + dy + (SQRT_2 - 2.0) * dx.min(dy)
}

/// A* over cells (8 neighbours, no corner cutting). Returns cell indices from
/// `start` to `goal` inclusive, or `None` if unreachable.
/// Heap entries are ordered by `(f, larger g first, cell index)`: preferring larger g
/// on equal f prunes octile plateaus, and the index keeps ties stable.
fn astar(grid: &NavGrid, start: (usize, usize), goal: (usize, usize)) -> Option<Vec<usize>> {
    const N: usize = GRID_W * GRID_W;
    let mut g = vec![f32::INFINITY; N];
    let mut parent = vec![NONE; N];
    let mut closed = vec![false; N];
    let mut heap: BinaryHeap<Reverse<(u32, Reverse<u32>, u32)>> = BinaryHeap::new();
    let s = NavGrid::index(start.0, start.1);
    let t = NavGrid::index(goal.0, goal.1);
    g[s] = 0.0;
    // f is non-negative, so its bit pattern orders the same as its value.
    heap.push(Reverse((
        octile(start, goal).to_bits(),
        Reverse(0),
        s as u32,
    )));
    while let Some(Reverse((_, _, cur))) = heap.pop() {
        let cur = cur as usize;
        if closed[cur] {
            continue;
        }
        closed[cur] = true;
        if cur == t {
            let mut path = vec![t];
            let mut c = t;
            while parent[c] != NONE {
                c = parent[c] as usize;
                path.push(c);
            }
            path.reverse();
            return Some(path);
        }
        let (cx, cy) = ((cur % GRID_W) as i32, (cur / GRID_W) as i32);
        let open = |x: i32, y: i32| grid.cell_open_signed(x, y);
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (nx, ny) = (cx + dx, cy + dy);
                if !open(nx, ny) {
                    continue;
                }
                let diagonal = dx != 0 && dy != 0;
                if diagonal && !(open(cx + dx, cy) && open(cx, cy + dy)) {
                    continue;
                }
                let n = NavGrid::index(nx as usize, ny as usize);
                if closed[n] {
                    continue;
                }
                let ng = g[cur] + if diagonal { SQRT_2 } else { 1.0 };
                if ng < g[n] {
                    g[n] = ng;
                    parent[n] = cur as u32;
                    let f = ng + octile((nx as usize, ny as usize), goal);
                    heap.push(Reverse((f.to_bits(), Reverse(ng.to_bits()), n as u32)));
                }
            }
        }
    }
    None
}

/// Waypoints after `from`; the last is `to`, or `nearest_walkable(to)` if `to`
/// is inside a wall. `None` only when no walkable route exists.
pub fn find_path(grid: &NavGrid, from: Vec2, to: Vec2) -> Option<Vec<Vec2>> {
    let target = if grid.is_walkable(to) {
        to
    } else {
        grid.nearest_walkable(to)
    };
    if !grid.is_walkable(target) {
        return None;
    }
    if grid.line_of_sight(from, target) {
        return Some(vec![target]);
    }
    let start_pos = if grid.is_walkable(from) {
        from
    } else {
        grid.nearest_walkable(from)
    };
    let start = cell_of(start_pos)?;
    let goal = cell_of(target)?;
    let cells = astar(grid, start, goal)?;

    // Cell centres after the start cell, then the exact target.
    let mut pts: Vec<Vec2> = cells[1..]
        .iter()
        .map(|&c| cell_center(c % GRID_W, c / GRID_W))
        .collect();
    pts.pop();
    pts.push(target);

    // String pulling: extend each segment as far as line of sight allows.
    let mut out = Vec::new();
    let mut anchor = from;
    let mut last_ok: Option<usize> = None;
    let mut k = 0;
    while k < pts.len() {
        if grid.line_of_sight(anchor, pts[k]) {
            last_ok = Some(k);
            k += 1;
        } else if let Some(j) = last_ok.take() {
            out.push(pts[j]);
            anchor = pts[j];
        } else {
            // No sight even to the next node (e.g. `from` is inside a wall).
            out.push(pts[k]);
            anchor = pts[k];
            k += 1;
        }
    }
    if let Some(j) = last_ok {
        out.push(pts[j]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn straight_path_when_open() {
        let g = NavGrid::new_open();
        let to = Vec2::new(3000.0, 3000.0);
        assert_eq!(find_path(&g, Vec2::new(500.0, 500.0), to), Some(vec![to]));
    }
    #[test]
    fn path_goes_around_wall() {
        let g = walled();
        let (a, b) = (Vec2::new(4000.0, 500.0), Vec2::new(6000.0, 500.0));
        let p = find_path(&g, a, b).unwrap();
        assert_eq!(*p.last().unwrap(), b);
        let mut prev = a;
        let mut len = 0.0;
        for w in &p {
            assert!(g.line_of_sight(prev, *w));
            len += prev.distance(*w);
            prev = *w;
        }
        assert!(len > 20000.0);
    }
    #[test]
    fn path_none_when_target_enclosed() {
        let mut g = NavGrid::new_open();
        for r in [
            rect(2000.0, 2000.0, 3000.0, 2100.0),
            rect(2000.0, 2900.0, 3000.0, 3000.0),
            rect(2000.0, 2000.0, 2100.0, 3000.0),
            rect(2900.0, 2000.0, 3000.0, 3000.0),
        ] {
            g.add_wall_polygon(&r);
        }
        assert_eq!(
            find_path(&g, Vec2::new(500.0, 500.0), Vec2::new(2500.0, 2500.0)),
            None
        );
    }
    #[test]
    fn target_inside_wall_ends_at_nearest_walkable() {
        let g = walled();
        let p = find_path(&g, Vec2::new(4000.0, 500.0), Vec2::new(5050.0, 500.0)).unwrap();
        let last = *p.last().unwrap();
        assert!(g.is_walkable(last));
        assert!(last.distance(Vec2::new(5050.0, 500.0)) < 100.0);
    }
    /// From inside a wall the path leaves by the wall's near face, and from off the
    /// map it starts at the walkable point nearest; to a point off the map it ends at
    /// the walkable point nearest that. Every waypoint is walkable and each leg after
    /// the first is a clear line.
    #[test]
    fn paths_from_a_wall_or_off_the_map_and_to_off_the_map() {
        let g = walled();
        let check = |from: Vec2, to: Vec2| {
            let p = find_path(&g, from, to).expect("a route");
            assert!(p.iter().all(|&w| g.is_walkable(w)), "{from:?}: {p:?}");
            assert!(p.windows(2).all(|w| g.line_of_sight(w[0], w[1])), "{p:?}");
            assert_eq!(p.last(), Some(&g.nearest_walkable(to)), "{from:?}: {p:?}");
            p
        };
        let west = Vec2::new(4000.0, 500.0);
        // Inside the wall, 10 from its west face: out to the west, not round its end.
        let in_wall = Vec2::new(5010.0, 500.0);
        assert!(!g.is_walkable(in_wall));
        let p = check(in_wall, west);
        assert!(p.iter().all(|w| w.x < 5000.0 && w.y < 1000.0), "{p:?}");
        // Off the map's west edge, and on to a point off its east edge, beyond the
        // wall: round the wall's north end.
        let (off_west, off_east) = (Vec2::new(-300.0, 500.0), Vec2::new(20000.0, 500.0));
        for off in [off_west, off_east] {
            assert!(!g.is_walkable(off));
        }
        let p = check(off_west, west);
        assert!(p.iter().all(|w| w.x < 5000.0 && w.y < 1000.0), "{p:?}");
        let p = check(off_west, off_east);
        assert!(p.iter().any(|w| w.y > 11000.0), "{p:?}");
        assert!(g.nearest_walkable(off_east).x > 11900.0);
    }

    /// Wall-clock benchmark, kept out of CI. Run locally with `cargo test --release -p moba-core -- --ignored bench_ --test-threads 1 --nocapture`.
    #[test]
    #[ignore]
    fn bench_astar_cross_map_detour() {
        let mut g = NavGrid::new_open();
        g.add_wall_polygon(&rect(5000.0, 0.0, 5100.0, 11000.0));
        let mut small = NavGrid::new_open();
        small.add_wall_polygon(&rect(1000.0, 400.0, 1100.0, 700.0));
        let time = |grid: &NavGrid, a: Vec2, b: Vec2| {
            let iters = 200;
            let start = std::time::Instant::now();
            for _ in 0..iters {
                assert!(find_path(grid, a, b).is_some());
            }
            start.elapsed().as_secs_f64() * 1e6 / iters as f64
        };
        let short = time(&small, Vec2::new(700.0, 550.0), Vec2::new(1400.0, 550.0));
        let cross = time(&g, Vec2::new(4000.0, 500.0), Vec2::new(6000.0, 500.0));
        println!("short detour: {short:.1} us, cross-map detour: {cross:.1} us");
        assert!(cross < 3000.0, "cross-map detour took {cross} us");
    }
    #[test]
    fn path_is_deterministic() {
        let g = walled();
        let (a, b) = (Vec2::new(4000.0, 500.0), Vec2::new(6000.0, 500.0));
        assert_eq!(find_path(&g, a, b), find_path(&g, a, b));
    }
}
