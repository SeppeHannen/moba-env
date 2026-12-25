//! Effect primitives that abilities are built from: dashes, teleports, line
//! projectiles (`combat::ProjectileKind::Line`), zones, statuses, shields, and heals.
//!
//! Casts resolve in two steps (see `champions::resolve_casts`): first every cast
//! works out its `Effect`s from the same state, reading the game and changing
//! nothing; then all of them apply. No cast sees what another did, so a caster that
//! teleports is still where it started for every other cast of that tick.
//!
//! Casts deal no damage while they resolve. Damage reaches its targets in the combat
//! phase, through projectiles, zones, dash strikes, and hits queued in
//! `Game::pending_hits`, and every hit of a tick is chosen from the same state before
//! any of them lands. Every dash of a tick likewise moves from the same state. So
//! neither the order casts were issued in nor unit id order favors a side, and a tie
//! that must be broken goes to `ties::pick`. Kits keep it that way: an
//! instant hit on a unit is an `Effect::Hit`, an instant hit on an area is a zone
//! with a single pulse.

use crate::combat::{Hit, OnHit, Projectile};
use crate::game::Game;
use crate::math::Vec2;
use crate::stats::{DamageType, StatMods};
use crate::ties::{self, Site};
use crate::types::{DT, Team, Tick, UnitId, secs};
use crate::unit::{Status, StatusKind, Unit};

/// One change a resolving cast makes, worked out from the state at the start of
/// resolution.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Effect {
    Projectile(Projectile),
    Zone(Zone),
    /// Lands in this tick's combat phase.
    Hit(Hit),
    /// See `apply_status`.
    Status {
        target: UnitId,
        kind: StatusKind,
        secs: f32,
        source: Option<UnitId>,
    },
    /// See `add_shield`.
    Shield {
        target: UnitId,
        amount: f32,
        secs: f32,
    },
    Heal {
        target: UnitId,
        amount: f32,
    },
    /// Heals one of `among`, which are tied for the heal: the one `ties::pick` chooses
    /// as the effect applies, or no one when `among` is empty. `healer`, the champion
    /// casting the heal, is the unit the tie is broken for (`ties::pick`'s `context`).
    HealOneOf {
        healer: UnitId,
        among: Vec<UnitId>,
        amount: f32,
    },
    /// See `start_dash`.
    Dash {
        unit: UnitId,
        dash: Dash,
    },
    /// See `teleport`.
    Teleport {
        unit: UnitId,
        to: Vec2,
    },
}

/// Applies the effects of the casts resolving this tick. All of them were worked out
/// before any applies, so none depends on another.
pub(crate) fn apply_effects(game: &mut Game, effects: Vec<Effect>) {
    for e in effects {
        match e {
            Effect::Projectile(p) => game.projectiles.push(p),
            Effect::Zone(z) => game.zones.push(z),
            Effect::Hit(h) => game.pending_hits.push(h),
            Effect::Status {
                target,
                kind,
                secs,
                source,
            } => apply_status(game, target, kind, secs, source),
            Effect::Shield {
                target,
                amount,
                secs,
            } => add_shield(game, target, amount, secs),
            Effect::Heal { target, amount } => game.heal(target, amount),
            Effect::HealOneOf {
                healer,
                among,
                amount,
            } => {
                if !among.is_empty() {
                    let target = ties::pick(game, Site::HealTarget, healer, &among);
                    game.heal(target, amount);
                }
            }
            Effect::Dash { unit, dash } => start_dash(game, unit, dash),
            Effect::Teleport { unit, to } => teleport(game, unit, to),
        }
    }
}

/// A unit moving at a fixed speed, straight to a point or after a unit. A dashing
/// unit cannot attack, cast, or carry out its standing order until the dash ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Dash {
    pub dest: DashDest,
    pub speed: f32,
    /// Lands on the unit the dash ends on, if it ends on one; `None` for a dash that
    /// only moves.
    pub strike: Option<Strike>,
}

/// Where a dash goes.
#[derive(Clone, Debug, PartialEq)]
pub enum DashDest {
    /// Straight to `to`, which `start_dash` pulls back short of the first wall on the
    /// way. With `stop_at`, the dash ends early on the first unit it allows that the
    /// dasher's body touches.
    Point { to: Vec2, stop_at: Option<LineHits> },
    /// After a unit: each tick toward wherever it stands, ending when the two touch.
    /// Ends where it is, with no strike, once the target dies or can no longer be
    /// targeted, or when a wall is in the way.
    Unit(UnitId),
}

/// Damage a dash deals to the unit it ends on, worked out on contact.
#[derive(Clone, Debug, PartialEq)]
pub struct Strike {
    pub cast: Option<crate::abilities::CastOrigin>,
    pub damage: f32,
    /// Extra damage per point of HP the target is missing on contact.
    pub missing_hp_ratio: f32,
    pub dtype: DamageType,
    pub on_hit: OnHit,
}

/// Which units stop a line projectile or a dash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineHits {
    /// The first enemy or neutral champion, minion, or monster.
    FirstEnemy,
    /// The first enemy champion; passes through everything else.
    FirstEnemyChampion,
}

/// The ground a zone covers. A unit is inside when its circle touches the area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Area {
    Circle {
        center: Vec2,
        radius: f32,
    },
    /// Starts at `from` and runs `length` along `dir` (a unit vector), `width` across
    /// and centred on that line. A zero `dir` has no extent and touches nothing.
    Rect {
        from: Vec2,
        dir: Vec2,
        length: f32,
        width: f32,
    },
}

impl Area {
    /// Whether a circle at `pos` with `radius` touches the area.
    pub fn touches(&self, pos: Vec2, radius: f32) -> bool {
        match *self {
            Area::Circle { center, radius: r } => pos.distance(center) <= r + radius,
            Area::Rect { dir, .. } if dir == Vec2::ZERO => false,
            Area::Rect {
                from,
                dir,
                length,
                width,
            } => {
                let d = pos - from;
                let along = d.dot(dir);
                let across = (d.y * dir.x - d.x * dir.y).abs();
                let out_along = (-along).max(along - length).max(0.0);
                let out_across = (across - width / 2.0).max(0.0);
                out_along * out_along + out_across * out_across <= radius * radius
            }
        }
    }
}

/// An area on the ground that pulses at `next_pulse` and then every `pulse_every`
/// ticks, while `starts_at <= tick < ends_at`.
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub cast: Option<crate::abilities::CastOrigin>,
    pub team: Team,
    pub area: Area,
    pub starts_at: Tick,
    pub ends_at: Tick,
    pub pulse_every: Tick,
    pub next_pulse: Tick,
    pub effect: ZoneEffect,
    pub source: UnitId,
    /// A circle that stays centred on `source`; the zone ends once its source
    /// cannot act.
    pub follows_source: bool,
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

/// Starts a dash of `unit`, pulling a point dash back short of the first wall on the
/// way. Cancels any windup and the current path; the controller plans a new path
/// once the dash is over.
pub(crate) fn start_dash(game: &mut Game, unit: UnitId, mut dash: Dash) {
    let Some(i) = game.index_of(unit) else {
        return;
    };
    if let DashDest::Point { to, .. } = &mut dash.dest {
        *to = game.map.grid.advance_until_wall(game.units[i].pos, *to);
    }
    let now = game.tick;
    let u = &mut game.units[i];
    u.attack.cancel(now);
    u.path.clear();
    u.path_goal = None;
    u.repath_at = now;
    u.dash = Some(dash);
}

/// Where a dashing unit gets to this tick.
struct DashStep {
    index: usize,
    pos: Vec2,
    ends: bool,
    /// The units the dash ends on: one, or several tied for first touched.
    struck: Vec<UnitId>,
}

/// Movement phase: dashing units that can act move along their dashes, every step
/// worked out from where all units stand as the phase starts. A dash that ends on a
/// unit queues its strike for this tick's combat phase. Roots and stuns do not stop
/// a dash under way.
pub(crate) fn advance_dashes(game: &mut Game) {
    let steps: Vec<DashStep> = (0..game.units.len())
        .filter_map(|i| dash_step(game, i))
        .collect();
    for step in steps {
        let u = &mut game.units[step.index];
        u.pos = step.pos;
        if !step.ends {
            continue;
        }
        let source = u.id;
        let strike = u.dash.take().and_then(|d| d.strike);
        let (Some(strike), false) = (strike, step.struck.is_empty()) else {
            continue;
        };
        let target = ties::pick(game, Site::DashStrike, source, &step.struck);
        let missing = game.unit(target).map_or(0.0, |t| t.stats.max_hp - t.hp);
        game.pending_hits.push(Hit {
            cast: strike.cast,
            source,
            target,
            damage: strike.damage + strike.missing_hp_ratio * missing,
            dtype: strike.dtype,
            on_hit: strike.on_hit,
        });
    }
}

fn dash_step(game: &Game, index: usize) -> Option<DashStep> {
    let u = &game.units[index];
    let dash = u.dash.as_ref().filter(|_| u.can_act())?;
    let step = if dash.speed > 0.0 {
        dash.speed * DT
    } else {
        f32::INFINITY
    };
    let end = |pos: Vec2, struck: Vec<UnitId>| DashStep {
        index,
        pos,
        ends: true,
        struck,
    };
    match dash.dest {
        DashDest::Point { to, stop_at } => {
            let next = u.pos.move_towards(to, step);
            if let Some(hits) = stop_at
                && let Some((along, struck)) =
                    first_touched(game, u.team, u.pos, next, 2.0 * u.radius, hits)
            {
                return Some(end(u.pos.move_towards(next, along.max(0.0)), struck));
            }
            if next == to {
                return Some(end(next, Vec::new()));
            }
            Some(DashStep {
                index,
                pos: next,
                ends: false,
                struck: Vec::new(),
            })
        }
        DashDest::Unit(target) => {
            let Some(t) = game
                .unit(target)
                .filter(|t| t.can_act() && t.ability_targetable())
            else {
                return Some(end(u.pos, Vec::new()));
            };
            let gap = (u.pos.distance(t.pos) - u.radius - t.radius).max(0.0);
            let next = u.pos.move_towards(t.pos, step.min(gap));
            let short = game.map.grid.advance_until_wall(u.pos, next);
            if short != next {
                return Some(end(short, Vec::new()));
            }
            if step >= gap {
                return Some(end(next, vec![target]));
            }
            Some(DashStep {
                index,
                pos: next,
                ends: false,
                struck: Vec::new(),
            })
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

/// The units a body of `team` sweeping from `a` to `b` touches first, and how far
/// along the way it touches them (negative if they already overlap at `a`).
/// Candidates are living enemy or neutral units that `hits` allows and whose
/// distance to the segment is at most `width / 2` plus their radius. More than one
/// only on an exact tie.
fn first_touched(
    game: &Game,
    team: Option<Team>,
    a: Vec2,
    b: Vec2,
    width: f32,
    hits: LineHits,
) -> Option<(f32, Vec<UnitId>)> {
    let dir = (b - a).normalized();
    let mut first: Option<(f32, Vec<UnitId>)> = None;
    let candidates = game
        .units
        .iter()
        .filter(|u| u.can_act() && u.team != team && u.ability_targetable())
        .filter(|u| match hits {
            LineHits::FirstEnemy => true,
            LineHits::FirstEnemyChampion => u.champion().is_some(),
        });
    for u in candidates {
        let reach = width / 2.0 + u.radius;
        if u.pos.distance_to_segment(a, b) > reach {
            continue;
        }
        let along = (u.pos - a).dot(dir);
        let off_sq = (u.pos - a).length_sq() - along * along;
        let at = along - (reach * reach - off_sq).max(0.0).sqrt();
        match &mut first {
            Some((best, ids)) if at == *best => ids.push(u.id),
            Some((best, _)) if at > *best => {}
            _ => first = Some((at, vec![u.id])),
        }
    }
    first
}

/// The unit a line projectile of `caster`, on `team`, flying from `a` to `b` strikes:
/// the first it touches (see `first_touched`), a tie going to `ties::pick`.
pub(crate) fn line_contact(
    game: &Game,
    caster: UnitId,
    team: Team,
    a: Vec2,
    b: Vec2,
    width: f32,
    hits: LineHits,
) -> Option<UnitId> {
    let (_, tied) = first_touched(game, Some(team), a, b, width, hits)?;
    Some(ties::pick(game, Site::LineContact, caster, &tied))
}

/// Combat phase: zones whose pulse is due pulse. Heals land at once; damage is
/// returned as hits, chosen before any damage of this phase lands.
pub(crate) fn advance_zones(game: &mut Game) -> Vec<Hit> {
    let now = game.tick;
    let mut hits = Vec::new();
    for zi in 0..game.zones.len() {
        if game.zones[zi].follows_source && !follow_source(game, zi) {
            continue;
        }
        let z = game.zones[zi].clone();
        if now < z.starts_at || now < z.next_pulse || now >= z.ends_at {
            continue;
        }
        let inside: Vec<UnitId> = game
            .units
            .iter()
            .filter(|u| u.can_act() && z.area.touches(u.pos, u.radius))
            .filter(|u| affects(&z.effect, z.team, u))
            .map(|u| u.id)
            .collect();
        match z.effect {
            ZoneEffect::Damage {
                amount,
                dtype,
                on_hit,
            } => hits.extend(inside.into_iter().map(|target| Hit {
                cast: z.cast,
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

/// Centres a zone that follows its source on it, or ends the zone (now, before it
/// pulses) when the source cannot act; returns whether the zone goes on.
fn follow_source(game: &mut Game, zi: usize) -> bool {
    let now = game.tick;
    let source = game.unit(game.zones[zi].source);
    let at = source.filter(|u| u.can_act()).map(|u| u.pos);
    let z = &mut game.zones[zi];
    match (at, &mut z.area) {
        (Some(pos), Area::Circle { center, .. }) => {
            *center = pos;
            true
        }
        (Some(_), Area::Rect { .. }) => true,
        (None, _) => {
            z.ends_at = now;
            false
        }
    }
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

/// Adds a status to a living unit (not to a resetting monster, which is
/// invulnerable). A status identical in kind and source is refreshed (it keeps the
/// later expiry) rather than stacked.
pub(crate) fn push_status(
    game: &mut Game,
    target: UnitId,
    kind: StatusKind,
    expires_at: Tick,
    source: Option<UnitId>,
) {
    let now = game.tick;
    let Some(u) = game
        .unit_mut(target)
        .filter(|u| u.alive && !crate::jungle::is_invulnerable(u))
    else {
        return;
    };
    if matches!(kind, StatusKind::Airborne { .. }) {
        u.dash = None;
        u.attack.cancel(now);
        u.path_goal = None;
        if let Some(champion) = u.champion_mut() {
            champion.recall_done_at = None;
        }
    }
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
/// like `apply_status`. Shields stack; damage drains the soonest-expiring first.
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
    use crate::game::GameConfig;
    use crate::orders::{Command, StandingOrder};
    use crate::testkit::*;
    use crate::types::Seat;

    /// Walkable, west of a wall block in Blue's west jungle that spans x 2450 to 3150.
    fn west_of_block(g: &Game) -> Vec2 {
        let p = Vec2::new(2150.0, 5800.0);
        let grid = &g.map.grid;
        assert!(grid.is_walkable(p) && !grid.is_walkable(p + east(400.0)));
        assert!(grid.is_walkable(p + east(1150.0)));
        p
    }

    fn line(g: &mut Game, owner: Seat, from: Vec2, hits: LineHits, damage: f32) {
        let owner_id = g.champion_id(owner);
        g.projectiles.push(Projectile {
            owner: owner_id,
            team: owner.team(),
            pos: from,
            speed: 1600.0,
            kind: ProjectileKind::Line {
                cast: None,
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

    fn dash_to(to: Vec2, speed: f32) -> Dash {
        Dash {
            dest: DashDest::Point { to, stop_at: None },
            speed,
            strike: None,
        }
    }

    fn strike(damage: f32, on_hit: OnHit) -> Option<Strike> {
        Some(Strike {
            cast: None,
            damage,
            missing_hp_ratio: 0.0,
            dtype: DamageType::True,
            on_hit,
        })
    }

    /// Ticks until `id`'s dash is over; returns the tick it ended on.
    fn finish_dash(g: &mut Game, id: UnitId) -> Tick {
        for _ in 0..100 {
            g.tick();
            if g.unit(id).unwrap().dash.is_none() {
                return g.tick - 1;
            }
        }
        panic!("the dash never ended");
    }

    /// A Blue zone pulsing at ticks 5, 15, and 25.
    fn zone(g: &Game, center: Vec2, radius: f32, effect: ZoneEffect) -> Zone {
        Zone {
            cast: None,
            team: Team::Blue,
            area: Area::Circle { center, radius },
            starts_at: 5,
            ends_at: 35,
            pulse_every: 10,
            next_pulse: 5,
            effect,
            source: z_source(g),
            follows_source: false,
        }
    }

    #[test]
    fn dash_moves_at_speed_and_stops_at_walls() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        let id = g.champion_id(Seat(0));
        start_dash(&mut g, id, dash_to(p + east(400.0), 800.0));
        g.advance(5);
        assert_eq!(g.unit(id).unwrap().pos, p + east(200.0));
        assert!(g.unit(id).unwrap().dash.is_some());
        g.advance(5);
        assert_eq!(g.unit(id).unwrap().pos, p + east(400.0));
        assert!(g.unit(id).unwrap().dash.is_none());

        let west = west_of_block(&g);
        place(&mut g, Seat(0), west);
        start_dash(&mut g, id, dash_to(west + east(600.0), 800.0));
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
        start_dash(&mut g, id, dash_to(p - east(300.0), 600.0));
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
    fn point_dash_stops_on_the_first_enemy_champion_touched() {
        let mut g = sandbox();
        let p = open_point(0) - east(200.0);
        place(&mut g, Seat(0), p);
        let id = g.champion_id(Seat(0));
        let minion = spawn_dummy(&mut g, Some(Team::Red), p + east(100.0), 1000.0);
        place(&mut g, Seat(1), p + east(170.0));
        place(&mut g, Seat(5), p + east(300.0));
        place(&mut g, Seat(6), p + east(400.0));
        let ids = [1, 5, 6].map(|s| g.champion_id(Seat(s)));
        let full = ids.map(|c| hp(&g, c));
        let stun = OnHit::Status {
            kind: StatusKind::Stun,
            secs: 0.75,
        };
        let charge = Dash {
            dest: DashDest::Point {
                to: p + east(450.0),
                stop_at: Some(LineHits::FirstEnemyChampion),
            },
            speed: 1200.0,
            strike: strike(50.0, stun),
        };
        start_dash(&mut g, id, charge);
        finish_dash(&mut g, id);
        // Stops where its body first touches Red's champion, passing the minion and the ally.
        let r = g.balance().combat.champion_radius;
        let at = g.unit(id).unwrap().pos;
        assert!(at.distance(p + east(300.0 - 2.0 * r)) < 1e-3, "{at:?}");
        assert_eq!(hp(&g, minion), 1000.0);
        let [ally, first, behind] = ids;
        assert_eq!(hp(&g, ally), full[0]);
        assert_eq!(hp(&g, first), full[1] - 50.0);
        assert!(g.unit(first).unwrap().is_stunned());
        assert_eq!(hp(&g, behind), full[2]);
        assert!(!g.unit(behind).unwrap().is_stunned());
    }

    #[test]
    fn unit_dash_follows_its_target_and_lands_on_contact() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(1), p - east(300.0));
        let id = g.champion_id(Seat(1));
        let d = spawn_dummy(&mut g, Some(Team::Red), p + east(300.0), 1000.0);
        let slow = OnHit::Status {
            kind: StatusKind::Slow(0.5),
            secs: 1.0,
        };
        let lunge = Dash {
            dest: DashDest::Unit(d),
            speed: 1200.0,
            strike: strike(50.0, slow),
        };
        start_dash(&mut g, id, lunge);
        g.advance(3);
        assert_eq!(hp(&g, d), 1000.0);
        // The target jumps away mid-dash; the dash turns after it.
        let moved = p + Vec2::new(200.0, 300.0);
        g.unit_mut(d).unwrap().pos = moved;
        let landed = finish_dash(&mut g, id);
        let (u, t) = (g.unit(id).unwrap(), g.unit(d).unwrap());
        assert!((u.pos.distance(moved) - (u.radius + t.radius)).abs() < 1e-2);
        assert_eq!(t.hp, 950.0);
        let slow = Status {
            kind: StatusKind::Slow(0.5),
            expires_at: landed + 1 + secs(1.0),
            source: Some(id),
        };
        assert_eq!(t.statuses, vec![slow]);
    }

    #[test]
    fn unit_dash_ends_without_a_hit_if_its_target_dies_or_a_wall_intervenes() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(1), p - east(300.0));
        let id = g.champion_id(Seat(1));
        let d = spawn_dummy(&mut g, Some(Team::Red), p + east(300.0), 1000.0);
        let lunge = |target| Dash {
            dest: DashDest::Unit(target),
            speed: 1200.0,
            strike: strike(50.0, OnHit::None),
        };
        start_dash(&mut g, id, lunge(d));
        g.advance(3);
        g.apply_damage(d, 10_000.0, DamageType::True, None);
        g.tick();
        let u = g.unit(id).unwrap();
        assert_eq!((u.dash.as_ref(), u.pos), (None, p - east(120.0)));

        let west = west_of_block(&g);
        place(&mut g, Seat(1), west);
        let beyond = spawn_dummy(&mut g, Some(Team::Red), west + east(1150.0), 1000.0);
        start_dash(&mut g, id, lunge(beyond));
        finish_dash(&mut g, id);
        let at = g.unit(id).unwrap().pos;
        assert!(
            g.map.grid.is_walkable(at) && at.x > west.x && at.x < 2450.0,
            "{at:?}"
        );
        assert_eq!(hp(&g, beyond), 1000.0);
    }

    #[test]
    fn dash_strike_reads_missing_hp_on_contact() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(1), p - east(300.0));
        let id = g.champion_id(Seat(1));
        let d = spawn_dummy(&mut g, Some(Team::Red), p + east(300.0), 1000.0);
        let hunt = Dash {
            dest: DashDest::Unit(d),
            speed: 1200.0,
            strike: Some(Strike {
                cast: None,
                damage: 100.0,
                missing_hp_ratio: 0.5,
                dtype: DamageType::True,
                on_hit: OnHit::None,
            }),
        };
        start_dash(&mut g, id, hunt);
        g.advance(2);
        g.apply_damage(d, 400.0, DamageType::True, None);
        finish_dash(&mut g, id);
        assert_eq!(hp(&g, d), 600.0 - (100.0 + 0.5 * 400.0));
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
        hold_fire(&mut g, Seat(3));
        hold_fire(&mut g, Seat(7));
        let (ally, enemy) = (g.champion_id(Seat(3)), g.champion_id(Seat(7)));
        let (ally_hp, enemy_hp) = (hp(&g, ally), hp(&g, enemy));
        line(&mut g, Seat(2), p, LineHits::FirstEnemyChampion, 40.0);
        run_secs(&mut g, 1.0);
        assert_eq!((hp(&g, minion), hp(&g, neutral)), (100.0, 100.0));
        assert_eq!(hp(&g, ally), ally_hp);
        assert!((hp(&g, enemy) - (enemy_hp - 40.0)).abs() < 1.0);
    }

    #[test]
    fn contact_ties_go_either_way_across_seeds() {
        let mut struck = [false; 2];
        for seed in 0..16 {
            let mut g = Game::new(GameConfig::sandbox(seed));
            let p = open_point(0);
            let mirrored = [20.0, -20.0]
                .map(|y| spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(300.0, y), 100.0));
            line(&mut g, Seat(2), p, LineHits::FirstEnemy, 40.0);
            run_secs(&mut g, 1.0);
            let left = mirrored.map(|d| hp(&g, d));
            assert_eq!(left[0] + left[1], 160.0, "exactly one is hit");
            struck[usize::from(left[1] < 100.0)] = true;
        }
        assert_eq!(struck, [true, true], "the tie goes either way across seeds");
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
    fn rect_zone_hits_every_enemy_inside_only() {
        let mut g = sandbox();
        let c = open_point(0);
        let r = g.balance().combat.minion_radius;
        let (dir, across) = (Vec2::new(0.6, 0.8), Vec2::new(-0.8, 0.6));
        let from = c - dir * 300.0;
        let at = |along: f32, off: f32| from + dir * along + across * off;
        let inside = [
            at(300.0, 0.0),
            at(0.5 - r, 0.0),
            at(599.5 + r, 0.0),
            at(300.0, 124.5 + r),
            at(300.0, -124.5 - r),
            at(-0.6 * r, 125.0 + 0.6 * r),
        ];
        let outside = [
            at(-0.5 - r, 0.0),
            at(600.5 + r, 0.0),
            at(300.0, 125.5 + r),
            at(300.0, -125.5 - r),
            at(-0.8 * r, 125.0 + 0.8 * r),
        ];
        let spawn = |g: &mut Game, team, p| spawn_dummy(g, Some(team), p, 1000.0);
        let inside = inside.map(|p| spawn(&mut g, Team::Red, p));
        let outside = outside.map(|p| spawn(&mut g, Team::Red, p));
        let ally = spawn(&mut g, Team::Blue, c);
        let effect = ZoneEffect::Damage {
            amount: 30.0,
            dtype: DamageType::True,
            on_hit: OnHit::None,
        };
        let mut z = zone(&g, c, 0.0, effect);
        z.area = Area::Rect {
            from,
            dir,
            length: 600.0,
            width: 250.0,
        };
        g.zones.push(z);
        g.advance(6);
        assert_eq!(inside.map(|d| hp(&g, d)), [970.0; 6]);
        assert_eq!(outside.map(|d| hp(&g, d)), [1000.0; 5]);
        assert_eq!(hp(&g, ally), 1000.0);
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
    fn cast_effects_apply() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(2), p);
        place(&mut g, Seat(3), p + Vec2::new(0.0, 200.0));
        let (me, mate) = (g.champion_id(Seat(2)), g.champion_id(Seat(3)));
        let d = spawn_dummy(&mut g, Some(Team::Red), p + east(300.0), 1000.0);
        g.unit_mut(me).unwrap().hp = 100.0;
        let bolt = Projectile {
            owner: me,
            team: Team::Blue,
            pos: p,
            speed: 1000.0,
            kind: ProjectileKind::Homing {
                target: d,
                damage: 1.0,
                dtype: DamageType::True,
                on_hit: OnHit::None,
            },
        };
        let well = zone(
            &g,
            p,
            100.0,
            ZoneEffect::Heal {
                amount: 1.0,
                damage_reduction: 0.0,
            },
        );
        let hit = Hit {
            cast: None,
            source: me,
            target: d,
            damage: 10.0,
            dtype: DamageType::True,
            on_hit: OnHit::None,
        };
        let effects = vec![
            Effect::Projectile(bolt.clone()),
            Effect::Zone(well.clone()),
            Effect::Hit(hit.clone()),
            Effect::Status {
                target: d,
                kind: StatusKind::Root,
                secs: 1.0,
                source: Some(me),
            },
            Effect::Shield {
                target: me,
                amount: 30.0,
                secs: 2.0,
            },
            Effect::Heal {
                target: me,
                amount: 50.0,
            },
            Effect::Dash {
                unit: mate,
                dash: dash_to(p + Vec2::new(0.0, 400.0), 1000.0),
            },
            Effect::Teleport {
                unit: me,
                to: p - east(200.0),
            },
        ];
        apply_effects(&mut g, effects);
        assert_eq!(
            (g.projectiles.clone(), g.zones.clone()),
            (vec![bolt], vec![well])
        );
        assert_eq!(g.pending_hits, vec![hit]);
        let root = Status {
            kind: StatusKind::Root,
            expires_at: secs(1.0),
            source: Some(me),
        };
        assert_eq!(g.unit(d).unwrap().statuses, vec![root]);
        let u = g.unit(me).unwrap();
        assert_eq!((u.hp, u.pos), (150.0, p - east(200.0)));
        let shield = Status {
            kind: StatusKind::Shield(30.0),
            expires_at: secs(2.0),
            source: None,
        };
        assert_eq!(u.statuses, vec![shield]);
        assert!(g.unit(mate).unwrap().dash.is_some());
    }

    /// A heal tied among no one heals no one, rather than breaking an empty tie.
    #[test]
    fn heal_one_of_an_empty_list_heals_no_one() {
        let mut g = sandbox();
        for seat in Seat::ALL {
            let id = g.champion_id(seat);
            g.unit_mut(id).unwrap().hp = 100.0;
        }
        let before = g.state_hash();
        let heal = Effect::HealOneOf {
            healer: g.champion_id(Seat(0)),
            among: Vec::new(),
            amount: 50.0,
        };
        apply_effects(&mut g, vec![heal]);
        assert_eq!(g.state_hash(), before);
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

    #[test]
    fn zero_direction_rect_touches_nothing() {
        let c = open_point(0);
        let flat = Area::Rect {
            from: c,
            dir: Vec2::ZERO,
            length: 600.0,
            width: 250.0,
        };
        for at in [c, c + east(100.0), c + Vec2::new(5000.0, 5000.0)] {
            assert!(!flat.touches(at, 35.0), "{at:?}");
        }
    }

    #[test]
    fn following_zone_moves_with_its_source_and_ends_with_it() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(2), p);
        let near_start = spawn_dummy(&mut g, Some(Team::Red), p - east(100.0), 1000.0);
        let near_end = spawn_dummy(&mut g, Some(Team::Red), p + east(300.0), 1000.0);
        let effect = ZoneEffect::Damage {
            amount: 30.0,
            dtype: DamageType::True,
            on_hit: OnHit::None,
        };
        let mut z = zone(&g, p, 100.0, effect);
        z.follows_source = true;
        g.zones.push(z.clone());
        place(&mut g, Seat(2), p + east(200.0));
        g.advance(6);
        let Area::Circle { center, .. } = g.zones[0].area else {
            panic!("a circle");
        };
        assert_eq!(center, p + east(200.0));
        assert_eq!((hp(&g, near_start), hp(&g, near_end)), (1000.0, 970.0));
        // Once its source cannot act, the zone is gone.
        let id = g.champion_id(Seat(2));
        g.apply_damage(id, 10_000.0, DamageType::True, None);
        g.advance(10);
        assert!(g.zones.is_empty());
        assert_eq!(hp(&g, near_end), 970.0);
    }

    #[test]
    fn shields_drain_soonest_expiring_first() {
        let mut g = sandbox();
        let d = spawn_dummy(&mut g, None, open_point(0), 1000.0);
        add_shield(&mut g, d, 20.0, 2.0);
        add_shield(&mut g, d, 20.0, 1.0);
        assert_eq!(g.apply_damage(d, 30.0, DamageType::True, None), 0.0);
        let left: Vec<_> = g.unit(d).unwrap().statuses.clone();
        let later = Status {
            kind: StatusKind::Shield(10.0),
            expires_at: secs(2.0),
            source: None,
        };
        assert_eq!(left, vec![later]);
        // Among shields ending together the smaller drains first, so the result does
        // not depend on the order they were added in.
        for amounts in [[50.0, 30.0], [30.0, 50.0]] {
            let mut g = sandbox();
            let d = spawn_dummy(&mut g, None, open_point(0), 1000.0);
            for a in amounts {
                add_shield(&mut g, d, a, 1.0);
            }
            g.apply_damage(d, 40.0, DamageType::True, None);
            let kinds: Vec<_> = g.unit(d).unwrap().statuses.iter().map(|s| s.kind).collect();
            assert_eq!(kinds, vec![StatusKind::Shield(40.0)]);
        }
    }
}
