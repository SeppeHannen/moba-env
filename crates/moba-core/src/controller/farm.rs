//! `Farm` and `Push`: last hits, wave clearing, and sieges along a lane, out of reach
//! of enemy towers without minion cover.

use super::{chase, engage, is_tower, nearest, stop, target_or_nearest};
use crate::combat::{ProjectileKind, attack_timing, basic_attack_damage, damage_after_mods};
use crate::game::Game;
use crate::map::{CELL, MapData, StructureKind};
use crate::math::Vec2;
use crate::stats::DamageType;
use crate::structures;
use crate::ties;
use crate::types::{DT, Lane, Team, Tick, UnitId, secs};
use crate::unit::{Unit, UnitKind};
use std::sync::Arc;

/// Distance along `lane` (a polyline) to its point nearest `p`.
fn along(lane: &[Vec2], p: Vec2) -> f32 {
    let (mut best, mut best_d, mut walked) = (0.0, f32::INFINITY, 0.0);
    for w in lane.windows(2) {
        let seg = w[1] - w[0];
        let len = seg.length();
        let t = if len > 0.0 {
            ((p - w[0]).dot(seg) / (len * len)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let d = (w[0] + seg * t).distance_sq(p);
        if d < best_d {
            (best, best_d) = (walked + t * len, d);
        }
        walked += len;
    }
    best
}

/// The point `s` along `lane`, clamped to its ends.
fn lane_point(lane: &[Vec2], s: f32) -> Vec2 {
    let mut left = s.max(0.0);
    for w in lane.windows(2) {
        let len = w[0].distance(w[1]);
        if left <= len {
            return w[0].move_towards(w[1], left);
        }
        left -= len;
    }
    lane.last().copied().unwrap_or(Vec2::ZERO)
}

/// A standing enemy tower as a farming champion sees it.
struct TowerThreat {
    pos: Vec2,
    /// Centre distance within which it can shoot the champion.
    reach: f32,
    /// Distance from the tower to the nearest allied minion that would survive its next
    /// shot (`INFINITY` if none).
    cover: f32,
}

impl TowerThreat {
    /// Whether the champion standing at `p` could draw this tower's fire: inside its
    /// range with no allied minion (that would survive the next shot) closer to it.
    fn threatens(&self, p: Vec2) -> bool {
        let d = self.pos.distance(p);
        d <= self.reach && self.cover >= d
    }
}

/// What `Farm` and `Push` work from on one tick.
struct Front {
    map: Arc<MapData>,
    team: Team,
    lane: Lane,
    towers: Vec<TowerThreat>,
    /// While allied minions walk the lane: how far along it the one nearest the enemy
    /// base is. The champion attacks only from spots no farther along.
    frontline: Option<f32>,
    /// Where the champion waits when it has nothing to hit.
    spot: Vec2,
}

impl Front {
    /// The frontline is the allied minion of the lane nearest the enemy base, else the
    /// lane's outermost standing allied tower, else the lane's start. The waiting spot
    /// is halfway between `farm_stand_min` and `farm_stand_max` behind it along the
    /// lane, stepped back until no tower threatens it.
    fn new(game: &Game, i: usize, team: Team, lane: Lane) -> Front {
        let me = &game.units[i];
        let balance = game.balance();
        let b = &balance.controller;
        let map = Arc::clone(&game.map);
        let pts = &map.lanes[team.index()][lane.index()];
        let minions: Vec<&Unit> = game
            .units
            .iter()
            .filter(|u| {
                u.team == Some(team) && u.can_act() && matches!(u.kind, UnitKind::Minion(_))
            })
            .collect();
        let tower_shot = |t: &Unit, m: &Unit| {
            let UnitKind::Minion(state) = &m.kind else {
                return 0.0;
            };
            let frac = balance.structures.tower_minion_damage_frac[state.kind.index()];
            damage_after_mods(
                game,
                Some(team),
                Some(t),
                m,
                frac * m.stats.max_hp,
                DamageType::Physical,
            )
        };
        let towers = game
            .units
            .iter()
            .filter(|t| t.team == Some(team.other()) && t.can_act() && is_tower(t))
            .map(|t| {
                let reach = t.stats.attack_range + t.radius + me.radius;
                let cover = minions
                    .iter()
                    .filter(|m| t.in_range(m, t.stats.attack_range) && m.hp > tower_shot(t, m))
                    .map(|m| m.pos.distance(t.pos))
                    .fold(f32::INFINITY, f32::min);
                TowerThreat {
                    pos: t.pos,
                    reach,
                    cover,
                }
            })
            .collect();
        let in_lane = |u: &&&Unit| matches!(&u.kind, UnitKind::Minion(m) if m.lane == lane);
        let frontline =
            (minions.iter().filter(in_lane).map(|m| along(pts, m.pos))).reduce(f32::max);
        let lane_tower = |u: &&Unit| {
            u.team == Some(team)
                && u.alive
                && matches!(&u.kind, UnitKind::Structure(s)
                    if matches!(s.kind, StructureKind::Tower { lane: l, .. } if l == lane))
        };
        let front_at = frontline
            .or_else(|| {
                (game
                    .units
                    .iter()
                    .filter(lane_tower)
                    .map(|t| along(pts, t.pos)))
                .reduce(f32::max)
            })
            .unwrap_or(0.0);
        let mut front = Front {
            map: Arc::clone(&map),
            team,
            lane,
            towers,
            frontline,
            spot: Vec2::ZERO,
        };
        let mut s = front_at - (b.farm_stand_min + b.farm_stand_max) / 2.0;
        while s > 0.0 && !front.safe(lane_point(pts, s)) {
            s -= CELL;
        }
        front.spot = lane_point(pts, s);
        front
    }

    fn lane(&self) -> &[Vec2] {
        &self.map.lanes[self.team.index()][self.lane.index()]
    }

    /// Whether no enemy tower threatens `p` (see `TowerThreat::threatens`).
    fn safe(&self, p: Vec2) -> bool {
        self.towers.iter().all(|t| !t.threatens(p))
    }

    /// Whether the champion may attack from `p`: it is safe, and no farther along the
    /// lane than the frontline while allied minions walk it.
    fn allows(&self, p: Vec2) -> bool {
        self.safe(p) && self.frontline.is_none_or(|f| along(self.lane(), p) <= f)
    }
}

/// `Push` attacks the nearest vulnerable enemy structure it can reach within the
/// last-hit horizon from a spot `allows` permits. Inside a tower's range that takes
/// an allied minion closer to the tower, able to take its next shot (see
/// `TowerThreat`); barracks and cores do not shoot.
fn siege_target(game: &Game, i: usize, allows: impl Fn(Vec2) -> bool) -> Option<UnitId> {
    let me = &game.units[i];
    let team = me.team?;
    let reach = me.stats.attack_range + walk_reach(game, me);
    let candidates = game.units.iter().filter(|s| {
        s.team == Some(team.other())
            && matches!(s.kind, UnitKind::Structure(_))
            && structures::is_vulnerable(game, s.id)
            && me.in_range(s, reach)
            && allows(attack_spot(me, s))
    });
    nearest(team, me.pos, candidates).map(|s| s.id)
}

/// Whether `m` is a living enemy minion of `team` that `team` sees.
fn is_visible_enemy_minion(team: Team, m: &Unit) -> bool {
    m.team == Some(team.other())
        && m.can_act()
        && m.visible_to[team.index()]
        && matches!(m.kind, UnitKind::Minion(_))
}

/// How far `me` walks within the last-hit horizon.
fn walk_reach(game: &Game, me: &Unit) -> f32 {
    me.stats.move_speed * game.balance().controller.last_hit_horizon_secs
}

/// Where `me` would stand to attack `t`: where it is if `t` is in range, else the
/// nearest point in range on the line between them.
fn attack_spot(me: &Unit, t: &Unit) -> Vec2 {
    let reach = me.stats.attack_range + me.radius + t.radius;
    if me.pos.distance(t.pos) <= reach {
        me.pos
    } else {
        t.pos + (me.pos - t.pos).normalized() * reach
    }
}

/// Ticks a projectile at `speed` from `dist` (centre to centre) takes to strike a
/// unit of `radius`, counted from the combat phase after it is launched; `Tick::MAX`
/// (never) for one that does not move, so sums with it saturate.
fn flight_ticks(dist: f32, radius: f32, speed: f32) -> Tick {
    let step = speed * DT;
    if step <= 0.0 {
        return Tick::MAX;
    }
    ((dist - radius) / step).ceil().max(1.0) as Tick
}

/// How `last_hit` ranks a candidate: start tick, then death tick, then `LastHit::tie`.
type LastHitKey = (Tick, Tick, [u32; 4]);

/// A minion `Farm` may last-hit, as the champion plans it.
struct LastHit {
    id: UnitId,
    hp: f32,
    /// What the champion's basic attack deals it.
    damage: f32,
    /// Earliest tick (from now) the champion can start an attack on it.
    ready: Tick,
    /// Ticks from the start of that attack until it lands.
    flight: Tick,
    /// Its last tie-break, `ties::side_key` for the champion's team.
    tie: [u32; 4],
}

/// The last hit `Farm` and `Push` go for and the tick (from now) its attack should start:
/// a visible enemy minion that the champion can reach within the last-hit horizon,
/// attack from a spot `allows` permits, and land on after the damage expected before
/// then has brought it within one basic attack, yet no later than that damage kills
/// it. The expected damage is what is already flying at it (projectiles), windups
/// under way and the next attacks of the minions on it, and the shots of the tower
/// on it; champions' windups are left out, since a champion earlier in this phase may
/// have just started one. The soonest start wins, then the minion about to die
/// first, then ties are broken as the champion's team sees the map (see
/// `ties::side_key`).
fn last_hit(game: &Game, i: usize, allows: impl Fn(Vec2) -> bool) -> Option<(UnitId, Tick)> {
    let me = &game.units[i];
    let team = me.team?;
    let (windup, speed) = attack_timing(game, me)?;
    let now = game.tick;
    let horizon = secs(game.balance().controller.last_hit_horizon_secs);
    let step = me.stats.move_speed * DT;
    let cooldown = me.attack.next_attack_at.saturating_sub(now);
    let mut targets: Vec<LastHit> = game
        .units
        .iter()
        .filter(|m| is_visible_enemy_minion(team, m))
        .filter_map(|m| {
            let edge = m.pos.distance(me.pos) - me.radius - m.radius;
            let gap = (edge - me.stats.attack_range).max(0.0);
            let walk = if step > 0.0 {
                (gap / step).ceil() as Tick
            } else {
                Tick::MAX
            };
            if walk > horizon || !allows(attack_spot(me, m)) {
                return None;
            }
            let dist = attack_spot(me, m).distance(m.pos);
            Some(LastHit {
                id: m.id,
                hp: m.hp,
                damage: damage_after_mods(
                    game,
                    Some(team),
                    Some(me),
                    m,
                    basic_attack_damage(me),
                    DamageType::Physical,
                ),
                ready: walk.max(cooldown),
                flight: windup
                    .saturating_sub(1)
                    .saturating_add(speed.map_or(0, |s| flight_ticks(dist, m.radius, s))),
                tie: ties::side_key(team, m),
            })
        })
        .collect();
    if targets.is_empty() {
        return None;
    }
    targets.sort_by_key(|t| t.id);
    let events = incoming(game, team, &targets, horizon);
    let mut best: Option<(LastHitKey, UnitId)> = None;
    for (k, t) in targets.iter().enumerate() {
        // Hits landing on the same tick as the champion's may land before or after
        // it, so only earlier ticks' damage counts as landed first: the attack must
        // land after the damage that brings the minion within one attack, and no
        // later than the damage that kills it.
        let (mut taken, mut first_land, mut dead_at) = (0.0, (t.hp <= t.damage).then_some(0), None);
        for &(_, at, damage) in events.iter().filter(|e| e.0 == k) {
            taken += damage;
            if first_land.is_none() && t.hp - taken <= t.damage {
                first_land = Some(at.saturating_add(1));
            }
            if t.hp - taken <= 0.0 {
                dead_at = Some(at);
                break;
            }
        }
        let Some(first_land) = first_land else {
            continue;
        };
        let start = t.ready.max(first_land.saturating_sub(t.flight));
        let dead_at = dead_at.unwrap_or(Tick::MAX);
        if start > horizon || start.saturating_add(t.flight) > dead_at {
            continue;
        }
        let key = (start, dead_at, t.tie);
        if best.is_none_or(|(b, _)| key < b) {
            best = Some((key, t.id));
        }
    }
    best.map(|((start, ..), id)| (id, start))
}

/// Damage `team` expects to land on each of `targets` (sorted by id) within `horizon`
/// ticks, as (index into `targets`, ticks from now, damage after modifiers as `team`
/// can tell them), sorted by target, then time. See `last_hit` for what counts.
fn incoming(
    game: &Game,
    team: Team,
    targets: &[LastHit],
    horizon: Tick,
) -> Vec<(usize, Tick, f32)> {
    let now = game.tick;
    let index = |id: UnitId| targets.binary_search_by_key(&id, |t| t.id).ok();
    let mut events = Vec::new();
    for p in &game.projectiles {
        let ProjectileKind::Homing {
            target,
            damage,
            dtype,
            ..
        } = &p.kind
        else {
            continue;
        };
        let (Some(k), Some(t)) = (index(*target), game.unit(*target)) else {
            continue;
        };
        let at = flight_ticks(p.pos.distance(t.pos), t.radius, p.speed) - 1;
        let source = game.unit(p.owner);
        let damage = damage_after_mods(game, Some(team), source, t, *damage, *dtype);
        events.push((k, at, damage));
    }
    let b = &game.balance().structures;
    for u in &game.units {
        if !u.can_act() {
            continue;
        }
        match &u.kind {
            UnitKind::Minion(_) => {
                let Some((k, t)) = u
                    .attack
                    .target
                    .and_then(|id| Some((index(id)?, game.unit(id)?)))
                else {
                    continue;
                };
                let Some((windup, speed)) = attack_timing(game, u) else {
                    continue;
                };
                let damage = damage_after_mods(
                    game,
                    Some(team),
                    Some(u),
                    t,
                    basic_attack_damage(u),
                    DamageType::Physical,
                );
                let flight = speed.map_or(0, |s| flight_ticks(u.pos.distance(t.pos), t.radius, s));
                let period = secs(1.0 / u.stats.attack_speed).max(1);
                // The windup under way, then the next attacks.
                let mut start = match u.attack.windup_done_at {
                    Some(done) => {
                        let at = (done - 1).saturating_sub(now).saturating_add(flight);
                        events.push((k, at, damage));
                        u.attack.next_attack_at
                    }
                    None => u.attack.next_attack_at.max(now),
                };
                if u.is_stunned() {
                    continue;
                }
                loop {
                    let at = (start - now)
                        .saturating_add(windup.saturating_sub(1))
                        .saturating_add(flight);
                    if at > horizon {
                        break;
                    }
                    events.push((k, at, damage));
                    start += period;
                }
            }
            UnitKind::Structure(s) => {
                let Some((k, t)) = s
                    .last_target
                    .and_then(|id| Some((index(id)?, game.unit(id)?)))
                else {
                    continue;
                };
                let UnitKind::Minion(m) = &t.kind else {
                    continue;
                };
                let shot = b.tower_minion_damage_frac[m.kind.index()] * t.stats.max_hp;
                let damage =
                    damage_after_mods(game, Some(team), Some(u), t, shot, DamageType::Physical);
                let flight =
                    flight_ticks(u.pos.distance(t.pos), t.radius, b.tower_projectile_speed) - 1;
                let period = secs(1.0 / u.stats.attack_speed).max(1);
                let mut fire = u.attack.next_attack_at.saturating_sub(now);
                while fire.saturating_add(flight) <= horizon {
                    events.push((k, fire + flight, damage));
                    fire += period;
                }
            }
            _ => {}
        }
    }
    events.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    events
}

/// `Push` clears the wave: the enemy minion it attacks between last hits is its
/// current attack target while that is a visible enemy minion, else the nearest, among
/// those it can reach within the last-hit horizon and attack from a spot `allows`
/// permits.
fn wave_target(game: &Game, i: usize, allows: impl Fn(Vec2) -> bool) -> Option<UnitId> {
    let me = &game.units[i];
    let team = me.team?;
    let reach = me.stats.attack_range + walk_reach(game, me);
    let ok = |m: &Unit| {
        is_visible_enemy_minion(team, m) && me.in_range(m, reach) && allows(attack_spot(me, m))
    };
    target_or_nearest(game, me, ok)
}

/// Walks toward `spot` along the lane: straight when the line is clear, otherwise
/// through the lane's bends when the next one is in sight, and only failing that
/// along a planned path (see `chase`). Lanes are open ground, so a champion on its
/// lane never plans a path.
fn approach(game: &mut Game, i: usize, lane: &[Vec2], spot: Vec2) {
    let u = &game.units[i];
    let grid = &game.map.grid;
    if grid.line_of_sight(u.pos, spot) {
        chase(game, i, spot);
        return;
    }
    let (from, to) = (along(lane, u.pos), along(lane, spot));
    let mut bends = Vec::new();
    let mut walked = 0.0;
    for w in lane.windows(2) {
        walked += w[0].distance(w[1]);
        if walked > from.min(to) && walked < from.max(to) {
            bends.push(w[1]);
        }
    }
    if to < from {
        bends.reverse();
    }
    if bends.first().is_some_and(|&b| grid.line_of_sight(u.pos, b)) {
        bends.push(spot);
        let u = &mut game.units[i];
        u.path = bends;
        u.path_goal = None;
    } else {
        chase(game, i, spot);
    }
}

/// `Farm` and `Push`. The champion first leaves the reach of any enemy tower that
/// threatens it (see `TowerThreat`), cancelling a windup if need be, and otherwise
/// lets a windup under way land. Then it walks into range of the last hit `last_hit`
/// picks, or attacks when its attack should start. Before that moment `Farm` waits in
/// range, while `Push` keeps the wave moving: it attacks the wave (see `wave_target`),
/// else structures (see `siege_target`). With nothing to do, it waits between
/// `farm_stand_min` and `farm_stand_max` behind the lane's frontline (see
/// `Front::new`). It attacks only from spots `Front::allows`, and never retreats from
/// champions.
pub(super) fn farm(game: &mut Game, i: usize, lane: Lane, push: bool) {
    let Some(team) = game.units[i].team else {
        return;
    };
    let front = Front::new(game, i, team, lane);
    let me = &game.units[i];
    if !front.safe(me.pos) {
        let now = game.tick;
        game.units[i].attack.cancel(now);
        approach(game, i, front.lane(), front.spot);
        return;
    }
    if me.attack.windup_done_at.is_some() {
        return;
    }
    let allows = |p| front.allows(p);
    let hit = last_hit(game, i, allows);
    if let Some((m, start)) = hit {
        let t = game.unit(m).expect("last-hit targets are units");
        if !me.in_range(t, me.stats.attack_range) {
            let to = t.pos;
            chase(game, i, to);
            return;
        }
        if start == 0 {
            engage(game, i, m);
            return;
        }
    }
    let target = push
        .then(|| wave_target(game, i, allows).or_else(|| siege_target(game, i, allows)))
        .flatten();
    let b = &game.balance().controller;
    if let Some(t) = target {
        engage(game, i, t);
    } else if hit.is_some()
        || me.pos.distance(front.spot) <= (b.farm_stand_max - b.farm_stand_min) / 2.0
    {
        stop(game, i);
    } else {
        approach(game, i, front.lane(), front.spot);
    }
}
