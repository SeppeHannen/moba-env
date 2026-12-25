//! Local steering for player matches. Terrain supplies the route. Bodies only
//! constrain walking, never sight, missiles, dashes or teleport destinations.
use crate::map::{NavGrid, find_path};
use crate::unit::{Unit, UnitKind};
use crate::{DT, UnitId, Vec2};

struct Body {
    id: UnitId,
    start: Vec2,
    end: Vec2,
    radius: f32,
    visible: [bool; 2],
}

impl Body {
    /// Test the entire relative trajectory, allowing departure from an overlap
    /// caused by a teleport or respawn only when separation never decreases.
    fn blocks(&self, from: Vec2, to: Vec2, radius: f32) -> bool {
        let start = from - self.start;
        let end = to - self.end;
        let spacing = radius + self.radius;
        if start.length_sq() < spacing * spacing {
            return start.dot(end - start) < 0.;
        }
        Vec2::ZERO.distance_to_segment(start, end) < spacing
    }

    /// Return the two grazing headings, nearer to the requested direction first.
    fn tangents(&self, from: Vec2, goal: Vec2, radius: f32) -> [Vec2; 2] {
        let offset = self.start - from;
        let forward = offset.normalized();
        let side = Vec2::new(-forward.y, forward.x);
        // Keep a small margin so rounding at map scale cannot turn a tangent into a hit.
        let sine = ((self.radius + radius + 1.) / offset.length()).min(1.);
        let along = forward * (1. - sine * sine).sqrt();
        let across = side
            * if side.dot(goal - from) < 0. {
                -sine
            } else {
                sine
            };
        [along + across, along - across]
    }
}

/// Each tick reserves walks in stable champion order. Earlier walkers avoid
/// stationary starts, later walkers also account for the steps already taken.
pub(crate) struct Traffic {
    bodies: Vec<Body>,
}

impl Traffic {
    /// Capture living structures and champions after spell movement.
    pub(crate) fn new(units: &[Unit]) -> Self {
        Self {
            bodies: units
                .iter()
                .filter(|u| {
                    u.can_act() && matches!(u.kind, UnitKind::Champion(_) | UnitKind::Structure(_))
                })
                .map(|u| Body {
                    id: u.id,
                    start: u.pos,
                    end: u.pos,
                    radius: u.radius,
                    visible: u.visible_to,
                })
                .collect(),
        }
    }

    /// Commit one straight segment so collision checks cover the whole tick.
    pub(crate) fn walk(&mut self, unit: &mut Unit, grid: &NavGrid) {
        let Some(&goal) = unit.path.first() else {
            return;
        };
        let team = unit.team.expect("champions belong to a team");
        let budget = unit.stats.move_speed * DT;
        let nearby: Vec<_> = self
            .bodies
            .iter()
            .filter(|body| {
                // Include both steps even when a speed boost exceeds a body radius.
                let reach = unit.radius
                    + body.radius
                    + (unit.radius + body.radius).max(budget)
                    + body.start.distance(body.end);
                body.id != unit.id
                    && body.visible[team.index()]
                    && body.start.distance_sq(unit.pos) <= reach * reach
            })
            .collect();
        unit.pos = steer(grid, &nearby, unit.pos, goal, unit.radius, budget);
        if unit.pos == goal {
            unit.path.remove(0);
        } else if !nearby.is_empty() && !grid.line_of_sight(unit.pos, goal) {
            // A sidestep around a building may put a distant corner behind a wall.
            let destination = *unit.path.last().expect("walking route");
            unit.path = find_path(grid, unit.pos, destination)
                .expect("a legal step preserves connectivity");
        }
        self.bodies
            .iter_mut()
            .find(|body| body.id == unit.id)
            .expect("living champion")
            .end = unit.pos;
    }
}

/// Turn before contact, retaining the original waypoint for the next tick.
fn steer(
    grid: &NavGrid,
    bodies: &[&Body],
    from: Vec2,
    goal: Vec2,
    radius: f32,
    budget: f32,
) -> Vec2 {
    let desired = from.move_towards(goal, budget);
    let clear = |to| {
        bodies.iter().all(|body| !body.blocks(from, to, radius)) && grid.line_of_sight(from, to)
    };
    let Some(body) = first_obstruction(bodies, from, goal, radius, desired) else {
        return if clear(desired) { desired } else { from };
    };
    if goal.distance(body.end) < radius + body.radius {
        return approach_edge(from, desired, clear);
    }
    let mut detour = from;
    for heading in body.tangents(from, goal, radius) {
        let next = from + heading * budget;
        if heading.dot(goal - from) >= 0. && clear(next) {
            if grid.line_of_sight(next, goal) {
                return next;
            }
            detour = next;
        }
    }
    if clear(desired) { desired } else { detour }
}

/// Look one combined radius ahead, always checking the actual step as well.
fn first_obstruction<'a>(
    bodies: &[&'a Body],
    from: Vec2,
    goal: Vec2,
    radius: f32,
    desired: Vec2,
) -> Option<&'a Body> {
    bodies
        .iter()
        .copied()
        .filter(|body| {
            let ahead = from.move_towards(goal, radius + body.radius);
            body.blocks(from, desired, radius) || body.blocks(from, ahead, radius)
        })
        .min_by(|a, b| {
            (from.distance(a.start) - a.radius).total_cmp(&(from.distance(b.start) - b.radius))
        })
}

/// A click inside a body approaches its edge without orbiting it. Bisect
/// only the final blocked step, down to about one thousandth of a unit.
fn approach_edge(from: Vec2, desired: Vec2, clear: impl Fn(Vec2) -> bool) -> Vec2 {
    if clear(desired) {
        return desired;
    }
    let (mut near, mut far) = (from, desired);
    for _ in 0..14 {
        let middle = (near + far) * 0.5;
        if clear(middle) {
            near = middle;
        } else {
            far = middle;
        }
    }
    near
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Slot;
    use crate::map::{StructureKind, TowerTier};
    use crate::orders::CastTarget;
    use crate::structures::structure_id;
    use crate::testkit::{issue_cast, learn_all, open_point, place};
    use crate::{Command, Game, GameConfig, Lane, Seat, StandingOrder, Team};

    const VESPER: Seat = Seat(2);

    /// Issue a single ordinary walking order, leaving subsequent ticks unattended.
    fn walk(game: &mut Game, seat: Seat, to: Vec2) {
        game.issue(seat, Command::Order(StandingOrder::MoveTo(to)))
            .unwrap();
    }

    /// Check the swept segment and speed budget on every tick out of base.
    #[test]
    fn one_click_reaches_mid_around_every_live_building() {
        let mut game = Game::new(GameConfig::player_match());
        let target = Vec2::new(6000., 6000.);
        walk(&mut game, VESPER, target);
        for _ in 0..500 {
            let from = game.champion(VESPER).pos;
            game.tick();
            let walker = game.champion(VESPER);
            assert!(from.distance(walker.pos) <= walker.stats.move_speed * DT + 0.001);
            assert!(game.map.grid.line_of_sight(from, walker.pos));
            for building in game
                .units
                .iter()
                .filter(|u| matches!(u.kind, UnitKind::Structure(_)))
            {
                assert!(
                    building.pos.distance_to_segment(from, walker.pos)
                        >= walker.radius + building.radius
                );
            }
        }
        assert_eq!(game.champion(VESPER).pos, target);
    }

    /// Verify a blocked move waits without jitter and resumes once the tower falls.
    #[test]
    fn an_occupied_destination_stops_at_contact_then_opens_on_destruction() {
        let mut game = Game::new(GameConfig::player_match());
        let tower = structure_id(
            &game,
            Team::Blue,
            StructureKind::Tower {
                lane: Lane::Mid,
                tier: TowerTier::Outer,
            },
        )
        .unwrap();
        let building = game.unit(tower).unwrap();
        let target = building.pos;
        let spacing = building.radius + game.champion(VESPER).radius;
        place(&mut game, VESPER, target - Vec2::new(230., 0.));
        walk(&mut game, VESPER, target);
        game.advance(20);
        let edge = game.champion(VESPER).pos;
        assert!((spacing..spacing + 0.01).contains(&edge.distance(target)));
        game.advance(10);
        assert_eq!(edge, game.champion(VESPER).pos);
        game.unit_mut(tower).unwrap().alive = false;
        game.advance(15);
        assert_eq!(target, game.champion(VESPER).pos);
    }

    /// Exercise both team relationships with a stationary champion in the way.
    #[test]
    fn pass_around_an_ally_or_enemy_without_pushing_them() {
        for other in [Seat(0), Seat(5)] {
            let mut game = Game::new(GameConfig::player_match());
            let center = open_point(0);
            let offset = Vec2::new(260., 0.);
            place(&mut game, VESPER, center - offset);
            place(&mut game, other, center);
            walk(&mut game, VESPER, center + offset);
            for _ in 0..50 {
                let from = game.champion(VESPER).pos;
                game.tick();
                let walker = game.champion(VESPER);
                assert_eq!(game.champion(other).pos, center);
                assert!(
                    center.distance_to_segment(from, walker.pos)
                        >= walker.radius + game.champion(other).radius
                );
            }
            assert_eq!(game.champion(VESPER).pos, center + offset);
        }
    }

    /// Test separation between tick boundaries when both bodies move at once.
    #[test]
    fn simultaneous_head_on_walks_pass_without_crossing_hitboxes() {
        let mut game = Game::new(GameConfig::player_match());
        let other = Seat(7);
        let center = open_point(0);
        let offset = Vec2::new(250., 0.);
        place(&mut game, VESPER, center - offset);
        place(&mut game, other, center + offset);
        walk(&mut game, VESPER, center + offset);
        walk(&mut game, other, center - offset);
        for _ in 0..50 {
            let before = game.champion(VESPER).pos - game.champion(other).pos;
            game.tick();
            let after = game.champion(VESPER).pos - game.champion(other).pos;
            assert!(
                Vec2::ZERO.distance_to_segment(before, after)
                    >= game.champion(VESPER).radius + game.champion(other).radius
            );
        }
        assert_eq!(game.champion(VESPER).pos, center + offset);
        assert_eq!(game.champion(other).pos, center - offset);
    }

    /// Simulate a hidden enemy becoming visible after one ordinary step.
    #[test]
    fn only_visible_bodies_deflect_a_walk_and_overlap_allows_exit() {
        let mut game = Game::new(GameConfig::player_match());
        let other = game.champion_id(Seat(7));
        let center = open_point(0);
        let direction = Vec2::new(1., 0.);
        place(&mut game, VESPER, center - direction * 80.);
        place(&mut game, Seat(7), center);
        game.unit_mut(other).unwrap().visible_to[Team::Blue.index()] = false;
        walk(&mut game, VESPER, center + direction * 200.);
        game.tick();
        let walker = game.champion(VESPER);
        assert_eq!(
            walker.pos,
            center - direction * (80. - walker.stats.move_speed * DT)
        );
        assert!(game.unit(other).unwrap().visible_to[Team::Blue.index()]);
        walk(&mut game, VESPER, center - direction * 200.);
        game.advance(12);
        assert_eq!(game.champion(VESPER).pos, center - direction * 200.);
    }

    /// Keep spell relocation independent of walking clearance.
    #[test]
    fn blink_can_cross_a_champion() {
        let mut game = Game::new(GameConfig::player_match());
        let center = open_point(0);
        let offset = Vec2::new(175., 0.);
        place(&mut game, VESPER, center - offset);
        place(&mut game, Seat(0), center);
        learn_all(&mut game, VESPER);
        issue_cast(
            &mut game,
            VESPER,
            Slot::E,
            CastTarget::Point(center + offset),
        )
        .unwrap();
        game.tick();
        assert_eq!(game.champion(VESPER).pos, center + offset);
    }

    /// Check actual damage after the controller steers past a teammate.
    #[test]
    fn melee_chase_rounds_an_ally_and_attacks_from_range() {
        let mut game = Game::new(GameConfig::player_match());
        let fighter = Seat(0);
        let enemy = Seat(7);
        let center = open_point(0);
        let offset = Vec2::new(300., 0.);
        place(&mut game, fighter, center - offset);
        place(&mut game, VESPER, center);
        place(&mut game, enemy, center + offset);
        let order = StandingOrder::AttackUnit {
            target: game.champion_id(enemy),
            cast: vec![],
        };
        let health = game.champion(enemy).hp;
        game.issue(fighter, Command::Order(order)).unwrap();
        game.advance(60);
        let attacker = game.champion(fighter);
        let target = game.champion(enemy);
        assert!(target.hp < health);
        assert!(attacker.in_range(target, attacker.stats.attack_range));
        assert!(attacker.pos.distance(target.pos) >= attacker.radius + target.radius);
    }

    /// Replay the two core tower approaches where a sidestep hid a distant waypoint.
    #[test]
    fn detours_keep_a_valid_terrain_route_to_the_river() {
        for (seat, from, goal) in [
            (
                Seat(0),
                Vec2::new(1954.4408, 1526.5543),
                Vec2::new(7600., 4350.),
            ),
            (
                Seat(8),
                Vec2::new(10475.129, 10040.912),
                Vec2::new(7900., 4050.),
            ),
        ] {
            let mut game = Game::new(GameConfig::player_match());
            place(&mut game, seat, from);
            walk(&mut game, seat, goal);
            for _ in 0..800 {
                let start = game.champion(seat).pos;
                game.tick();
                let walker = game.champion(seat);
                assert!(game.map.grid.line_of_sight(start, walker.pos));
                if start == walker.pos && start != goal {
                    panic!("{seat:?} stuck at {start:?}, path {:?}", walker.path);
                }
            }
            assert_eq!(game.champion(seat).pos, goal);
        }
    }
}
