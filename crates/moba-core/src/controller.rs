//! Per-tick execution of champions' standing orders.

use crate::combat::begin_attack;
use crate::game::Game;
use crate::map::find_path;
use crate::math::Vec2;
use crate::orders::StandingOrder;
use crate::types::{Tick, UnitId, secs};

/// Path-finding is expensive, so automatic re-paths (a chase target moving) happen at
/// most once per this many ticks per unit. A new order plans its path at once.
pub(crate) const REPATH_TICKS: Tick = 10;
/// A chaser re-plans once its target is this far from where the last path was aimed.
const CHASE_REPATH_DIST: f32 = 100.0;

/// Runs one tick of a champion's standing order. Champions that cannot act
/// (dead or at zero HP), stunned champions, and dashing champions do nothing
/// beyond noting where they see their attack target (see `note_sighting`).
pub(crate) fn run_champion(game: &mut Game, id: UnitId) {
    let Some(i) = game.index_of(id) else {
        return;
    };
    note_sighting(game, i);
    let u = &game.units[i];
    if !u.can_act() || u.is_stunned() || u.dash.is_some() {
        return;
    }
    let Some(c) = u.champion() else {
        return;
    };
    match c.order {
        // Holds still; attacking enemies that come into range is not implemented yet.
        StandingOrder::Hold => stop(game, i),
        StandingOrder::MoveTo(dest) => move_to(game, i, dest),
        // The `cast` list is not carried out yet (Task 13).
        StandingOrder::AttackUnit { target, .. } => attack_unit(game, i, target),
        // `issue` rejects the other orders until their behaviour exists.
        _ => {}
    }
}

pub(crate) fn stop(game: &mut Game, i: usize) {
    let u = &mut game.units[i];
    u.path.clear();
    u.path_goal = None;
}

/// Ends the current order: the champion stops and holds.
fn finish(game: &mut Game, i: usize) {
    stop(game, i);
    let now = game.tick;
    let u = &mut game.units[i];
    u.attack.cancel(now);
    if let Some(c) = u.champion_mut() {
        c.order = StandingOrder::Hold;
        c.attack_seen = None;
    }
}

/// Plans a path to `dest` on the first tick of the order (a new order clears
/// `path_goal`); holds on arrival or when no route exists.
fn move_to(game: &mut Game, i: usize, dest: Vec2) {
    let u = &game.units[i];
    match u.path_goal {
        Some(_) if u.path.is_empty() => finish(game, i),
        Some(_) => {}
        None => {
            if !plan_path(game, i, dest) {
                finish(game, i);
            }
        }
    }
}

/// Records the tick and position at which an `AttackUnit` holder's team sees its
/// target, whether or not the holder can act, so the out-of-sight clock in
/// `attack_unit` counts only the time the target has really been hidden.
fn note_sighting(game: &mut Game, i: usize) {
    let u = &game.units[i];
    let Some(StandingOrder::AttackUnit { target, .. }) = u.champion().map(|c| &c.order) else {
        return;
    };
    let seen = game
        .unit(*target)
        .filter(|t| u.team.is_some_and(|team| t.visible_to[team.index()]))
        .map(|t| (game.tick, t.pos));
    if let (Some(seen), Some(c)) = (seen, game.units[i].champion_mut()) {
        c.attack_seen = Some(seen);
    }
}

/// Attacks the target while the team sees it (see `engage`). Out of sight, the
/// champion starts no attack and heads for where it last saw the target; once that
/// has lasted `lose_target_secs`, the order ends. It also ends when the target dies
/// or disappears.
fn attack_unit(game: &mut Game, i: usize, target: UnitId) {
    let Some(t) = game.unit(target).filter(|t| t.alive) else {
        finish(game, i);
        return;
    };
    let now = game.tick;
    let u = &game.units[i];
    if u.team.is_some_and(|team| t.visible_to[team.index()]) {
        engage(game, i, target);
        return;
    }
    let lose_after = secs(game.balance().vision.lose_target_secs);
    match u.champion().and_then(|c| c.attack_seen) {
        Some((at, pos)) if now - at < lose_after => {
            // A windup already under way still lands; no new attack starts.
            if u.attack.windup_done_at.is_none() {
                chase(game, i, pos);
            }
        }
        _ => finish(game, i),
    }
}

/// One tick of fighting a living `target`: wait out a windup, attack when in range,
/// otherwise chase it (see `chase`).
pub(crate) fn engage(game: &mut Game, i: usize, target: UnitId) {
    let Some(t) = game.unit(target) else {
        return;
    };
    let u = &game.units[i];
    if u.attack.windup_done_at.is_some() {
        return;
    }
    let target_pos = t.pos;
    if u.in_range(t, u.stats.attack_range) {
        let id = u.id;
        stop(game, i);
        begin_attack(game, id, target);
        return;
    }
    chase(game, i, target_pos);
}

/// Heads for `target_pos`: straight when the line to it is clear, otherwise along a
/// planned path, re-planned (throttled) when `target_pos` is more than
/// `CHASE_REPATH_DIST` from where that path was aimed.
fn chase(game: &mut Game, i: usize, target_pos: Vec2) {
    let u = &game.units[i];
    if game.map.grid.line_of_sight(u.pos, target_pos) {
        let u = &mut game.units[i];
        u.path.clear();
        u.path.push(target_pos);
        u.path_goal = None;
        return;
    }
    let stale = u
        .path_goal
        .is_none_or(|goal| goal.distance(target_pos) > CHASE_REPATH_DIST);
    if stale && game.tick >= u.repath_at {
        plan_path(game, i, target_pos);
    }
}

/// Plans a new path to the walkable point nearest `dest`; false if there is no route.
pub(crate) fn plan_path(game: &mut Game, i: usize, dest: Vec2) -> bool {
    let grid = &game.map.grid;
    let u = &mut game.units[i];
    let path = find_path(grid, u.pos, grid.nearest_walkable(dest));
    u.path_goal = Some(dest);
    u.repath_at = game.tick + REPATH_TICKS;
    let found = path.is_some();
    u.path = path.unwrap_or_default();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{Dash, DashDest, start_dash};
    use crate::math::Vec2;
    use crate::orders::{Command, StandingOrder, WardKind};
    use crate::testkit::*;
    use crate::types::{Seat, Team, secs};
    use crate::unit::{AttackState, Status, StatusKind};

    fn order(g: &mut Game, seat: Seat, o: StandingOrder) {
        g.issue(seat, Command::Order(o)).unwrap();
    }

    fn with_status(g: &mut Game, seat: Seat, kind: StatusKind) {
        let id = g.champion_id(seat);
        let expires_at = g.tick + secs(10.0);
        g.unit_mut(id).unwrap().statuses.push(Status {
            kind,
            expires_at,
            source: None,
        });
    }

    #[test]
    fn move_to_reaches_point_at_move_speed() {
        let mut g = sandbox();
        let s = Seat(0);
        let p = open_point(0);
        place(&mut g, s, p);
        let dest = p + Vec2::new(0.0, 345.0);
        order(&mut g, s, StandingOrder::MoveTo(dest));
        run_secs(&mut g, 0.5);
        let y = g.champion(s).pos.y;
        assert!((y - (p.y + 172.5)).abs() < 10.0, "{y}");
        run_secs(&mut g, 1.0);
        assert!(g.champion(s).pos.distance(dest) < 1.0);
        assert_eq!(g.champion_state(s).order, StandingOrder::Hold);
    }

    #[test]
    fn crowd_control_rules() {
        let p = open_point(0);
        let north = p + Vec2::new(0.0, 400.0);
        for (kind, can_attack) in [(StatusKind::Stun, false), (StatusKind::Root, true)] {
            let mut g = sandbox();
            place(&mut g, Seat(0), p);
            with_status(&mut g, Seat(0), kind);
            order(&mut g, Seat(0), StandingOrder::MoveTo(north));
            run_secs(&mut g, 1.0);
            assert_eq!(g.champion(Seat(0)).pos, p, "{kind:?} stops movement");
            let d = spawn_dummy(&mut g, None, p + Vec2::new(100.0, 0.0), 1000.0);
            let target = StandingOrder::AttackUnit {
                target: d,
                cast: vec![],
            };
            order(&mut g, Seat(0), target);
            run_secs(&mut g, 1.0);
            let attacked = g.unit(d).unwrap().hp < 1000.0;
            assert_eq!(attacked, can_attack, "{kind:?} attack");
            if !can_attack {
                assert_eq!(g.champion(Seat(0)).attack, AttackState::default());
            }
        }
        let mut g = sandbox();
        place(&mut g, Seat(0), p);
        with_status(&mut g, Seat(0), StatusKind::Slow(0.5));
        order(&mut g, Seat(0), StandingOrder::MoveTo(north));
        run_secs(&mut g, 1.0);
        let moved = g.champion(Seat(0)).pos.distance(p);
        assert!((moved - 345.0 * 0.5).abs() < 1.0, "{moved}");
    }

    /// West of the central wall block in Blue's west jungle; `hidden(dy)` points east
    /// of the block are walkable and out of its line of sight. Paths to points with
    /// `dy >= 0` go around the block's north side, to `dy <= -300` around its south side.
    fn west_of_block() -> Vec2 {
        Vec2::new(2150.0, 5800.0)
    }

    fn hidden(dy: f32) -> Vec2 {
        let p = Vec2::new(3450.0, 5800.0 + dy);
        let map = crate::map::MapData::standard();
        assert!(map.grid.is_walkable(p) && !map.grid.line_of_sight(west_of_block(), p));
        p
    }

    /// An allied ward east of the block, so that Blue sees the `hidden` points the
    /// chaser cannot.
    fn ward_east_of_block(g: &mut Game) -> UnitId {
        spawn_ward(g, Seat(4), WardKind::Sentry, Vec2::new(3600.0, 5650.0))
    }

    fn attack(target: UnitId) -> StandingOrder {
        StandingOrder::AttackUnit {
            target,
            cast: vec![],
        }
    }

    #[test]
    fn new_move_order_plans_at_once() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        order(
            &mut g,
            Seat(0),
            StandingOrder::MoveTo(p + Vec2::new(0.0, 400.0)),
        );
        g.advance(3);
        let before = g.champion(Seat(0)).pos;
        order(
            &mut g,
            Seat(0),
            StandingOrder::MoveTo(p - Vec2::new(0.0, 400.0)),
        );
        g.tick();
        assert!(g.champion(Seat(0)).pos.y < before.y);
    }

    #[test]
    fn new_attack_target_plans_at_once() {
        let mut g = sandbox();
        place(&mut g, Seat(0), west_of_block());
        ward_east_of_block(&mut g);
        let north = spawn_dummy(&mut g, None, hidden(0.0), 1000.0);
        let south_pos = hidden(-300.0);
        let south = spawn_dummy(&mut g, None, south_pos, 1000.0);
        order(&mut g, Seat(0), attack(north));
        g.advance(3);
        let before = g.champion(Seat(0)).pos;
        assert!(
            before.y > west_of_block().y,
            "heading around the north side"
        );
        assert!(!g.map.grid.line_of_sight(before, south_pos));
        order(&mut g, Seat(0), attack(south));
        g.tick();
        let c = g.champion(Seat(0));
        assert_eq!(c.path_goal, Some(south_pos));
        assert!(c.pos.y < before.y, "turned toward the south side");
    }

    #[test]
    fn chase_behind_walls_repaths_only_when_target_moved_far_and_throttled() {
        let mut g = sandbox();
        place(&mut g, Seat(0), west_of_block());
        // Rooted, so the chaser plans paths but never moves and the wall stays between them.
        with_status(&mut g, Seat(0), StatusKind::Root);
        ward_east_of_block(&mut g);
        let d0 = hidden(0.0);
        let d = spawn_dummy(&mut g, None, d0, 1000.0);
        order(&mut g, Seat(0), attack(d));
        g.tick();
        let c = g.champion(Seat(0));
        assert_eq!((c.path_goal, c.repath_at), (Some(d0), REPATH_TICKS));

        // Moved 150, but the last path is under 10 ticks old.
        let d1 = hidden(150.0);
        g.unit_mut(d).unwrap().pos = d1;
        g.advance(REPATH_TICKS - 1);
        assert_eq!(g.champion(Seat(0)).path_goal, Some(d0));
        g.advance(1);
        assert_eq!(g.champion(Seat(0)).path_goal, Some(d1));

        // Moved 50 since the last path: keep it.
        g.unit_mut(d).unwrap().pos = hidden(200.0);
        g.advance(REPATH_TICKS);
        assert_eq!(g.champion(Seat(0)).path_goal, Some(d1));
    }

    #[test]
    fn chase_with_clear_line_ignores_repath_throttle() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        let d = spawn_dummy(&mut g, None, p + Vec2::new(100.0, 0.0), 1000.0);
        order(&mut g, Seat(0), attack(d));
        let def = g.balance().champion(crate::champions::ChampionKind::Gravel);
        g.advance(secs(def.windup_frac / def.base.attack_speed));
        assert!(g.unit(d).unwrap().hp < 1000.0);
        // As if the chaser had planned a path 2 ticks ago.
        let me = g.champion_id(Seat(0));
        let throttled_until = g.tick + REPATH_TICKS - 2;
        g.unit_mut(me).unwrap().repath_at = throttled_until;
        g.unit_mut(d).unwrap().pos = p + Vec2::new(400.0, 0.0);
        g.tick();
        let c = g.champion(Seat(0));
        assert!(c.pos.x > p.x, "chaser moved toward the target");
        assert_eq!(c.repath_at, throttled_until, "no path was planned");
    }

    #[test]
    fn out_of_sight_clock_runs_while_chaser_is_dashing() {
        let mut g = sandbox();
        place(&mut g, Seat(0), west_of_block());
        let ward = ward_east_of_block(&mut g);
        let target = hidden(0.0);
        let d = spawn_dummy(&mut g, None, target, 1000.0);
        order(&mut g, Seat(0), attack(d));
        // A slow two-second dash west, away from the target.
        let me = g.champion_id(Seat(0));
        let dash = Dash {
            dest: DashDest::Point {
                to: west_of_block() - Vec2::new(150.0, 0.0),
                stop_at: None,
            },
            speed: 75.0,
            strike: None,
        };
        start_dash(&mut g, me, dash);
        g.advance(secs(1.5));
        assert!(crate::vision::is_visible(&g, Team::Blue, d));
        // The ward goes, and with it Blue's sight of the target, near the dash's end.
        g.units.retain(|u| u.id != ward);
        crate::vision::vision_phase(&mut g);
        assert!(!crate::vision::is_visible(&g, Team::Blue, d));
        let hidden_at = g.tick;
        while g.champion(Seat(0)).dash.is_some() {
            g.tick();
        }
        // Out of sight for well under `lose_target_secs`: the order stands.
        assert!(g.tick - hidden_at < secs(1.0));
        g.tick();
        assert_eq!(g.champion_state(Seat(0)).order, attack(d));
        assert_eq!(
            g.champion_state(Seat(0)).attack_seen,
            Some((hidden_at - 1, target))
        );
    }

    #[test]
    fn attack_order_ends_when_target_dies() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        let d = spawn_dummy(&mut g, None, p + Vec2::new(100.0, 0.0), 50.0);
        let target = StandingOrder::AttackUnit {
            target: d,
            cast: vec![],
        };
        order(&mut g, Seat(0), target);
        run_secs(&mut g, 1.0);
        assert!(g.unit(d).is_none(), "dead minions are removed");
        assert_eq!(g.champion_state(Seat(0)).order, StandingOrder::Hold);
    }
}
