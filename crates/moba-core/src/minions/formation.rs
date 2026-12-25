//! Lane ranks and local avoidance. Only minions give way to other minions.
//! Champions keep free passage, including when a wave surrounds their destination.
use crate::unit::{MinionKind, Unit, UnitKind};
use crate::{DT, Game, Team, Vec2};

/// Return distance behind the front rank and distance across the lane.
pub(super) fn slot(kind: MinionKind, index: u32, count: u32) -> (f32, f32) {
    let back = match kind {
        MinionKind::Melee => 0.,
        MinionKind::Caster => 235.,
        MinionKind::Siege => 420.,
        MinionKind::Super => 120.,
    };
    (back, (index as f32 - (count - 1) as f32 * 0.5) * 156.)
}

/// One grid of representable steps on both halves of the map prevents drift
/// from breaking mirrored target ties. Truncation can never lengthen a step.
pub(crate) fn step(delta: Vec2) -> Vec2 {
    let grid = |v: f32| (v * 1024.).trunc() / 1024.;
    Vec2::new(grid(delta.x), grid(delta.y))
}

/// Reflect the whole formation across the river, including its handedness.
pub(super) fn lateral(team: Team, forward: Vec2, offset: f32) -> Vec2 {
    Vec2::new(-forward.y, forward.x) * if team == Team::Blue { offset } else { -offset }
}

pub(crate) struct Walker {
    index: usize,
    start: Vec2,
    correction: Vec2,
}

/// Freeze starting positions before walking so that avoiding traffic costs movement.
pub(crate) fn snapshot(units: &[Unit]) -> Vec<Walker> {
    units
        .iter()
        .enumerate()
        .filter(|(_, u)| matches!(u.kind, UnitKind::Minion(_)) && u.can_act())
        .map(|(index, u)| Walker {
            index,
            start: u.pos,
            correction: Vec2::ZERO,
        })
        .collect()
}

/// Accumulate paired corrections from simultaneous intended steps, then apply once.
/// Resist contact before hitboxes touch and slide around a blocker on approach.
pub(crate) fn separate(game: &mut Game, walkers: &mut [Walker]) {
    for index in 0..walkers.len() {
        let (before, tail) = walkers.split_at_mut(index);
        let right = &mut tail[0];
        let b = &game.units[right.index];
        for left in before {
            let a = &game.units[left.index];
            let delta = a.pos - b.pos;
            let spacing = a.radius + b.radius + 68.;
            if delta.length_sq() >= spacing * spacing {
                continue;
            }
            let distance = delta.length();
            let normal = if distance > 0.001 {
                delta / distance
            } else {
                Vec2::new(0.70710677, -0.70710677)
            };
            let correction = normal * ((spacing - distance) * 0.45);
            left.correction = left.correction + correction;
            right.correction = right.correction - correction;
        }
    }
    for walker in walkers {
        let unit = &mut game.units[walker.index];
        if walker.correction == Vec2::ZERO
            || unit.is_immobile()
            || unit.dash.is_some()
            || unit.attack.windup_done_at.is_some()
        {
            continue;
        }
        let travel = unit.pos - walker.start;
        let mut step = travel + walker.correction;
        if travel.dot(walker.correction) < 0. && step.dot(travel) < 0.35 * travel.length_sq() {
            let side = lateral(unit.team.unwrap(), travel, 1.);
            step = step + side * if side.dot(step) < 0. { -0.9 } else { 0.9 };
        }
        let next = walker.start + self::step(step.clamp_length(unit.stats.move_speed * DT));
        if game.map.grid.line_of_sight(walker.start, next) {
            unit.pos = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GameConfig, Lane, secs};
    use std::collections::BTreeMap;

    /// Two stacked ranks must spread through a constriction without a speed burst or wall clip.
    #[test]
    fn piled_ranks_clear_a_narrow_passage() {
        let mut game = crate::testkit::sandbox();
        let center = crate::testkit::open_point(0);
        let grid = &mut std::sync::Arc::make_mut(&mut game.map).grid;
        for side in [-1., 1.] {
            grid.add_wall_polygon(&[
                center + Vec2::new(-300., side * 120.),
                center + Vec2::new(300., side * 120.),
                center + Vec2::new(300., side * 300.),
                center + Vec2::new(-300., side * 300.),
            ]);
        }
        let start = center - Vec2::new(250., 0.);
        let ids: Vec<_> = (0..6)
            .map(|_| {
                crate::minions::spawn_lane_minion(
                    &mut game,
                    Team::Blue,
                    Lane::Mid,
                    MinionKind::Melee,
                    start,
                )
            })
            .collect();
        let mut cleared = 0;
        for tick in 1..=90 {
            let mut walkers = snapshot(&game.units);
            for w in &walkers {
                let u = &mut game.units[w.index];
                u.pos = u.pos + step(Vec2::new(u.stats.move_speed * DT, 0.));
            }
            separate(&mut game, &mut walkers);
            let mut overlap = false;
            for (i, w) in walkers.iter().enumerate() {
                let u = &game.units[w.index];
                assert!(u.pos.distance(w.start) <= u.stats.move_speed * DT + 0.001);
                assert!(game.map.grid.line_of_sight(w.start, u.pos));
                for v in &walkers[..i] {
                    let other = &game.units[v.index];
                    overlap |= other.pos.distance(u.pos) < u.radius + other.radius;
                }
            }
            if overlap {
                cleared = tick;
            }
            if ids
                .iter()
                .all(|id| game.unit(*id).unwrap().pos.x > center.x + 300.)
            {
                println!("six stacked minions cleared on {tick}, last penetration {cleared}");
                assert!(cleared < tick);
                return;
            }
        }
        panic!("wave jammed in a walkable corridor");
    }

    /// Inspect actual radii across mirrored lanes, turns, successive waves and fights.
    #[test]
    fn ten_waves_stay_separate_and_arrive_on_budget() {
        let mut game = Game::new(GameConfig::default());
        let mut previous = BTreeMap::new();
        let mut overlap = BTreeMap::new();
        let mut blocked = BTreeMap::new();
        let mut arrivals = BTreeMap::new();
        let (mut depth, mut duration, mut stall) = (0f32, 0, 0);
        for _ in 0..secs(340.) {
            game.tick();
            let minions: Vec<_> = game
                .units
                .iter()
                .filter(|u| matches!(u.kind, UnitKind::Minion(_)))
                .collect();
            for (index, u) in minions.iter().enumerate() {
                let UnitKind::Minion(m) = &u.kind else {
                    unreachable!()
                };
                assert!(
                    game.map.grid.is_walkable(u.pos),
                    "{:?} {}",
                    u.pos,
                    game.tick
                );
                if m.aggro_target.is_some() {
                    arrivals
                        .entry((u.team.unwrap(), m.lane))
                        .or_insert(game.tick);
                }
                if let Some(position) = previous.insert(u.id, u.pos) {
                    let step = u.pos.distance(position);
                    assert!(step <= u.stats.move_speed * DT + 0.001);
                    let stopped = blocked.entry(u.id).or_insert(0);
                    if !u.path.is_empty() && step < 0.1 {
                        *stopped += 1;
                    } else {
                        *stopped = 0;
                    }
                    stall = stall.max(*stopped);
                }
                for v in &minions[..index] {
                    let penetration = u.radius + v.radius - u.pos.distance(v.pos);
                    if penetration > 0. {
                        depth = depth.max(penetration);
                        let (last, ticks) = overlap.entry((u.id, v.id)).or_insert((0, 0));
                        *ticks = if *last + 1 == game.tick {
                            *ticks + 1
                        } else {
                            1
                        };
                        *last = game.tick;
                        duration = duration.max(*ticks);
                    }
                }
            }
        }
        println!(
            "arrival {arrivals:?}, max overlap {depth} for up to {duration} ticks, longest blocked walk {stall}"
        );
        assert_eq!(arrivals.len(), Lane::ALL.len() * Team::ALL.len());
        assert!(duration < 4 && stall < 10);
        assert!(arrivals.values().all(|t| *t < secs(90.)));
    }
}
