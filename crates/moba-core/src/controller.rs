//! Per-tick execution of champions' standing orders.

use crate::combat::begin_attack;
use crate::game::Game;
use crate::map::find_path;
use crate::math::Vec2;
use crate::orders::StandingOrder;
use crate::types::{Tick, UnitId};

/// Path-finding is expensive, so a unit plans at most one path per this many ticks.
pub(crate) const REPATH_TICKS: Tick = 10;
/// A chaser re-plans once its target is this far from where the last path was aimed.
const CHASE_REPATH_DIST: f32 = 100.0;

/// Runs one tick of a champion's standing order. Dead and stunned champions do nothing.
pub(crate) fn run_champion(game: &mut Game, id: UnitId) {
    let Some(i) = game.index_of(id) else {
        return;
    };
    let u = &game.units[i];
    if !u.alive || u.is_stunned() {
        return;
    }
    let Some(c) = u.champion() else {
        return;
    };
    match c.order {
        // Holds still; attacking enemies that come into range is not implemented yet.
        StandingOrder::Hold => stop(game, i),
        StandingOrder::MoveTo(dest) => move_to(game, i, dest),
        // The `cast` list is ignored until abilities exist.
        StandingOrder::AttackUnit { target, .. } => attack_unit(game, i, target),
        // `issue` rejects the other orders until their behaviour exists.
        _ => {}
    }
}

fn stop(game: &mut Game, i: usize) {
    let u = &mut game.units[i];
    u.path.clear();
    u.path_goal = None;
}

/// Ends the current order: the champion stops and holds.
fn finish(game: &mut Game, i: usize) {
    stop(game, i);
    let u = &mut game.units[i];
    u.attack.cancel();
    if let Some(c) = u.champion_mut() {
        c.order = StandingOrder::Hold;
    }
}

/// Plans a path to `dest` once per order (a new order clears `path_goal`); holds on
/// arrival or when no route exists. Until the throttle allows planning, any earlier
/// path is still followed.
fn move_to(game: &mut Game, i: usize, dest: Vec2) {
    let u = &game.units[i];
    match u.path_goal {
        Some(_) if u.path.is_empty() => finish(game, i),
        Some(_) => {}
        None if game.tick < u.repath_at => {}
        None => {
            if !plan_path(game, i, dest) {
                finish(game, i);
            }
        }
    }
}

/// Attacks the target when in range, otherwise chases it, re-planning when the target
/// has moved more than `CHASE_REPATH_DIST` from where the last path was aimed. Ends
/// when the target dies or disappears.
fn attack_unit(game: &mut Game, i: usize, target: UnitId) {
    let Some(t) = game.unit(target).filter(|t| t.alive) else {
        finish(game, i);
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
    let stale = u
        .path_goal
        .is_none_or(|goal| goal.distance(target_pos) > CHASE_REPATH_DIST);
    if stale && game.tick >= u.repath_at {
        plan_path(game, i, target_pos);
    }
}

/// Plans a new path to the walkable point nearest `dest`; false if there is no route.
fn plan_path(game: &mut Game, i: usize, dest: Vec2) -> bool {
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
    use crate::math::Vec2;
    use crate::orders::{Command, StandingOrder};
    use crate::testkit::*;
    use crate::types::{Seat, secs};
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

    #[test]
    fn chase_repaths_only_when_target_moved_far_and_throttled() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p - Vec2::new(400.0, 0.0));
        let d0 = p + Vec2::new(400.0, 0.0);
        let d = spawn_dummy(&mut g, None, d0, 1000.0);
        let target = StandingOrder::AttackUnit {
            target: d,
            cast: vec![],
        };
        order(&mut g, Seat(0), target);
        g.tick();
        let c = g.champion(Seat(0));
        assert_eq!((c.path_goal, c.repath_at), (Some(d0), REPATH_TICKS));

        // Moved 150, but the last path is under 10 ticks old.
        let d1 = d0 + Vec2::new(0.0, 150.0);
        g.unit_mut(d).unwrap().pos = d1;
        g.advance(REPATH_TICKS - 1);
        assert_eq!(g.champion(Seat(0)).path_goal, Some(d0));
        g.advance(1);
        assert_eq!(g.champion(Seat(0)).path_goal, Some(d1));

        // Moved 50 since the last path: keep it.
        g.unit_mut(d).unwrap().pos = d1 + Vec2::new(0.0, 50.0);
        g.advance(REPATH_TICKS);
        assert_eq!(g.champion(Seat(0)).path_goal, Some(d1));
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
        assert!(!g.unit(d).unwrap().alive);
        assert_eq!(g.champion_state(Seat(0)).order, StandingOrder::Hold);
    }
}
