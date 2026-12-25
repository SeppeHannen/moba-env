//! The standard map (rendered in `docs/map.png`).
//!
//! Top lane runs up the left edge and along the top, mid along the main diagonal,
//! bot along the bottom and up the right edge. The river follows the anti-diagonal
//! with the Titan pit (three openings) above mid and the Ember pit (two openings)
//! below. Each jungle quadrant has three chokepoint entrances: from its side lane,
//! from mid, and from the river (beside the Titan pit for Blue's west quadrant, at
//! the bot river mouth for Blue's south quadrant).
//!
//! Everything is authored once for Blue (the `x + y < 12000` half) and reflected
//! with `mirror` for Red. Shared pieces straddle the anti-diagonal and are their
//! own mirror image.
//!
//! Polygon vertices sit on the 50-unit cell lattice, and every edge's direction in
//! cells, reduced, has one odd and one even component. Such an edge never passes
//! exactly through a cell centre, so rasterizing a polygon and its mirror gives
//! exactly mirrored cells.

use super::{
    BushSpec, CampId, CampKind, CampSpec, Landmark, MapData, NavGrid, StructureKind, StructureSpec,
    TowerTier, mirror,
};
use crate::math::Vec2;
use crate::types::{Lane, Team};

type Pt = (i32, i32);

const FOUNTAIN: Pt = (600, 600);
const FOUNTAIN_RADIUS: f32 = 600.0;
const TITAN_PIT: Pt = (4200, 7800);
const EMBER_PIT: Pt = (7800, 4200);

/// Blue's half of each lane (top, mid, bot), from its base toward the anti-diagonal.
const LANE_HALVES: [&[Pt]; 3] = [
    &[(1100, 2000), (800, 2600), (800, 10200)],
    &[(2000, 2000)],
    &[(2000, 1100), (2600, 800), (10200, 800)],
];

/// Core position shared by the final lane waypoint and the structure itself.
const BLUE_CORE: Pt = (1500, 1500);

/// Blue's structures; Red gets each one at the mirrored spot.
#[rustfmt::skip]
const BLUE_STRUCTURES: [(StructureKind, Pt); 15] = {
    use Lane::*;
    use StructureKind::*;
    use TowerTier::*;
    [
        (Tower { lane: Top, tier: Outer }, (800, 8100)),
        (Tower { lane: Top, tier: Inner }, (800, 5700)),
        (Tower { lane: Top, tier: Base }, (800, 3300)),
        (Barracks { lane: Top }, (800, 2600)),
        (Tower { lane: Mid, tier: Outer }, (4700, 4700)),
        (Tower { lane: Mid, tier: Inner }, (3800, 3800)),
        (Tower { lane: Mid, tier: Base }, (2900, 2900)),
        (Barracks { lane: Mid }, (2300, 2300)),
        (Tower { lane: Bot, tier: Outer }, (8100, 800)),
        (Tower { lane: Bot, tier: Inner }, (5700, 800)),
        (Tower { lane: Bot, tier: Base }, (3300, 800)),
        (Barracks { lane: Bot }, (2600, 800)),
        (CoreTower { index: 1 }, (2000, 1650)),
        (CoreTower { index: 2 }, (1650, 2000)),
        (Core, BLUE_CORE),
    ]
};

/// Blue's camps: Haste, Bats, Golem in the west quadrant; Fury, Boars, Lizards in the south.
const BLUE_CAMPS: [(CampKind, Pt); 6] = [
    (CampKind::Haste, (2600, 4800)),
    (CampKind::Fury, (4800, 2600)),
    (CampKind::Bats, (3600, 5550)),
    (CampKind::Golem, (2300, 7450)),
    (CampKind::Boars, (5550, 3600)),
    (CampKind::Lizards, (7450, 2300)),
];

fn monster_offsets(kind: CampKind) -> &'static [Pt] {
    match kind {
        CampKind::Bats => &[(-130, -130), (130, -130), (-130, 130), (130, 130)],
        CampKind::Boars => &[(0, 150), (-130, -80), (130, -80)],
        CampKind::Lizards => &[(-120, 0), (120, 0)],
        CampKind::Haste | CampKind::Fury | CampKind::Golem => &[(0, 0)],
    }
}

/// Named regions; Red's are listed explicitly because their names are not simple swaps.
/// Each lane is named at its middle (the side-lane bends, and the map center for mid)
/// and on each team's half, between that team's outer tower and the middle.
const REGION_LANDMARKS: [(&str, Pt); 19] = [
    ("map center", (6000, 6000)),
    ("top lane", (1300, 10700)),
    ("bot lane", (10700, 1300)),
    ("blue top lane", (800, 9400)),
    ("red top lane", (2600, 11200)),
    ("blue mid lane", (5350, 5350)),
    ("red mid lane", (6650, 6650)),
    ("blue bot lane", (9400, 800)),
    ("red bot lane", (11200, 2600)),
    ("blue base", (1200, 1200)),
    ("red base", (10800, 10800)),
    ("top river", (2600, 9400)),
    ("bot river", (9400, 2600)),
    ("blue west jungle", (2700, 6500)),
    ("blue south jungle", (6600, 2450)),
    ("red north jungle", (5500, 9300)),
    ("red east jungle", (9550, 5400)),
    ("titan pit", TITAN_PIT),
    ("ember pit", EMBER_PIT),
];

/// Blue walls; Red gets the mirror of each.
#[rustfmt::skip]
const BLUE_WALLS: &[&[Pt]] = &[
    // West quadrant: top lane wall from the base to the lane entrance.
    &[(1500, 2500), (1500, 6300), (2000, 6300), (1950, 5600), (2050, 4750), (2250, 4250), (2700, 4050), (2700, 3500), (2100, 2800)],
    // West quadrant: mid lane wall from the base to the mid entrance.
    &[(2100, 2800), (3550, 4300), (3300, 4600), (2700, 4050), (2100, 3300)],
    // West quadrant: mid lane wall from the mid entrance to the river.
    &[(4000, 4700), (5100, 5900), (4600, 6350), (4250, 5950), (3800, 5050)],
    // West quadrant: river bank from the river entrance to the mid wall.
    &[(3450, 6700), (3850, 6500), (4500, 6500), (4600, 6350), (4250, 5950), (3700, 6150), (3200, 6400)],
    // West quadrant: top lane wall and river bank around the Golem alcove.
    &[(1500, 6800), (2000, 6800), (1850, 7400), (1900, 8000), (2350, 8200), (2650, 7750), (2850, 6800), (3150, 7050), (2950, 7500), (2900, 7800), (2950, 8100), (1500, 9500)],
    // West quadrant: central block.
    &[(2450, 5350), (2750, 5300), (3150, 5350), (3200, 5750), (3100, 6000), (2850, 6200), (2450, 6250)],
    // South quadrant: bot lane wall from the base to the lane entrance.
    &[(2500, 1500), (5900, 1500), (5900, 2000), (5400, 1950), (4750, 2050), (4250, 2250), (4050, 2700), (3500, 2700), (2800, 2100)],
    // South quadrant: mid lane wall from the base to the mid entrance.
    &[(2800, 2100), (4300, 3550), (4600, 3300), (4050, 2700), (3300, 2100)],
    // South quadrant: mid lane wall from the mid entrance to the river.
    &[(4700, 4000), (5900, 5100), (6350, 4600), (5950, 4250), (5050, 3800)],
    // South quadrant: river bank around the Ember pit, from the mid wall to the river entrance.
    &[(6350, 4600), (6500, 4500), (6500, 3850), (6650, 3550), (6900, 3250), (7150, 3050), (7450, 2900), (7800, 2900), (8100, 2950), (8600, 2400), (8200, 2550), (7750, 2650), (6800, 2850), (6400, 3200), (6150, 3700), (5950, 4250)],
    // South quadrant: bot lane wall and river bank below the Lizards alcove.
    &[(6400, 1500), (6400, 2000), (7300, 1850), (8250, 2050), (9050, 1950), (9500, 1550)],
    // South quadrant: central block.
    &[(5350, 2450), (5300, 2750), (5350, 3150), (5750, 3200), (6000, 3100), (6200, 2850), (6250, 2450)],
    // Map edge outside the side lanes, up to the lane bends.
    &[(0, 2900), (250, 3100), (250, 10600), (600, 11400), (0, 10850)],
    &[(2900, 0), (3100, 250), (10600, 250), (11400, 600), (10850, 0)],
    // Titan pit: wall between the Blue and centre openings.
    &[(3800, 7050), (4000, 7000), (4200, 6950), (4400, 7000), (4600, 7050), (4500, 7300), (4350, 7200), (4200, 7200), (4050, 7200), (3900, 7300)],
];

/// Walls straddling the anti-diagonal; each is its own mirror image.
#[rustfmt::skip]
const SHARED_WALLS: &[&[Pt]] = &[
    // Map corners outside the side-lane bends.
    &[(0, 10850), (600, 11400), (1150, 12000), (0, 12000)],
    &[(10850, 0), (12000, 0), (12000, 1150), (11400, 600)],
    // Titan pit: closed side facing the top lane.
    &[(3600, 8400), (3450, 8200), (3400, 8000), (3350, 7800), (3350, 7600), (3450, 7400), (3700, 7500), (3600, 7650), (3600, 7800), (3600, 8000), (3650, 8100), (3800, 8200), (3900, 8350), (4000, 8400), (4200, 8400), (4350, 8400), (4500, 8300), (4600, 8550), (4400, 8650), (4200, 8650), (4000, 8600), (3800, 8550)],
    // Ember pit: closed sides facing the map centre and the bot lane.
    &[(7200, 4800), (7050, 4600), (7000, 4400), (6950, 4200), (6950, 4000), (7050, 3800), (7300, 3900), (7200, 4050), (7200, 4200), (7200, 4400), (7250, 4500), (7400, 4600), (7500, 4750), (7600, 4800), (7800, 4800), (7950, 4800), (8100, 4700), (8200, 4950), (8000, 5050), (7800, 5050), (7600, 5000), (7400, 4950)],
    &[(8400, 3600), (8550, 3800), (8600, 4000), (8650, 4200), (8650, 4400), (8550, 4600), (8300, 4500), (8400, 4350), (8400, 4200), (8400, 4000), (8350, 3900), (8200, 3800), (8100, 3650), (8000, 3600), (7800, 3600), (7650, 3600), (7500, 3700), (7400, 3450), (7600, 3350), (7800, 3350), (8000, 3400), (8200, 3450)],
];

/// Blue bushes; Red gets the mirror of each.
#[rustfmt::skip]
const BLUE_BUSHES: &[&[Pt]] = &[
    // Beside the side lanes near the outer towers.
    &[(1150, 7350), (1500, 7350), (1500, 8050), (1100, 7950)],
    &[(7350, 1150), (7350, 1500), (8050, 1500), (7950, 1100)],
    // River entrances on each side of mid.
    &[(5150, 5950), (4800, 6250), (4900, 6400), (5250, 6100)],
    &[(5950, 5150), (6250, 4800), (6400, 4900), (6100, 5250)],
    // Jungle chokes: lane entrances.
    &[(2000, 6400), (2200, 6350), (2400, 6450), (2400, 6650), (2200, 6750), (2000, 6700)],
    &[(6000, 2000), (5950, 2200), (6050, 2400), (6250, 2400), (6350, 2200), (6300, 2000)],
    // Jungle chokes: river entrances.
    &[(2900, 6850), (3100, 6550), (3250, 6650), (3050, 6950)],
    &[(8150, 2150), (8450, 2100), (8550, 2300), (8250, 2450), (8100, 2250)],
    // River channels beside the epic pits.
    &[(3050, 7650), (3250, 7700), (3250, 8100), (3050, 8050)],
    &[(6650, 3900), (6850, 3900), (6850, 4300), (6650, 4250)],
];

/// Bushes straddling the anti-diagonal; each is its own mirror image.
#[rustfmt::skip]
const SHARED_BUSHES: &[&[Pt]] = &[
    // River mouths at the side-lane bends.
    &[(1500, 10500), (1650, 10200), (1950, 9950), (2150, 9850), (2050, 10050), (1800, 10350)],
    &[(10500, 1500), (10200, 1650), (9950, 1950), (9850, 2150), (10050, 2050), (10350, 1800)],
];

fn v(p: Pt) -> Vec2 {
    Vec2::new(p.0 as f32, p.1 as f32)
}

fn poly(pts: &[Pt]) -> Vec<Vec2> {
    pts.iter().map(|&p| v(p)).collect()
}

fn mirror_poly(poly: &[Vec2]) -> Vec<Vec2> {
    poly.iter().map(|&p| mirror(p)).collect()
}

/// `p` as placed for `team`: Blue's own spot, or its mirror for Red.
fn place(team: Team, p: Pt) -> Vec2 {
    match team {
        Team::Blue => v(p),
        Team::Red => mirror(v(p)),
    }
}

/// Blue pieces, then their mirrors in the same order, then the shared pieces.
fn polygons(blue: &[&[Pt]], shared: &[&[Pt]]) -> Vec<Vec<Vec2>> {
    let blue: Vec<Vec<Vec2>> = blue.iter().map(|b| poly(b)).collect();
    let red: Vec<Vec<Vec2>> = blue.iter().map(|b| mirror_poly(b)).collect();
    let shared = shared.iter().map(|s| poly(s));
    blue.into_iter().chain(red).chain(shared).collect()
}

fn team_name(team: Team) -> &'static str {
    match team {
        Team::Blue => "blue",
        Team::Red => "red",
    }
}

fn lane_name(lane: Lane) -> &'static str {
    match lane {
        Lane::Top => "top",
        Lane::Mid => "mid",
        Lane::Bot => "bot",
    }
}

fn structure_name(s: &StructureSpec) -> String {
    let team = team_name(s.team);
    match s.kind {
        StructureKind::Tower { lane, tier } => {
            let tier = match tier {
                TowerTier::Outer => "outer",
                TowerTier::Inner => "inner",
                TowerTier::Base => "base",
            };
            format!("{team} {} {tier} tower", lane_name(lane))
        }
        StructureKind::CoreTower { index } => format!("{team} core tower {index}"),
        StructureKind::Barracks { lane } => format!("{team} {} barracks", lane_name(lane)),
        StructureKind::Core => format!("{team} core"),
    }
}

/// Camp `c`'s name, which is also its landmark's: `"blue haste camp"`.
pub fn camp_name(c: &CampSpec) -> String {
    let kind = match c.kind {
        CampKind::Haste => "haste",
        CampKind::Fury => "fury",
        CampKind::Bats => "bats",
        CampKind::Golem => "golem",
        CampKind::Boars => "boars",
        CampKind::Lizards => "lizards",
    };
    format!("{} {kind} camp", team_name(c.side))
}

pub(super) fn build() -> MapData {
    let walls = polygons(BLUE_WALLS, SHARED_WALLS);
    let bushes: Vec<BushSpec> = polygons(BLUE_BUSHES, SHARED_BUSHES)
        .into_iter()
        .enumerate()
        .map(|(i, polygon)| BushSpec {
            id: i as u16,
            polygon,
        })
        .collect();
    let mut grid = NavGrid::new_open();
    for w in &walls {
        grid.add_wall_polygon(w);
    }
    for b in &bushes {
        grid.add_bush_polygon(b.id, &b.polygon);
    }

    // A lane is its Blue half followed by the mirror of that half, walked back.
    let blue_lane = |half: &[Pt]| -> Vec<Vec2> {
        let half = poly(half);
        let back = half.iter().rev().map(|&p| mirror(p));
        // Enemy wave spawns can be beyond acquisition range of the exposed core.
        half.iter()
            .copied()
            .chain(back)
            .chain([place(Team::Red, BLUE_CORE)])
            .collect()
    };
    let blue_lanes = LANE_HALVES.map(blue_lane);
    let red_lanes = blue_lanes.clone().map(|l| mirror_poly(&l));

    let mut structures = Vec::new();
    for team in Team::ALL {
        for (kind, p) in BLUE_STRUCTURES {
            let pos = place(team, p);
            structures.push(StructureSpec { team, kind, pos });
        }
    }

    let mut camps = Vec::new();
    for team in Team::ALL {
        for (kind, p) in BLUE_CAMPS {
            let monster_offsets = monster_offsets(kind)
                .iter()
                .map(|&(dx, dy)| match team {
                    Team::Blue => v((dx, dy)),
                    // Offsets are vectors: the mirror without its translation.
                    Team::Red => v((-dy, -dx)),
                })
                .collect();
            camps.push(CampSpec {
                id: CampId(camps.len() as u8),
                side: team,
                kind,
                pos: place(team, p),
                monster_offsets,
            });
        }
    }

    let fountains = Team::ALL.map(|team| place(team, FOUNTAIN));
    let mut landmarks = vec![
        Landmark {
            name: "blue fountain".into(),
            pos: fountains[0],
        },
        Landmark {
            name: "red fountain".into(),
            pos: fountains[1],
        },
    ];
    landmarks.extend(structures.iter().map(|s| Landmark {
        name: structure_name(s),
        pos: s.pos,
    }));
    landmarks.extend(camps.iter().map(|c| Landmark {
        name: camp_name(c),
        pos: c.pos,
    }));
    landmarks.extend(REGION_LANDMARKS.iter().map(|&(name, p)| Landmark {
        name: name.into(),
        pos: v(p),
    }));

    MapData {
        grid,
        walls,
        bushes,
        lanes: [blue_lanes, red_lanes],
        fountains,
        fountain_radius: FOUNTAIN_RADIUS,
        structures,
        camps,
        // Indexed by `Objective`: Ember, then Titan.
        pits: [v(EMBER_PIT), v(TITAN_PIT)],
        landmarks,
    }
}

#[cfg(test)]
mod tests {
    use super::super::grid::cell_of;
    use super::super::*;
    use crate::math::Vec2;
    use crate::rng::Rng;
    use crate::types::{Lane, Team};

    fn m() -> std::sync::Arc<MapData> {
        MapData::standard()
    }
    #[test]
    fn grid_is_mirror_symmetric() {
        let m = m();
        for i in 0..GRID_W {
            for j in 0..GRID_W {
                let p = Vec2::new((i as f32 + 0.5) * CELL, (j as f32 + 0.5) * CELL);
                assert_eq!(
                    m.grid.is_walkable(p),
                    m.grid.is_walkable(mirror(p)),
                    "{p:?}"
                );
                assert_eq!(
                    m.grid.bush_at(p).is_some(),
                    m.grid.bush_at(mirror(p)).is_some(),
                    "{p:?}"
                );
            }
        }
    }
    /// Authored points sit on cell corners. Paths from Blue's fountain to every
    /// authored point of Blue's, and between Blue's camps, must be the mirror images
    /// of Red's: a cell convention that did not commute with `mirror` gave Red the
    /// shorter path for many of them, up to 36 units per camp-to-camp walk.
    #[test]
    fn paths_between_authored_points_are_mirrored() {
        let m = m();
        let camps: Vec<Vec2> = m
            .camps
            .iter()
            .filter(|c| c.side == Team::Blue)
            .map(|c| c.pos)
            .collect();
        let mut pairs: Vec<(Vec2, Vec2)> = Vec::new();
        let mut targets = camps.clone();
        targets.extend(
            m.structures
                .iter()
                .filter(|s| s.team == Team::Blue)
                .map(|s| s.pos),
        );
        targets.extend(m.lanes[Team::Blue.index()].iter().flatten());
        targets.extend(m.pits);
        pairs.extend(targets.iter().map(|&t| (m.fountains[0], t)));
        for &a in &camps {
            pairs.extend(camps.iter().filter(|&&b| b != a).map(|&b| (a, b)));
        }
        for (a, b) in pairs {
            let blue = find_path(&m.grid, a, b).map(|p| p.into_iter().map(mirror).collect());
            assert_eq!(
                blue,
                find_path(&m.grid, mirror(a), mirror(b)),
                "{a:?} to {b:?}"
            );
        }
    }

    #[test]
    fn structures_are_mirrored() {
        let m = m();
        assert_eq!(m.structures.len(), 30);
        for s in m.structures.iter().filter(|s| s.team == Team::Blue) {
            assert!(m.structures.iter().any(|r| r.team == Team::Red
                && r.kind == s.kind
                && r.pos.distance(mirror(s.pos)) < 1.0));
        }
    }
    #[test]
    fn pits_on_anti_diagonal() {
        let m = m();
        for p in m.pits {
            assert!((p.x + p.y - 12000.0).abs() < 1.0);
        }
    }
    #[test]
    fn twelve_camps_with_monster_counts() {
        let m = m();
        assert_eq!(m.camps.len(), 12);
        let count = |k| {
            m.camps
                .iter()
                .find(|c| c.kind == k)
                .unwrap()
                .monster_offsets
                .len()
        };
        assert_eq!(
            (
                count(CampKind::Bats),
                count(CampKind::Boars),
                count(CampKind::Lizards),
                count(CampKind::Golem)
            ),
            (4, 3, 2, 1)
        );
    }
    /// Walkable arcs of the circle of `radius` around `p`, sampled every half degree.
    fn openings(m: &MapData, p: Vec2, radius: f32) -> usize {
        let n = 720;
        let open: Vec<bool> = (0..n)
            .map(|k| {
                let a = k as f32 / n as f32 * std::f32::consts::TAU;
                m.grid.is_walkable(p + Vec2::new(a.cos(), a.sin()) * radius)
            })
            .collect();
        (0..n)
            .filter(|&k| open[k] && !open[(k + n - 1) % n])
            .count()
    }

    /// The Ember pit opens two ways (toward each team's side of the river) and the
    /// Titan pit three (each side and the map centre): circles through their walls
    /// cross that many gaps.
    #[test]
    fn ember_pit_has_two_openings_and_titan_pit_three() {
        let m = m();
        for radius in [650.0, 700.0, 750.0, 800.0] {
            assert_eq!(openings(&m, m.pit(Objective::Ember), radius), 2, "{radius}");
            assert_eq!(openings(&m, m.pit(Objective::Titan), radius), 3, "{radius}");
        }
    }

    /// Every monster spawns on walkable ground: each camp monster at its offset from
    /// the camp, and the epic monsters at their pits.
    #[test]
    fn monster_spawn_spots_are_walkable() {
        let m = m();
        for c in &m.camps {
            for &o in &c.monster_offsets {
                assert!(m.grid.is_walkable(c.pos + o), "{:?} {o:?}", c.kind);
            }
        }
        for p in m.pits {
            assert!(m.grid.is_walkable(p), "{p:?}");
        }
    }

    /// How far along `lane`, from its start, the point of it nearest `p` lies.
    fn along(lane: &[Vec2], p: Vec2) -> f32 {
        let (mut walked, mut best) = (0.0, (f32::MAX, 0.0));
        for w in lane.windows(2) {
            let ab = w[1] - w[0];
            let t = ((p - w[0]).dot(ab) / ab.length_sq()).clamp(0.0, 1.0);
            let d = p.distance(w[0] + ab * t);
            if d < best.0 {
                best = (d, walked + ab.length() * t);
            }
            walked += ab.length();
        }
        best.1
    }

    /// Walking each lane out from its team's base, the barracks comes first, then
    /// the base, inner, and outer towers.
    #[test]
    fn lane_structures_lie_in_order_out_from_the_base() {
        let m = m();
        for team in Team::ALL {
            for lane in Lane::ALL {
                let path = &m.lanes[team.index()][lane.index()];
                let at = |kind: StructureKind| {
                    let s = m
                        .structures
                        .iter()
                        .find(|s| s.team == team && s.kind == kind);
                    along(path, s.expect("every lane structure exists").pos)
                };
                let tower = |tier| at(StructureKind::Tower { lane, tier });
                let order = [
                    at(StructureKind::Barracks { lane }),
                    tower(TowerTier::Base),
                    tower(TowerTier::Inner),
                    tower(TowerTier::Outer),
                ];
                assert!(
                    order.windows(2).all(|w| w[0] < w[1]),
                    "{team:?} {lane:?}: {order:?}"
                );
            }
        }
    }

    #[test]
    fn everything_reachable_from_blue_fountain() {
        let m = m();
        let from = m.fountains[0];
        let mut targets: Vec<Vec2> = m.structures.iter().map(|s| s.pos).collect();
        targets.extend(m.camps.iter().map(|c| c.pos));
        targets.extend(m.pits);
        targets.push(m.fountains[1]);
        for t in targets {
            assert!(find_path(&m.grid, from, t).is_some(), "{t:?}");
        }
    }
    #[test]
    fn lane_waypoints_walkable_and_connected() {
        let m = m();
        for team in 0..2 {
            for lane in 0..3 {
                let w = &m.lanes[team][lane];
                for p in w {
                    assert!(m.grid.is_walkable(*p));
                }
                for pair in w.windows(2) {
                    assert!(m.grid.line_of_sight(pair[0], pair[1]));
                }
            }
        }
    }
    #[test]
    fn lane_towers_sit_on_their_lane() {
        let m = m();
        for s in &m.structures {
            if let StructureKind::Tower { lane, .. } = s.kind {
                let w = &m.lanes[s.team.index()][lane.index()];
                let d = w
                    .windows(2)
                    .map(|p| s.pos.distance_to_segment(p[0], p[1]))
                    .fold(f32::MAX, f32::min);
                assert!(d < 400.0, "{s:?}");
            }
        }
    }
    #[test]
    fn bushes_per_side() {
        let m = m();
        let blue = m
            .bushes
            .iter()
            .filter(|b| b.polygon[0].x + b.polygon[0].y < 12000.0)
            .count();
        assert!(blue >= 8);
    }
    #[test]
    fn fountain_to_fountain_mid_length() {
        let m = m();
        let p = find_path(&m.grid, m.fountains[0], m.fountains[1]).unwrap();
        let mut prev = m.fountains[0];
        let len: f32 = p
            .iter()
            .map(|w| {
                let d = prev.distance(*w);
                prev = *w;
                d
            })
            .sum();
        assert!((15000.0..19000.0).contains(&len), "{len}");
    }
    #[test]
    fn required_landmarks_exist() {
        let m = m();
        for n in [
            "blue fountain",
            "red fountain",
            "blue top outer tower",
            "red bot base tower",
            "blue core tower 1",
            "red mid barracks",
            "blue haste camp",
            "red fury camp",
            "titan pit",
            "ember pit",
            "blue west jungle",
            "red east jungle",
            "top river",
            "map center",
            "blue base",
            "red base",
            "blue top lane",
            "red mid lane",
            "red bot lane",
        ] {
            assert!(m.landmark(n).is_some(), "{n}");
        }
        assert_eq!(
            m.nearest_landmark(m.fountains[0]).unwrap().name,
            "blue fountain"
        );
    }
    #[test]
    fn every_landmark_is_nearest_at_its_own_point() {
        let m = m();
        for l in &m.landmarks {
            assert_eq!(m.nearest_landmark(l.pos), Some(l), "{}", l.name);
        }
    }
    /// The name a landmark has on the other team's side of the map.
    fn mirror_name(name: &str) -> String {
        let words = name.split(' ').map(|w| match w {
            "blue" => "red",
            "red" => "blue",
            // Blue's jungle quadrants are west and south, Red's north and east.
            "west" => "north",
            "north" => "west",
            "south" => "east",
            "east" => "south",
            other => other,
        });
        words.collect::<Vec<_>>().join(" ")
    }
    #[test]
    fn landmarks_are_mirror_symmetric() {
        let m = m();
        for l in &m.landmarks {
            let name = mirror_name(&l.name);
            let twin = m.landmark(&name).unwrap_or_else(|| panic!("{name}"));
            assert!(twin.pos.distance(mirror(l.pos)) < 0.5, "{}", l.name);
        }
    }
    #[test]
    fn lanes_are_named_along_their_length() {
        let m = m();
        for (lane, word) in Lane::ALL.into_iter().zip(["top", "mid", "bot"]) {
            let w = &m.lanes[Team::Blue.index()][lane.index()];
            for pair in w.windows(2) {
                let steps = (pair[0].distance(pair[1]) / 50.0).ceil() as usize;
                for i in 0..=steps {
                    let p = pair[0] + (pair[1] - pair[0]) * (i as f32 / steps as f32);
                    let name = &m.nearest_landmark(p).unwrap().name;
                    // Each lane starts beside a core tower and ends at the enemy core, and mid lane
                    // crosses the river at the map center.
                    let named = name.split(' ').any(|n| n == word)
                        || name.contains("core tower")
                        || name.ends_with(" core")
                        || (lane == Lane::Mid && name == "map center");
                    assert!(named, "{word} lane at {p:?} is nearest to {name}");
                }
            }
        }
    }
    #[test]
    fn landmarks_are_unique_lowercase_and_walkable() {
        let m = m();
        for (i, l) in m.landmarks.iter().enumerate() {
            assert_eq!(l.name, l.name.to_lowercase());
            assert!(
                m.landmarks[..i].iter().all(|o| o.name != l.name),
                "{}",
                l.name
            );
            assert!(m.grid.is_walkable(l.pos), "{}", l.name);
        }
    }
    #[test]
    fn walkable_region_is_connected() {
        let m = m();
        let mut seen = vec![false; GRID_W * GRID_W];
        let start = cell_of(m.fountains[0]).expect("the fountain is on the map");
        let mut stack = vec![start];
        seen[start.1 * GRID_W + start.0] = true;
        let mut reached = 0;
        while let Some((x, y)) = stack.pop() {
            reached += 1;
            // Same moves as A*: 8 neighbours, no corner cutting.
            for (dx, dy) in [
                (-1, -1),
                (0, -1),
                (1, -1),
                (-1, 0),
                (1, 0),
                (-1, 1),
                (0, 1),
                (1, 1),
            ] {
                let open = |cx: i32, cy: i32| {
                    let c = Vec2::new((cx as f32 + 0.5) * CELL, (cy as f32 + 0.5) * CELL);
                    m.grid.is_walkable(c)
                };
                let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                if !open(nx, ny) || !open(nx, y as i32) || !open(x as i32, ny) {
                    continue;
                }
                let i = ny as usize * GRID_W + nx as usize;
                if !seen[i] {
                    seen[i] = true;
                    stack.push((nx as usize, ny as usize));
                }
            }
        }
        let mut walkable = 0;
        for j in 0..GRID_W {
            for i in 0..GRID_W {
                let c = Vec2::new((i as f32 + 0.5) * CELL, (j as f32 + 0.5) * CELL);
                if m.grid.is_walkable(c) {
                    walkable += 1;
                    assert!(seen[j * GRID_W + i], "unreachable walkable cell at {c:?}");
                }
            }
        }
        assert_eq!(reached, walkable);
    }
    /// Wall-clock benchmark, kept out of CI. Run locally with `cargo test --release -p moba-core -- --ignored bench_ --test-threads 1 --nocapture`.
    #[test]
    #[ignore]
    fn bench_standard_map_path_costs() {
        let m = m();
        let time = |a: Vec2, b: Vec2| {
            let iters = 50;
            let start = std::time::Instant::now();
            for _ in 0..iters {
                assert!(find_path(&m.grid, a, b).is_some());
            }
            start.elapsed().as_secs_f64() * 1e6 / iters as f64
        };
        let report = |label: &str, us: &[f64]| {
            let mean = us.iter().sum::<f64>() / us.len() as f64;
            let max = us.iter().cloned().fold(0.0, f64::max);
            println!(
                "{label}: {} calls, mean {mean:.1} us, max {max:.1} us",
                us.len()
            );
            mean
        };
        let [blue, red] = m.fountains;
        report("fountain to fountain", &[time(blue, red), time(red, blue)]);
        let pits: Vec<f64> = m
            .pits
            .iter()
            .flat_map(|&p| [time(blue, p), time(red, p)])
            .collect();
        report("fountain to pit", &pits);
        let mut rng = Rng::new(3);
        let mut random_point = || loop {
            let p = Vec2::new(rng.next_f32() * MAP_SIZE, rng.next_f32() * MAP_SIZE);
            if m.grid.is_walkable(p) {
                return p;
            }
        };
        let pairs: Vec<f64> = (0..200)
            .map(|_| {
                let (a, b) = (random_point(), random_point());
                time(a, b)
            })
            .collect();
        let mean = report("random walkable pairs", &pairs);
        assert!(mean < 500.0, "random pairs mean {mean} us");
    }
}
