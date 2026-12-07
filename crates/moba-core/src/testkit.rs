//! Helpers for unit tests.

use crate::economy::{grant_xp, xp_to_next};
use crate::game::{Game, GameConfig};
use crate::map::{CELL, MAP_SIZE, MapData};
use crate::math::Vec2;
use crate::obs_id::TeamIds;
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

/// A stationary neutral monster with only HP (no attack, no move speed), at home at
/// `pos`. It runs the monster AI (`jungle::monster_phase`) every tick, which resets a
/// monster that is hurt or away from home with no champion to answer within its
/// leash radius: damage from anything else is healed in full on the next tick, and a
/// monster moved off `pos` turns invulnerable for good, since it cannot walk home. To
/// keep damage on it, read its HP before the next tick, or deal the damage from a
/// champion within the leash radius of `pos`, which it then holds as its target.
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

/// Raises `seat`'s champion to `level`, with a skill point for each level gained.
pub fn reach_level(g: &mut Game, seat: Seat, level: u8) {
    let b = g.balance().economy.clone();
    let c = g.champion_state(seat);
    let xp: f32 = (c.level..level).map(|l| xp_to_next(&b, l)).sum::<f32>() - c.xp;
    grant_xp(g, seat, xp);
    assert_eq!(g.champion_state(seat).level, level);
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

/// The offset `d` units east (along +x).
pub fn east(d: f32) -> Vec2 {
    Vec2::new(d, 0.0)
}

/// The HP of unit `id`, which must be on the map.
pub fn hp(g: &Game, id: UnitId) -> f32 {
    g.unit(id).unwrap().hp
}

/// Walls `p` in with a square ring of wall from 200 to 300 units out, so that no
/// route or sight line leads in or out of the 400-wide square round it.
pub fn wall_in(g: &mut Game, p: Vec2) {
    let (inner, outer) = (200.0, 300.0);
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
        [
            Vec2::new(p.x + x0, p.y + y0),
            Vec2::new(p.x + x1, p.y + y0),
            Vec2::new(p.x + x1, p.y + y1),
            Vec2::new(p.x + x0, p.y + y1),
        ]
    };
    let grid = &mut std::sync::Arc::make_mut(&mut g.map).grid;
    for side in [
        rect(-outer, -outer, outer, -inner),
        rect(-outer, inner, outer, outer),
        rect(-outer, -inner, -inner, inner),
        rect(inner, -inner, outer, inner),
    ] {
        grid.add_wall_polygon(&side);
    }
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

/// The observation-equivalence check for two worlds that differ only in state `team`
/// cannot see: ticks `a` and `b` side by side for `ticks` ticks, and asserts that
/// every seat of `team` observes exactly the same in both, before the first tick and
/// after each one. It also asserts that the team's standing orders play out alike:
/// each of its champions has the same attack target (by observed id), windup, attack
/// timer, and path in both. Call it again after changing both worlds alike (or only
/// in what `team` cannot see) to check further.
#[track_caller]
pub fn assert_team_sees_alike(a: &mut Game, b: &mut Game, team: Team, ticks: u32) {
    let seats = Seat::ALL.into_iter().filter(|s| s.team() == team);
    // What the standing-order controller has `seat`'s champion doing.
    let doing = |g: &Game, seat: Seat| {
        let u = g.champion(seat);
        let target = u.attack.target.map(|id| TeamIds::new(g, team).view(id));
        let a = &u.attack;
        (
            target,
            a.windup_done_at,
            a.next_attack_at,
            u.path.clone(),
            u.path_goal,
        )
    };
    for step in 0..=ticks {
        if step > 0 {
            a.tick();
            b.tick();
        }
        for seat in seats.clone() {
            let (x, y) = (a.observe(seat, 0), b.observe(seat, 0));
            let at = format!("tick {}, {seat:?}", x.tick);
            // Part by part first, so a failure prints only what differs.
            assert_eq!(x.me, y.me, "{at}: me");
            assert_eq!(x.allies, y.allies, "{at}: allies");
            assert_eq!(x.enemies, y.enemies, "{at}: enemies");
            assert_eq!(x.units, y.units, "{at}: units");
            assert_eq!(x.structures, y.structures, "{at}: structures");
            assert_eq!(x, y, "{at}");
            assert_eq!(doing(a, seat), doing(b, seat), "{at}: standing order");
        }
    }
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
