//! Effect primitives that abilities are built from: dashes, teleports, line
//! projectiles (`combat::ProjectileKind::Line`), zones, statuses, and shields.
//!
//! Casts deal no damage while they resolve. Damage reaches its targets in the combat
//! phase, through projectiles, zones, dash arrivals, and hits queued in
//! `Game::pending_hits`, and every hit of a tick is chosen from the same state before
//! any of them lands. So neither the order casts were issued in nor unit id order
//! favors a side. Kits keep it that way: an instant hit on a unit is queued in
//! `pending_hits`, an instant hit on an area is a zone with a single pulse.

use crate::combat::{Hit, OnHit};
use crate::game::Game;
use crate::math::Vec2;
use crate::stats::{DamageType, StatMods};
use crate::types::{DT, Team, Tick, UnitId, secs};
use crate::unit::{Status, StatusKind, Unit};

/// A unit moving straight to a point at a fixed speed. A dashing unit cannot attack,
/// cast, or carry out its standing order until it arrives.
#[derive(Clone, Debug, PartialEq)]
pub struct Dash {
    /// Where the dash ends, short of any wall in the way.
    pub to: Vec2,
    pub speed: f32,
    pub on_arrive: DashEnd,
}

/// What happens when a dash ends.
#[derive(Clone, Debug, PartialEq)]
pub enum DashEnd {
    None,
    /// Strikes `target` in the combat phase of the tick the dash arrives.
    Hit {
        target: UnitId,
        damage: f32,
        dtype: DamageType,
        on_hit: OnHit,
    },
}

/// Which units stop a line projectile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineHits {
    /// The first enemy or neutral champion, minion, or monster.
    FirstEnemy,
    /// The first enemy champion; passes through everything else.
    FirstEnemyChampion,
}

/// A circle on the ground that pulses at `next_pulse` and then every `pulse_every`
/// ticks, while `starts_at <= tick < ends_at`. A unit is inside when its circle
/// touches the zone's.
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub team: Team,
    pub center: Vec2,
    pub radius: f32,
    pub starts_at: Tick,
    pub ends_at: Tick,
    pub pulse_every: Tick,
    pub next_pulse: Tick,
    pub effect: ZoneEffect,
    pub source: UnitId,
}

/// What a zone does to the units inside it on each pulse.
#[derive(Clone, Debug, PartialEq)]
pub enum ZoneEffect {
    /// Deals `amount` to every enemy or neutral champion, minion, and monster inside,
    /// then applies `on_hit` to it.
    Damage {
        amount: f32,
        dtype: DamageType,
        on_hit: OnHit,
    },
    /// Heals every allied champion inside by `amount`; until the next pulse they take
    /// `damage_reduction` (a fraction) less damage.
    Heal { amount: f32, damage_reduction: f32 },
}

/// Starts a dash of `unit` toward `to`, stopping short of the first wall on the way.
/// Cancels any windup and the current path; the controller plans a new path once
/// the dash is over.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "first used by the kits of Task 9")
)]
pub(crate) fn start_dash(game: &mut Game, unit: UnitId, to: Vec2, speed: f32, on_arrive: DashEnd) {
    let Some(i) = game.index_of(unit) else {
        return;
    };
    let to = game.map.grid.advance_until_wall(game.units[i].pos, to);
    let now = game.tick;
    let u = &mut game.units[i];
    u.attack.cancel(now);
    u.path.clear();
    u.path_goal = None;
    u.repath_at = now;
    u.dash = Some(Dash {
        to,
        speed,
        on_arrive,
    });
}

/// Movement phase: dashing units that can act move along their dashes. An arrival
/// that strikes someone queues the hit for this tick's combat phase. Roots and stuns
/// do not stop a dash under way.
pub(crate) fn advance_dashes(game: &mut Game) {
    for i in 0..game.units.len() {
        let u = &mut game.units[i];
        let Some(dash) = &u.dash else {
            continue;
        };
        if !u.can_act() {
            continue;
        }
        let step = if dash.speed > 0.0 {
            dash.speed * DT
        } else {
            f32::INFINITY
        };
        u.pos = u.pos.move_towards(dash.to, step);
        if u.pos != dash.to {
            continue;
        }
        let source = u.id;
        if let Some(Dash {
            on_arrive:
                DashEnd::Hit {
                    target,
                    damage,
                    dtype,
                    on_hit,
                },
            ..
        }) = u.dash.take()
        {
            game.pending_hits.push(Hit {
                source,
                target,
                damage,
                dtype,
                on_hit,
            });
        }
    }
}

/// Moves `unit` to `to` at once, across walls. A destination that is not walkable
/// becomes the nearest walkable point on the line back toward the unit. Cancels any
/// windup and the current path; the controller plans a new path next tick.
pub(crate) fn teleport(game: &mut Game, unit: UnitId, to: Vec2) {
    let Some(i) = game.index_of(unit) else {
        return;
    };
    let to = game.map.grid.flash_destination(game.units[i].pos, to);
    let now = game.tick;
    let u = &mut game.units[i];
    u.pos = to;
    u.attack.cancel(now);
    u.path.clear();
    u.path_goal = None;
    u.repath_at = now;
}

/// The unit a line projectile of `team` touches first while flying from `a` to `b`.
/// Candidates are living enemy or neutral units that `hits` allows and whose distance
/// to the segment is at most `width / 2` plus their radius; the one whose edge the
/// projectile reaches earliest along the way wins (ties: lower id).
pub(crate) fn line_contact(
    game: &Game,
    team: Team,
    a: Vec2,
    b: Vec2,
    width: f32,
    hits: LineHits,
) -> Option<UnitId> {
    let dir = (b - a).normalized();
    game.units
        .iter()
        .filter(|u| u.can_act() && u.team != Some(team) && u.ability_targetable())
        .filter(|u| match hits {
            LineHits::FirstEnemy => true,
            LineHits::FirstEnemyChampion => u.champion().is_some(),
        })
        .filter_map(|u| {
            let reach = width / 2.0 + u.radius;
            if u.pos.distance_to_segment(a, b) > reach {
                return None;
            }
            let along = (u.pos - a).dot(dir);
            let off_sq = (u.pos - a).length_sq() - along * along;
            Some((along - (reach * reach - off_sq).max(0.0).sqrt(), u.id))
        })
        .min_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)))
        .map(|(_, id)| id)
}

/// Combat phase: zones whose pulse is due pulse. Heals land at once; damage is
/// returned as hits, chosen before any damage of this phase lands.
pub(crate) fn advance_zones(game: &mut Game) -> Vec<Hit> {
    let now = game.tick;
    let mut hits = Vec::new();
    for zi in 0..game.zones.len() {
        let z = game.zones[zi].clone();
        if now < z.starts_at || now < z.next_pulse || now >= z.ends_at {
            continue;
        }
        let inside: Vec<UnitId> = game
            .units
            .iter()
            .filter(|u| u.can_act() && u.pos.distance(z.center) <= z.radius + u.radius)
            .filter(|u| affects(&z.effect, z.team, u))
            .map(|u| u.id)
            .collect();
        match z.effect {
            ZoneEffect::Damage {
                amount,
                dtype,
                on_hit,
            } => hits.extend(inside.into_iter().map(|target| Hit {
                source: z.source,
                target,
                damage: amount,
                dtype,
                on_hit: on_hit.clone(),
            })),
            ZoneEffect::Heal {
                amount,
                damage_reduction,
            } => {
                let reduced = StatusKind::Mods(StatMods {
                    damage_taken_pct: -damage_reduction,
                    ..StatMods::default()
                });
                let until = (now + 1 + z.pulse_every).min(z.ends_at);
                for id in inside {
                    game.heal(id, amount);
                    push_status(game, id, reduced, until, Some(z.source));
                }
            }
        }
        game.zones[zi].next_pulse = now + z.pulse_every.max(1);
    }
    hits
}

fn affects(effect: &ZoneEffect, team: Team, u: &Unit) -> bool {
    match effect {
        ZoneEffect::Damage { .. } => u.team != Some(team) && u.ability_targetable(),
        ZoneEffect::Heal { .. } => u.team == Some(team) && u.champion().is_some(),
    }
}

/// Cleanup phase: drops zones that have no ticks left.
pub(crate) fn cleanup_phase(game: &mut Game) {
    let next = game.tick + 1;
    game.zones.retain(|z| z.ends_at > next);
}

/// Gives `target` a status for `duration` seconds counted from the start of this
/// tick: the timing of effects applied as casts resolve, before the tick's phases
/// run. Statuses from hits in the combat phase count from the next tick instead
/// (see `combat::land_hit`).
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "first used by the kits of Task 9")
)]
pub(crate) fn apply_status(
    game: &mut Game,
    target: UnitId,
    kind: StatusKind,
    duration: f32,
    source: Option<UnitId>,
) {
    let expires_at = game.tick + secs(duration);
    push_status(game, target, kind, expires_at, source);
}

/// Adds a status to a living unit. A status identical in kind and source is
/// refreshed (it keeps the later expiry) rather than stacked.
pub(crate) fn push_status(
    game: &mut Game,
    target: UnitId,
    kind: StatusKind,
    expires_at: Tick,
    source: Option<UnitId>,
) {
    let Some(u) = game.unit_mut(target).filter(|u| u.alive) else {
        return;
    };
    match u
        .statuses
        .iter_mut()
        .find(|s| s.kind == kind && s.source == source)
    {
        Some(s) => s.expires_at = s.expires_at.max(expires_at),
        None => u.statuses.push(Status {
            kind,
            expires_at,
            source,
        }),
    }
}

/// Gives `target` a shield absorbing `amount` damage for `duration` seconds, timed
/// like `apply_status`. Shields stack; damage drains the oldest first.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "first used by the kits of Task 9")
)]
pub(crate) fn add_shield(game: &mut Game, target: UnitId, amount: f32, duration: f32) {
    let expires_at = game.tick + secs(duration);
    if let Some(u) = game.unit_mut(target).filter(|u| u.alive) {
        u.statuses.push(Status {
            kind: StatusKind::Shield(amount),
            expires_at,
            source: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::{Projectile, ProjectileKind};
    use crate::orders::{Command, StandingOrder};
    use crate::testkit::*;
    use crate::types::Seat;

    fn east(d: f32) -> Vec2 {
        Vec2::new(d, 0.0)
    }

    /// Walkable, west of a wall block in Blue's west jungle that spans x 2450 to 3150.
    fn west_of_block(g: &Game) -> Vec2 {
        let p = Vec2::new(2150.0, 5800.0);
        let grid = &g.map.grid;
        assert!(grid.is_walkable(p) && !grid.is_walkable(p + east(400.0)));
        assert!(grid.is_walkable(p + east(1150.0)));
        p
    }

    fn hp(g: &Game, id: UnitId) -> f32 {
        g.unit(id).unwrap().hp
    }

    fn line(g: &mut Game, owner: Seat, from: Vec2, hits: LineHits, damage: f32) {
        let owner_id = g.champion_id(owner);
        g.projectiles.push(Projectile {
            owner: owner_id,
            team: owner.team(),
            pos: from,
            speed: 1600.0,
            kind: ProjectileKind::Line {
                dir: east(1.0),
                remaining: 1000.0,
                width: 70.0,
                hits,
                damage,
                dtype: DamageType::True,
                on_hit: OnHit::None,
            },
        });
    }

    fn z_source(g: &Game) -> UnitId {
        g.champion_id(Seat(2))
    }

    /// A Blue zone pulsing at ticks 5, 15, and 25.
    fn zone(g: &Game, center: Vec2, radius: f32, effect: ZoneEffect) -> Zone {
        Zone {
            team: Team::Blue,
            center,
            radius,
            starts_at: 5,
            ends_at: 35,
            pulse_every: 10,
            next_pulse: 5,
            effect,
            source: z_source(g),
        }
    }

    #[test]
    fn dash_moves_at_speed_and_stops_at_walls() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        let id = g.champion_id(Seat(0));
        start_dash(&mut g, id, p + east(400.0), 800.0, DashEnd::None);
        g.advance(5);
        assert_eq!(g.unit(id).unwrap().pos, p + east(200.0));
        assert!(g.unit(id).unwrap().dash.is_some());
        g.advance(5);
        assert_eq!(g.unit(id).unwrap().pos, p + east(400.0));
        assert!(g.unit(id).unwrap().dash.is_none());

        let west = west_of_block(&g);
        place(&mut g, Seat(0), west);
        start_dash(&mut g, id, west + east(600.0), 800.0, DashEnd::None);
        run_secs(&mut g, 1.0);
        let u = g.unit(id).unwrap();
        assert!(u.dash.is_none());
        assert!(
            g.map.grid.is_walkable(u.pos) && u.pos.x > 2400.0,
            "{:?}",
            u.pos
        );
    }

    #[test]
    fn dashing_unit_does_not_attack_or_repath() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        let id = g.champion_id(Seat(0));
        let d = spawn_dummy(&mut g, None, p + east(100.0), 10_000.0);
        let attack = StandingOrder::AttackUnit {
            target: d,
            cast: vec![],
        };
        g.issue(Seat(0), Command::Order(attack)).unwrap();
        // 30 units a tick: arrives on the tenth tick.
        start_dash(&mut g, id, p - east(300.0), 600.0, DashEnd::None);
        for _ in 0..8 {
            g.tick();
            let u = g.unit(id).unwrap();
            assert!(u.attack.windup_done_at.is_none() && u.path.is_empty());
        }
        let back = StandingOrder::MoveTo(p + Vec2::new(0.0, 200.0));
        g.issue(Seat(0), Command::Order(back)).unwrap();
        g.tick();
        let u = g.unit(id).unwrap();
        assert!(
            u.dash.is_some() && u.path.is_empty(),
            "not re-pathed mid-dash"
        );
        assert_eq!(hp(&g, d), 10_000.0);
        g.tick();
        let u = g.unit(id).unwrap();
        assert_eq!((u.dash.as_ref(), u.pos), (None, p - east(300.0)));
        g.tick();
        assert!(g.unit(id).unwrap().pos.y > p.y, "follows its order again");
    }

    #[test]
    fn dash_hit_lands_on_arrival_with_on_hit() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(1), p);
        let id = g.champion_id(Seat(1));
        let d = spawn_dummy(&mut g, Some(Team::Red), p + east(300.0), 1000.0);
        let on_hit = OnHit::Status {
            kind: StatusKind::Slow(0.5),
            secs: 1.0,
        };
        let strike = DashEnd::Hit {
            target: d,
            damage: 50.0,
            dtype: DamageType::True,
            on_hit,
        };
        start_dash(&mut g, id, p + east(240.0), 1200.0, strike);
        g.advance(3);
        assert_eq!(hp(&g, d), 1000.0);
        let arrival = g.tick;
        g.tick();
        let t = g.unit(d).unwrap();
        assert_eq!(t.hp, 950.0);
        let slow = Status {
            kind: StatusKind::Slow(0.5),
            expires_at: arrival + 1 + secs(1.0),
            source: Some(id),
        };
        assert_eq!(t.statuses, vec![slow]);
    }

    #[test]
    fn teleport_crosses_walls_and_avoids_landing_in_them() {
        let mut g = sandbox();
        let west = west_of_block(&g);
        place(&mut g, Seat(2), west);
        let id = g.champion_id(Seat(2));
        g.unit_mut(id).unwrap().path = vec![west - east(500.0)];
        teleport(&mut g, id, west + east(1150.0));
        let u = g.unit(id).unwrap();
        assert_eq!(u.pos, west + east(1150.0));
        assert!(u.path.is_empty() && u.path_goal.is_none());
        // Back into the block from its east side: lands on its east edge.
        teleport(&mut g, id, west + east(500.0));
        let landed = g.unit(id).unwrap().pos;
        assert!(g.map.grid.is_walkable(landed), "{landed:?}");
        assert!(
            landed.x > 3100.0 && landed.x < west.x + 1150.0,
            "{landed:?}"
        );
    }

    #[test]
    fn line_hit_reach_is_half_width_plus_radius() {
        let mut g = sandbox();
        let p = open_point(0);
        let reach = 35.0 + g.balance().combat.minion_radius;
        let wide = spawn_dummy(
            &mut g,
            Some(Team::Red),
            p + Vec2::new(300.0, reach + 0.5),
            100.0,
        );
        let edge = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(500.0, reach), 100.0);
        line(&mut g, Seat(2), p, LineHits::FirstEnemy, 40.0);
        run_secs(&mut g, 1.0);
        assert_eq!((hp(&g, wide), hp(&g, edge)), (100.0, 60.0));
        assert!(g.projectiles.is_empty());
    }

    #[test]
    fn line_first_enemy_champion_passes_through_minions_and_allies() {
        let mut g = sandbox();
        let p = open_point(0);
        let minion = spawn_dummy(&mut g, Some(Team::Red), p + east(200.0), 100.0);
        let neutral = spawn_dummy(&mut g, None, p + east(300.0), 100.0);
        place(&mut g, Seat(3), p + east(400.0));
        place(&mut g, Seat(7), p + east(600.0));
        let (ally, enemy) = (g.champion_id(Seat(3)), g.champion_id(Seat(7)));
        let (ally_hp, enemy_hp) = (hp(&g, ally), hp(&g, enemy));
        line(&mut g, Seat(2), p, LineHits::FirstEnemyChampion, 40.0);
        run_secs(&mut g, 1.0);
        assert_eq!((hp(&g, minion), hp(&g, neutral)), (100.0, 100.0));
        assert_eq!(hp(&g, ally), ally_hp);
        assert!((hp(&g, enemy) - (enemy_hp - 40.0)).abs() < 1.0);
    }

    #[test]
    fn same_tick_line_hits_choose_from_the_same_state() {
        let mut g = sandbox();
        let p = open_point(0);
        let minion = spawn_dummy(&mut g, Some(Team::Red), p + east(300.0), 10.0);
        let behind = spawn_dummy(&mut g, Some(Team::Red), p + east(600.0), 100.0);
        line(&mut g, Seat(2), p, LineHits::FirstEnemy, 50.0);
        line(&mut g, Seat(3), p, LineHits::FirstEnemy, 50.0);
        run_secs(&mut g, 1.0);
        assert!(g.unit(minion).is_none(), "the minion died and was removed");
        assert_eq!(hp(&g, behind), 100.0);
        assert!(g.projectiles.is_empty());
    }

    #[test]
    fn damage_zone_pulses_on_schedule_with_on_hit() {
        let mut g = sandbox();
        let c = open_point(0);
        let r = g.balance().combat.minion_radius;
        let edge = spawn_dummy(&mut g, Some(Team::Red), c + east(200.0 + r), 1000.0);
        let outside = spawn_dummy(&mut g, Some(Team::Red), c + east(201.0 + r), 1000.0);
        let neutral = spawn_dummy(&mut g, None, c + Vec2::new(0.0, 100.0), 1000.0);
        let ally = spawn_dummy(&mut g, Some(Team::Blue), c, 1000.0);
        let on_hit = OnHit::Status {
            kind: StatusKind::Slow(0.3),
            secs: 0.5,
        };
        let effect = ZoneEffect::Damage {
            amount: 30.0,
            dtype: DamageType::True,
            on_hit,
        };
        let z = zone(&g, c, 200.0, effect);
        g.zones.push(z);
        g.advance(5);
        assert_eq!(hp(&g, edge), 1000.0);
        g.tick();
        assert_eq!((hp(&g, edge), hp(&g, neutral)), (970.0, 970.0));
        let slow = Status {
            kind: StatusKind::Slow(0.3),
            expires_at: 5 + 1 + secs(0.5),
            source: Some(z_source(&g)),
        };
        assert_eq!(g.unit(edge).unwrap().statuses, vec![slow]);
        g.advance(30);
        assert_eq!((hp(&g, edge), hp(&g, neutral)), (910.0, 910.0));
        assert_eq!((hp(&g, outside), hp(&g, ally)), (1000.0, 1000.0));
        assert!(g.zones.is_empty());
        run_secs(&mut g, 1.0);
        assert_eq!(hp(&g, edge), 910.0);
    }

    #[test]
    fn heal_zone_heals_allies_and_reduces_damage() {
        let mut g = sandbox();
        let c = open_point(0);
        place(&mut g, Seat(0), c);
        place(&mut g, Seat(5), c + east(100.0));
        let (ally, enemy) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        for id in [ally, enemy] {
            g.unit_mut(id).unwrap().hp = 300.0;
        }
        let effect = ZoneEffect::Heal {
            amount: 20.0,
            damage_reduction: 0.25,
        };
        let z = zone(&g, c, 300.0, effect);
        g.zones.push(z);
        g.advance(5);
        let regen = |g: &Game, id| g.unit(id).unwrap().stats.hp_regen * DT;
        let (before, enemy_before) = (hp(&g, ally), hp(&g, enemy));
        g.tick();
        assert!((hp(&g, ally) - (before + regen(&g, ally) + 20.0)).abs() < 1e-3);
        assert!((hp(&g, enemy) - (enemy_before + regen(&g, enemy))).abs() < 1e-3);
        assert_eq!(g.apply_damage(ally, 100.0, DamageType::True, None), 75.0);
        g.advance(30);
        assert!(g.zones.is_empty());
        assert_eq!(g.apply_damage(ally, 100.0, DamageType::True, None), 100.0);
    }

    #[test]
    fn statuses_refresh_by_kind_and_source() {
        let mut g = sandbox();
        let d = spawn_dummy(&mut g, None, open_point(0), 1000.0);
        let (a, b) = (Some(UnitId(1)), Some(UnitId(2)));
        apply_status(&mut g, d, StatusKind::Stun, 1.0, a);
        apply_status(&mut g, d, StatusKind::Stun, 2.0, a);
        apply_status(&mut g, d, StatusKind::Stun, 0.5, a);
        let expiries = |g: &Game| -> Vec<Tick> {
            g.unit(d)
                .unwrap()
                .statuses
                .iter()
                .map(|s| s.expires_at)
                .collect()
        };
        assert_eq!(expiries(&g), vec![secs(2.0)]);
        apply_status(&mut g, d, StatusKind::Stun, 1.0, b);
        apply_status(&mut g, d, StatusKind::Slow(0.2), 1.0, a);
        assert_eq!(expiries(&g), vec![secs(2.0), secs(1.0), secs(1.0)]);
        // In force for the 40 ticks from this one; removed as the next one starts.
        g.advance(secs(2.0));
        assert!(g.unit(d).unwrap().is_stunned());
        g.tick();
        assert!(g.unit(d).unwrap().statuses.is_empty());

        let mut g = sandbox();
        let id = g.champion_id(Seat(0));
        g.apply_damage(id, 10_000.0, DamageType::True, None);
        g.tick();
        apply_status(&mut g, id, StatusKind::Stun, 1.0, a);
        add_shield(&mut g, id, 100.0, 1.0);
        assert!(
            g.unit(id).unwrap().statuses.is_empty(),
            "dead units take none"
        );
    }

    #[test]
    fn shields_stack_absorb_and_expire() {
        let mut g = sandbox();
        let d = spawn_dummy(&mut g, None, open_point(0), 1000.0);
        add_shield(&mut g, d, 20.0, 1.0);
        add_shield(&mut g, d, 20.0, 2.0);
        assert_eq!(g.apply_damage(d, 30.0, DamageType::True, None), 0.0);
        let left: Vec<_> = g.unit(d).unwrap().statuses.iter().map(|s| s.kind).collect();
        assert_eq!(left, vec![StatusKind::Shield(10.0)]);
        g.advance(secs(2.0) + 1);
        assert!(g.unit(d).unwrap().statuses.is_empty());
        assert_eq!(g.apply_damage(d, 30.0, DamageType::True, None), 30.0);
    }
}
