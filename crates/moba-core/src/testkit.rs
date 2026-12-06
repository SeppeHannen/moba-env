//! Helpers for unit tests.

use crate::game::{Game, GameConfig};
use crate::map::{CELL, MAP_SIZE, MapData};
use crate::math::Vec2;
use crate::orders::{Action, CastTarget, Command, Reject, WardKind};
use crate::stats::Stats;
use crate::types::{DT, Lane, Seat, Slot, Team, Tick, UnitId, secs};
use crate::unit::{MinionKind, MinionState, MonsterKind, MonsterState, UnitKind};

/// Radius of walkable, bush-free ground around every `open_point`.
const OPEN_RADIUS: f32 = 450.0;
/// Minimum distance from an `open_point` to any structure, fountain, pit, or camp.
const OPEN_GAP: f32 = 1300.0;
const LATTICE: f32 = 250.0;

/// A standard-map game with no waves, camps, or objectives.
pub fn sandbox() -> Game {
    Game::new(GameConfig::sandbox(0))
}

/// Teleports a champion, drops its current path, and recomputes vision so that
/// what each team sees matches the new positions.
pub fn place(g: &mut Game, seat: Seat, pos: Vec2) {
    let id = g.champion_id(seat);
    let u = g.unit_mut(id).expect("champions are never removed");
    u.pos = pos;
    u.path.clear();
    u.path_goal = None;
    crate::vision::vision_phase(g);
}

/// A stationary minion-kind unit with only HP (no armor, no attack) that never acts.
pub fn spawn_dummy(g: &mut Game, team: Option<Team>, pos: Vec2, hp: f32) -> UnitId {
    spawn_minion(g, team, MinionKind::Melee, pos, hp)
}

/// Like `spawn_dummy`, with a chosen minion kind (which decides its rewards). Like
/// every spawn helper here, it recomputes vision afterwards.
pub fn spawn_minion(
    g: &mut Game,
    team: Option<Team>,
    kind: MinionKind,
    pos: Vec2,
    hp: f32,
) -> UnitId {
    let radius = g.balance().combat.minion_radius;
    let base = Stats {
        max_hp: hp,
        ..Stats::default()
    };
    let id = g.spawn_unit(
        team,
        UnitKind::Minion(MinionState::new(kind, Lane::Mid)),
        pos,
        radius,
        base,
    );
    crate::vision::vision_phase(g);
    id
}

/// A stationary neutral monster with only HP (no attack, no move speed), at home at `pos`.
pub fn spawn_monster(g: &mut Game, pos: Vec2, hp: f32) -> UnitId {
    let radius = g.balance().combat.small_monster_radius;
    let base = Stats {
        max_hp: hp,
        ..Stats::default()
    };
    let monster = UnitKind::Monster(MonsterState::new(MonsterKind::Golem, None, pos));
    let id = g.spawn_unit(None, monster, pos, radius, base);
    crate::vision::vision_phase(g);
    id
}

/// A ward of `seat`'s at `pos`, placed without the checks of `PlaceWard`.
pub fn spawn_ward(g: &mut Game, seat: Seat, kind: WardKind, pos: Vec2) -> UnitId {
    let id = crate::vision::add_ward(g, seat, kind, pos);
    crate::vision::vision_phase(g);
    id
}

/// Sets every ability of `seat`'s champion to rank 1.
pub fn learn_all(g: &mut Game, seat: Seat) {
    let id = g.champion_id(seat);
    g.unit_mut(id).unwrap().champion_mut().unwrap().ranks = [1; 4];
}

/// Issues an ability cast for `seat`.
pub fn issue_cast(g: &mut Game, seat: Seat, slot: Slot, target: CastTarget) -> Result<(), Reject> {
    g.issue(seat, Command::Act(Action::Cast { slot, target }))
}

/// Ticks until `id`'s dash is over; returns the tick it ended on.
pub fn finish_dash(g: &mut Game, id: UnitId) -> Tick {
    for _ in 0..100 {
        g.tick();
        if g.unit(id).unwrap().dash.is_none() {
            return g.tick - 1;
        }
    }
    panic!("the dash never ended");
}

/// Keeps a champion from starting basic attacks, so that `Hold`, which attacks
/// enemies in range, leaves a test's targets alone.
pub fn hold_fire(g: &mut Game, seat: Seat) {
    let id = g.champion_id(seat);
    let u = g.unit_mut(id).expect("champions are never removed");
    u.attack.next_attack_at = Tick::MAX;
}

/// HP a unit regenerates over `ticks` ticks at its current regeneration.
pub fn regen(g: &Game, id: UnitId, ticks: u32) -> f32 {
    g.unit(id).unwrap().stats.hp_regen * DT * ticks as f32
}

/// Asserts two amounts agree to within 0.01.
#[track_caller]
pub fn assert_close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 0.01,
        "{actual} is not close to {expected}"
    );
}

pub fn run_secs(g: &mut Game, s: f32) {
    g.advance(secs(s));
}

/// The `i`-th point, scanning a 250-unit lattice row by row from the bottom-left,
/// that has 450 units of walkable, bush-free ground around it (so straight-line
/// moves and sight lines within that radius are unobstructed) and is at least
/// 1,300 from every structure, fountain, pit, and camp (so towers, the fountain,
/// and monsters cannot interfere).
pub fn open_point(i: usize) -> Vec2 {
    let map = MapData::standard();
    let steps = (MAP_SIZE / LATTICE) as usize;
    (1..steps)
        .flat_map(|y| (1..steps).map(move |x| Vec2::new(x as f32, y as f32) * LATTICE))
        .filter(|&p| is_open(&map, p))
        .nth(i)
        .expect("not enough open points on the standard map")
}

fn is_open(map: &MapData, p: Vec2) -> bool {
    let mut landmarks = map
        .structures
        .iter()
        .map(|s| s.pos)
        .chain(map.fountains)
        .chain(map.pits)
        .chain(map.camps.iter().map(|c| c.pos));
    if landmarks.any(|q| q.distance(p) < OPEN_GAP) {
        return false;
    }
    // Cell centres near the disc, with a margin for cells a sight line touches at corners.
    let reach = OPEN_RADIUS + 2.0 * CELL;
    let r = (reach / CELL).ceil() as i32;
    for dy in -r..r {
        for dx in -r..r {
            let c = p + Vec2::new(dx as f32 + 0.5, dy as f32 + 0.5) * CELL;
            if c.distance(p) <= reach && (!map.grid.is_walkable(c) || map.grid.bush_at(c).is_some())
            {
                return false;
            }
        }
    }
    true
}

mod tests {
    use super::*;

    #[test]
    fn open_points_are_distinct_and_walkable() {
        let map = MapData::standard();
        let (a, b) = (open_point(0), open_point(1));
        assert_ne!(a, b);
        for p in [a, b] {
            assert!(map.grid.is_walkable(p));
            for q in [Vec2::new(450.0, 0.0), Vec2::new(0.0, -450.0)] {
                assert!(map.grid.line_of_sight(p, p + q));
            }
        }
    }
}
