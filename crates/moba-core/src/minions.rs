//! Minion waves: the spawn schedule and composition, stats and growth, lane walking,
//! targeting with a chase leash, kill credit, and removal of dead minions.

pub(crate) mod formation;

use crate::balance::MinionBalance;
use crate::controller;
use crate::game::Game;
use crate::map::StructureKind;
use crate::math::Vec2;
use crate::stats::Stats;
use crate::ties;
use crate::types::{Lane, TICKS_PER_SEC, Team, UnitId, secs};
use crate::unit::{MinionKind, MinionState, Unit, UnitKind};
use std::sync::Arc;

/// The regular part of a wave; super minions depend on the enemy barracks, not the schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaveComposition {
    pub melee: u32,
    pub casters: u32,
    pub siege: u32,
}

/// What wave `wave` (0-based), spawning `game_secs` into the match, is made of.
pub fn wave_composition(b: &MinionBalance, wave: u32, game_secs: f32) -> WaveComposition {
    let every = if game_secs < b.siege_late_start_secs {
        b.siege_early_every
    } else {
        b.siege_late_every
    };
    let siege = every > 0 && wave % every == every - 1;
    WaveComposition {
        melee: b.melee_per_wave,
        casters: b.casters_per_wave,
        siege: u32::from(siege),
    }
}

/// Stats of a minion of `kind` spawned `game_secs` into the match.
pub fn minion_stats(b: &MinionBalance, kind: MinionKind, game_secs: f32) -> Stats {
    let steps = (game_secs / b.growth_interval_secs).floor().max(0.0);
    let base = b.stats[kind.index()];
    Stats {
        max_hp: base.max_hp * (1.0 + b.hp_growth * steps),
        ad: base.ad * (1.0 + b.ad_growth * steps),
        ..base
    }
}

/// Adds a minion of `team` at `pos`, as if it had just reached the first waypoint of `lane`.
pub(crate) fn spawn_lane_minion(
    game: &mut Game,
    team: Team,
    lane: Lane,
    kind: MinionKind,
    pos: Vec2,
) -> UnitId {
    let balance = Arc::clone(&game.config.balance);
    let radius = match kind {
        MinionKind::Melee | MinionKind::Caster => balance.combat.minion_radius,
        MinionKind::Siege | MinionKind::Super => balance.combat.large_minion_radius,
    };
    let base = minion_stats(&balance.minions, kind, game.game_secs());
    game.spawn_unit(
        Some(team),
        UnitKind::Minion(MinionState::new(kind, lane)),
        pos,
        radius,
        base,
    )
}

/// Spawns the wave due this tick, in every lane for both teams: melee, then casters,
/// then siege, then a super minion if the enemy's barracks in that lane is down.
pub(crate) fn spawn_phase(game: &mut Game) {
    if !game.config.spawn_waves {
        return;
    }
    let balance = Arc::clone(&game.config.balance);
    let b = &balance.minions;
    let first = secs(b.first_wave_secs);
    let interval = secs(b.wave_interval_secs).max(1);
    // A wave is due on the tick that completes its time.
    let now = game.tick + 1;
    if now < first || !(now - first).is_multiple_of(interval) {
        return;
    }
    let wave = (now - first) / interval;
    if game.drill.is_some() && wave >= crate::practice::WAVES {
        return;
    }
    let comp = wave_composition(b, wave, now as f32 / TICKS_PER_SEC as f32);
    for lane in Lane::ALL {
        for team in Team::ALL {
            let enemy_barracks = crate::structures::structure_id(
                game,
                team.other(),
                StructureKind::Barracks { lane },
            );
            let barracks_down = enemy_barracks
                .and_then(|id| game.unit(id))
                .is_some_and(|u| !u.alive);
            let route = &game.map.lanes[team.index()][lane.index()];
            let start = route[0];
            let forward = (route[1] - start).normalized();
            let kinds = [
                (MinionKind::Melee, comp.melee),
                (MinionKind::Caster, comp.casters),
                (MinionKind::Siege, comp.siege),
                (MinionKind::Super, u32::from(barracks_down)),
            ];
            for (kind, count) in kinds {
                for index in 0..count {
                    let (back, offset) = formation::slot(kind, index, count);
                    let spawn = start
                        + formation::step(
                            formation::lateral(team, forward, offset) - forward * back,
                        );
                    let position = game.map.grid.nearest_walkable(spawn);
                    let id = spawn_lane_minion(game, team, lane, kind, position);
                    if let UnitKind::Minion(m) = &mut game.unit_mut(id).unwrap().kind {
                        m.wave = wave + 1;
                        m.file_offset = offset;
                    }
                    game.note_minion(
                        id,
                        crate::practice::Event::Spawn {
                            wave: wave + 1,
                            kind,
                        },
                    );
                }
            }
        }
    }
}

/// Removes dead minions.
pub(crate) fn cleanup_phase(game: &mut Game) {
    game.units
        .retain(|u| u.alive || !matches!(u.kind, UnitKind::Minion(_)));
}

/// How urgently a minion wants a target; lower is better. Spec section 6.4 order.
type Priority = u8;
const AGGRESSOR: Priority = 0;
const MINION: Priority = 1;
const CHAMPION: Priority = 2;
const STRUCTURE: Priority = 3;

/// Whether `e` is a legal target for the minion `m` and how much `m` wants it, ignoring
/// distance. Only enemies that `m`'s team sees are legal.
fn priority(game: &Game, m: &Unit, e: &Unit) -> Option<Priority> {
    let team = m.team?;
    if e.team != Some(team.other()) || !e.can_act() || !e.visible_to[team.index()] {
        return None;
    }
    match &e.kind {
        UnitKind::Minion(_) => Some(MINION),
        UnitKind::Structure(_) => crate::structures::is_vulnerable(game, e.id).then_some(STRUCTURE),
        UnitKind::Champion(c) => {
            let b = &game.balance().minions;
            let window = secs(b.aggro_window_secs);
            let aggressor = c.last_champion_damage.is_some_and(|(tick, victim)| {
                game.tick.saturating_sub(tick) <= window
                    && game.unit(victim).is_some_and(|v| {
                        v.can_act()
                            && v.team == m.team
                            && v.champion().is_some()
                            && v.pos.distance(m.pos) <= b.assist_range
                    })
            });
            Some(if aggressor { AGGRESSOR } else { CHAMPION })
        }
        _ => None,
    }
}

/// The best target within acquisition range: by priority, then nearest, then as the
/// minion's team sees the map (see `ties::side_key`).
fn acquire(game: &Game, m: &Unit) -> Option<(Priority, UnitId)> {
    let team = m.team?;
    let range = game.balance().minions.acquisition_range;
    game.units
        .iter()
        .filter(|e| m.in_range(e, range))
        .filter_map(|e| Some((priority(game, m, e)?, m.pos.distance_sq(e.pos), e)))
        .min_by(|a, b| {
            let tie = || ties::side_key(team, a.2).cmp(&ties::side_key(team, b.2));
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then_with(tie)
        })
        .map(|(p, _, e)| (p, e.id))
}

/// Index of the lane waypoint nearest to `pos` among those from `from` on.
fn nearest_waypoint_ahead(lane: &[Vec2], from: usize, pos: Vec2) -> usize {
    (from..lane.len())
        .min_by(|&a, &b| {
            pos.distance_sq(lane[a])
                .total_cmp(&pos.distance_sq(lane[b]))
        })
        .unwrap_or(lane.len().saturating_sub(1))
}

/// Every minion picks a target, fights it, or walks its lane. Targets are chosen from
/// the state at the start of the phase: nothing this phase changes (positions, HP,
/// and champion records only change later), so neither team acts first.
pub(crate) fn minion_phase(game: &mut Game) {
    for i in 0..game.units.len() {
        let u = &game.units[i];
        if u.team.is_some() && u.can_act() && matches!(u.kind, UnitKind::Minion(_)) {
            run_minion(game, i);
        }
    }
}

fn run_minion(game: &mut Game, i: usize) {
    let balance = Arc::clone(&game.config.balance);
    let map = Arc::clone(&game.map);
    let b = &balance.minions;
    let u = &game.units[i];
    let (Some(team), UnitKind::Minion(state)) = (u.team, &u.kind) else {
        return;
    };
    let mut state = state.clone();
    let lane = &map.lanes[team.index()][state.lane.index()];

    // A minion that gave up a chase walks back to the lane without acquiring targets,
    // until it gets there or `return_secs` pass.
    if let Some(since) = state.returning_since
        && game.tick >= since + secs(b.return_secs)
    {
        state.returning_since = None;
    }
    if let (Some(_), Some(origin)) = (state.aggro_target, state.leash_origin)
        && u.pos.distance(origin) > b.leash_range
    {
        state.returning_since = Some(game.tick);
        state.aggro_target = None;
        state.leash_origin = None;
        state.waypoint = nearest_waypoint_ahead(lane, state.waypoint, u.pos);
    }

    if state.returning_since.is_none() {
        let held = state
            .aggro_target
            .and_then(|id| game.unit(id))
            .and_then(|e| priority(game, u, e).map(|p| (p, e.id)));
        let target = match (held, acquire(game, u)) {
            (Some((held_p, _)), Some((p, id))) if p < held_p => Some(id),
            (Some((_, id)), _) => Some(id),
            (None, fresh) => fresh.map(|(_, id)| id),
        };
        match target {
            // A different target starts a new chase, with a fresh leash.
            Some(t) if state.aggro_target != Some(t) => state.leash_origin = Some(u.pos),
            // The chase is over; head for the nearest waypoint ahead.
            None if state.leash_origin.is_some() => {
                state.leash_origin = None;
                state.waypoint = nearest_waypoint_ahead(lane, state.waypoint, u.pos);
            }
            _ => {}
        }
        state.aggro_target = target;
    }

    match state.aggro_target {
        Some(t) => controller::engage(game, i, t),
        None => walk_lane(game, i, &mut state, lane, b.waypoint_reach),
    }
    if let UnitKind::Minion(s) = &mut game.units[i].kind {
        *s = state;
    }
}

/// Walks toward the next lane waypoint (straight when the way is clear, otherwise along
/// one planned path), advancing the waypoint on arrival. Arriving ends a return from a
/// chase. Holds at the end of the lane.
fn walk_lane(game: &mut Game, i: usize, state: &mut MinionState, lane: &[Vec2], reach: f32) {
    let u = &game.units[i];
    if u.attack.windup_done_at.is_some() {
        return;
    }
    let last = lane.len() - 1;
    let mut w = state.waypoint.min(last);
    let destination = |index: usize| {
        if index == 0 || index == last {
            return lane[index];
        }
        let forward = (lane[index] - lane[index - 1]).normalized();
        let point = lane[index]
            + formation::step(formation::lateral(
                u.team.unwrap(),
                forward,
                state.file_offset,
            ));
        if game.map.grid.is_walkable(point) {
            point
        } else {
            lane[index]
        }
    };
    while u.pos.distance(destination(w)) <= reach {
        state.returning_since = None;
        if w == last {
            state.waypoint = w;
            controller::stop(game, i);
            return;
        }
        w += 1;
    }
    state.waypoint = w;
    let dest = destination(w);
    if game.map.grid.line_of_sight(u.pos, dest) {
        let u = &mut game.units[i];
        u.path.clear();
        u.path.push(dest);
        u.path_goal = None;
    } else if (u.path_goal != Some(dest) || u.path.is_empty()) && game.tick >= u.repath_at {
        let planned = controller::plan_path(game, i, dest);
        if !planned {
            // No route: head straight for the waypoint rather than idle.
            game.units[i].path = vec![dest];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::balance::Balance;
    use crate::game::GameConfig;
    use crate::orders::{Command, Reject, StandingOrder};
    use crate::stats::DamageType;
    use crate::testkit::*;
    use crate::types::{Seat, Tick};

    fn waves_only() -> Game {
        Game::new(GameConfig {
            spawn_jungle: false,
            spawn_objectives: false,
            ..GameConfig::default()
        })
    }

    fn minion_count(g: &Game) -> usize {
        g.units
            .iter()
            .filter(|u| matches!(u.kind, UnitKind::Minion(_)))
            .count()
    }

    fn of_kind(g: &Game, team: Team, lane: Lane, kind: MinionKind) -> usize {
        g.units
            .iter()
            .filter(|u| {
                u.team == Some(team)
                    && matches!(&u.kind, UnitKind::Minion(m) if m.kind == kind && m.lane == lane)
            })
            .count()
    }

    fn kill_structure(g: &mut Game, team: Team, kind: StructureKind) {
        let id = crate::structures::structure_id(g, team, kind).unwrap();
        let u = g.unit_mut(id).unwrap();
        u.alive = false;
        u.hp = 0.0;
    }

    /// A wave reaching the enemy spawn must close the remaining gap to an exposed core.
    #[test]
    fn unopposed_waves_damage_the_core_from_every_lane() {
        for team in Team::ALL {
            for lane in Lane::ALL {
                let mut game = sandbox();
                let enemy = team.other();
                for index in [1, 2] {
                    kill_structure(&mut game, enemy, StructureKind::CoreTower { index });
                }
                kill_structure(&mut game, enemy, StructureKind::Barracks { lane });
                let core =
                    crate::structures::structure_id(&game, enemy, StructureKind::Core).unwrap();
                let hp = game.unit(core).unwrap().hp;
                let spawn = game.map.lanes[enemy.index()][lane.index()][0];
                let waypoint = game.map.lanes[team.index()][lane.index()]
                    .iter()
                    .position(|p| *p == spawn)
                    .unwrap();
                let minion = spawn_lane_minion(&mut game, team, lane, MinionKind::Melee, spawn);
                set_state(&mut game, minion, |state| state.waypoint = waypoint);
                game.advance(secs(5.0));
                assert!(game.unit(core).unwrap().hp < hp, "{team:?} {lane:?}");
            }
        }
    }

    #[test]
    fn first_wave_at_45s() {
        let mut g = waves_only();
        g.advance(secs(45.0) - 1);
        assert_eq!(minion_count(&g), 0);
        g.advance(1);
        assert_eq!(minion_count(&g), 30);
        for team in Team::ALL {
            for lane in Lane::ALL {
                assert_eq!(of_kind(&g, team, lane, MinionKind::Melee), 3);
                assert_eq!(of_kind(&g, team, lane, MinionKind::Caster), 2);
                let spawn = g.map.lanes[team.index()][lane.index()][0];
                // They have already taken their first step along the lane.
                assert!(
                    g.units
                        .iter()
                        .any(|u| u.team == Some(team) && u.pos.distance(spawn) < 20.0)
                );
            }
        }
    }

    /// Minions spawn only on the ticks completing 45 s and every 30 s after, a full
    /// wave in every lane of both teams each time. A spawned minion is told apart by
    /// its new id, wherever it stands.
    #[test]
    fn waves_repeat_every_30s() {
        let b = Balance::default().minions;
        let mut g = waves_only();
        let mut spawned: Vec<(Tick, Team, Lane)> = Vec::new();
        while g.tick < secs(140.0) {
            let before: Vec<UnitId> = g.units.iter().map(|u| u.id).collect();
            g.tick();
            for u in g.units.iter().filter(|u| !before.contains(&u.id)) {
                if let (UnitKind::Minion(m), Some(team)) = (&u.kind, u.team) {
                    spawned.push((g.tick, team, m.lane));
                }
            }
        }
        let mut ticks: Vec<Tick> = spawned.iter().map(|s| s.0).collect();
        ticks.dedup();
        assert_eq!(ticks, [45.0, 75.0, 105.0, 135.0].map(secs));
        for (wave, &tick) in ticks.iter().enumerate() {
            let comp = wave_composition(&b, wave as u32, tick as f32 / TICKS_PER_SEC as f32);
            for team in Team::ALL {
                for lane in Lane::ALL {
                    let n = spawned.iter().filter(|&&s| s == (tick, team, lane)).count();
                    let full = comp.melee + comp.casters + comp.siege;
                    assert_eq!(n as u32, full, "{team:?} {lane:?} at tick {tick}");
                }
            }
        }
    }

    #[test]
    fn third_wave_has_siege() {
        let mut g = waves_only();
        g.advance(secs(105.0) - 1);
        let before: Vec<UnitId> = g.units.iter().map(|u| u.id).collect();
        g.advance(1);
        for team in Team::ALL {
            for lane in Lane::ALL {
                let wave = g
                    .units
                    .iter()
                    .filter(|u| !before.contains(&u.id) && u.team == Some(team))
                    .filter(|u| matches!(&u.kind, UnitKind::Minion(m) if m.lane == lane))
                    .count();
                assert_eq!(wave, 6);
            }
        }
        assert_eq!(of_kind(&g, Team::Blue, Lane::Mid, MinionKind::Siege), 1);
    }

    #[test]
    fn siege_every_second_wave_after_20min() {
        let b = Balance::default().minions;
        let siege = |n, secs| wave_composition(&b, n, secs).siege;
        for n in 0..6 {
            assert_eq!(siege(n, 100.0), u32::from(n % 3 == 2), "wave {n} early");
            assert_eq!(siege(n, 1200.0), u32::from(n % 2 == 1), "wave {n} late");
        }
        assert_eq!(siege(2, 1199.9), 1);
        assert_eq!(siege(2, 1200.0), 0);
        let c = wave_composition(&b, 0, 45.0);
        assert_eq!((c.melee, c.casters), (3, 2));
    }

    #[test]
    fn super_minion_when_enemy_barracks_down() {
        let mut g = waves_only();
        kill_structure(
            &mut g,
            Team::Red,
            StructureKind::Barracks { lane: Lane::Top },
        );
        g.advance(secs(45.0));
        assert_eq!(of_kind(&g, Team::Blue, Lane::Top, MinionKind::Super), 1);
        assert_eq!(of_kind(&g, Team::Red, Lane::Top, MinionKind::Super), 0);
        assert_eq!(of_kind(&g, Team::Blue, Lane::Mid, MinionKind::Super), 0);
        // Super minions are spawned after the wave's other minions.
        let supers: Vec<&Unit> = g
            .units
            .iter()
            .filter(|u| matches!(&u.kind, UnitKind::Minion(m) if m.kind == MinionKind::Super))
            .collect();
        let last_blue_top = g
            .units
            .iter()
            .rfind(|u| matches!(&u.kind, UnitKind::Minion(m) if u.team == Some(Team::Blue) && m.lane == Lane::Top))
            .unwrap();
        assert_eq!(supers[0].id, last_blue_top.id);
    }

    #[test]
    fn stats_grow_with_game_time() {
        let b = Balance::default().minions;
        let melee = |t| minion_stats(&b, MinionKind::Melee, t);
        assert_eq!(melee(0.0).max_hp, 480.0);
        assert_eq!(melee(89.9).max_hp, 480.0);
        assert!((melee(90.0).max_hp - 480.0 * 1.03).abs() < 0.01);
        assert!((melee(900.0).ad - 12.0 * 1.2).abs() < 0.01);
        let sup = minion_stats(&b, MinionKind::Super, 0.0);
        assert_eq!((sup.armor, sup.mr, sup.ad), (30.0, 30.0, 120.0));
        assert_eq!(minion_stats(&b, MinionKind::Caster, 0.0).move_speed, 325.0);
    }

    #[test]
    fn waves_meet_in_mid() {
        let mut g = waves_only();
        let mut last_seen: Vec<(UnitId, Vec2)> = Vec::new();
        let mut first_deaths: Vec<Vec2> = Vec::new();
        for _ in 0..secs(100.0) {
            g.tick();
            for &(id, pos) in &last_seen {
                if g.unit(id).is_none() {
                    first_deaths.push(pos);
                }
            }
            if !first_deaths.is_empty() {
                break;
            }
            last_seen = g
                .units
                .iter()
                .filter(|u| matches!(u.kind, UnitKind::Minion(_)))
                .map(|u| (u.id, u.pos))
                .collect();
        }
        assert!(!first_deaths.is_empty(), "no minion died by 1:40");
        let centre = Vec2::new(6000.0, 6000.0);
        for p in first_deaths {
            assert!(p.distance(centre) < 2000.0, "{p:?}");
        }
    }

    #[test]
    fn walking_minions_never_plan_paths() {
        let mut g = waves_only();
        g.advance(secs(60.0));
        assert!(minion_count(&g) > 0);
        assert!(g.units.iter().all(|u| u.repath_at == 0));
    }

    #[test]
    fn unopposed_wave_reaches_enemy_tower() {
        let mut g = waves_only();
        let tower = crate::structures::structure_id(
            &g,
            Team::Red,
            StructureKind::Tower {
                lane: Lane::Mid,
                tier: crate::map::TowerTier::Outer,
            },
        )
        .unwrap();
        let max = g.unit(tower).unwrap().stats.max_hp;
        for _ in 0..secs(150.0) {
            g.tick();
            g.units
                .retain(|u| !(u.team == Some(Team::Red) && matches!(u.kind, UnitKind::Minion(_))));
        }
        assert!(g.unit(tower).unwrap().hp < max);
    }

    /// A blue caster with a red dummy minion nearest and both champions in reach.
    #[test]
    fn minion_prioritizes_champion_aggro() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p + Vec2::new(-100.0, 0.0));
        place(&mut g, Seat(5), p + Vec2::new(300.0, 0.0));
        let caster = spawn_lane_minion(&mut g, Team::Blue, Lane::Mid, MinionKind::Caster, p);
        let dummy = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(0.0, 150.0), 1e6);
        let target = |g: &Game| match &g.unit(caster).unwrap().kind {
            UnitKind::Minion(m) => m.aggro_target,
            _ => unreachable!(),
        };
        g.advance(2);
        assert_eq!(target(&g), Some(dummy));
        let (blue, red) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        g.apply_damage(blue, 1.0, DamageType::Physical, Some(red));
        g.advance(secs(0.5));
        assert_eq!(target(&g), Some(red));
    }

    /// Two enemy minions equally near a minion, spawned in either order: it takes the
    /// same one whatever their internal ids, and its mirror the mirror-image one.
    #[test]
    fn tied_minion_targets_ignore_ids_and_mirror_across_teams() {
        let target = |team: Team, reversed: bool| {
            let side = |p: Vec2| match team {
                Team::Blue => p,
                Team::Red => crate::map::mirror(p),
            };
            let mut g = sandbox();
            let p = open_point(0);
            let m = spawn_lane_minion(&mut g, team, Lane::Mid, MinionKind::Melee, side(p));
            let mut spots = [p + Vec2::new(300.0, 0.0), p + Vec2::new(0.0, 300.0)];
            if reversed {
                spots.reverse();
            }
            for q in spots {
                spawn_dummy(&mut g, Some(team.other()), side(q), 1e6);
            }
            g.tick();
            let UnitKind::Minion(state) = &g.unit(m).unwrap().kind else {
                unreachable!()
            };
            side(g.unit(state.aggro_target.unwrap()).unwrap().pos)
        };
        let chosen = target(Team::Blue, false);
        for (team, reversed) in [(Team::Blue, true), (Team::Red, false), (Team::Red, true)] {
            assert_eq!(
                target(team, reversed),
                chosen,
                "{team:?} reversed {reversed}"
            );
        }
    }

    #[test]
    fn minions_ignore_distant_enemies_and_neutrals() {
        let mut g = sandbox();
        let p = open_point(0);
        let m = spawn_lane_minion(&mut g, Team::Blue, Lane::Mid, MinionKind::Melee, p);
        spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(800.0, 0.0), 1e6);
        spawn_dummy(&mut g, None, p + Vec2::new(100.0, 0.0), 1e6);
        g.advance(2);
        let UnitKind::Minion(s) = &g.unit(m).unwrap().kind else {
            unreachable!()
        };
        assert_eq!(s.aggro_target, None);
    }

    #[test]
    fn minion_gives_up_chase_at_leash_and_returns() {
        let mut g = sandbox();
        let p = open_point(0);
        let m = spawn_lane_minion(&mut g, Team::Blue, Lane::Mid, MinionKind::Melee, p);
        place(&mut g, Seat(5), p + Vec2::new(300.0, 0.0));
        g.issue(
            Seat(5),
            Command::Order(StandingOrder::MoveTo(p + Vec2::new(5000.0, 0.0))),
        )
        .unwrap();
        let (mut gave_up, mut gave_up_at) = (false, 0.0f32);
        for _ in 0..secs(8.0) {
            g.tick();
            let u = g.unit(m).unwrap();
            let UnitKind::Minion(s) = &u.kind else {
                unreachable!()
            };
            if !gave_up && s.returning_since.is_some() {
                gave_up = true;
                gave_up_at = u.pos.distance(p);
            }
            if gave_up {
                // The champion stays in acquisition range for a while but is ignored.
                assert_eq!(s.aggro_target, None);
            }
        }
        let b = &Balance::default().minions;
        assert!(gave_up);
        assert!(gave_up_at <= b.leash_range + 325.0 * crate::types::DT);
        assert!(gave_up_at > b.leash_range - 100.0);
    }

    #[test]
    fn dead_minions_are_removed() {
        let mut g = sandbox();
        let d = spawn_dummy(&mut g, Some(Team::Red), open_point(0), 10.0);
        g.apply_damage(d, 100.0, DamageType::True, None);
        g.tick();
        assert!(g.unit(d).is_none());
        let order = StandingOrder::AttackUnit {
            target: d,
            cast: vec![],
        };
        assert_eq!(
            g.issue(Seat(0), Command::Order(order)),
            Err(Reject::NotVisible)
        );
    }

    /// Shots a tower needs to kill a freshly spawned minion that stands still, starting
    /// at `hp_frac` of its max HP.
    fn tower_shots_to_kill(kind: MinionKind, at_secs: f32, hp_frac: f32) -> u32 {
        let mut g = sandbox();
        g.tick = secs(at_secs);
        let tower = crate::structures::structure_id(
            &g,
            Team::Red,
            StructureKind::Tower {
                lane: Lane::Mid,
                tier: crate::map::TowerTier::Outer,
            },
        )
        .unwrap();
        let pos = g.unit(tower).unwrap().pos + Vec2::new(-300.0, -300.0);
        let m = spawn_lane_minion(&mut g, Team::Blue, Lane::Mid, kind, pos);
        let u = g.unit_mut(m).unwrap();
        u.base.move_speed = 0.0;
        u.base.attack_speed = 0.0;
        u.hp = u.stats.max_hp * hp_frac;
        let (mut shots, mut hp) = (0, g.unit(m).unwrap().hp);
        for _ in 0..secs(30.0) {
            g.tick();
            let Some(u) = g.unit(m) else { return shots + 1 };
            if u.hp < hp {
                shots += 1;
                hp = u.hp;
            }
        }
        panic!("minion survived");
    }

    /// Spec section 6.3: towers kill melee and caster minions in two to three shots,
    /// three from full HP at any game time and two once they have lost a fifth of it.
    #[test]
    fn towers_kill_melee_and_casters_in_two_to_three_shots() {
        for kind in [MinionKind::Melee, MinionKind::Caster] {
            for t in [0.0, 600.0, 2000.0] {
                for (hp_frac, want) in [(1.0, 3), (0.85, 3), (0.75, 2)] {
                    let n = tower_shots_to_kill(kind, t, hp_frac);
                    assert_eq!(n, want, "{kind:?} at {t} s from {hp_frac} of max HP");
                }
            }
        }
        assert!(tower_shots_to_kill(MinionKind::Siege, 0.0, 1.0) > 3);
    }

    /// Two champions of one team land lethal hits on a minion of the other team in
    /// the same tick; returns how often the lower seat is credited.
    fn lower_seat_credits(victim_team: Team, trials: u64) -> u64 {
        let (a, b) = match victim_team {
            Team::Red => (Seat(0), Seat(1)),
            Team::Blue => (Seat(5), Seat(6)),
        };
        let mut lower = 0;
        for seed in 0..trials {
            let mut g = Game::new(GameConfig::sandbox(seed));
            let v = spawn_dummy(&mut g, Some(victim_team), open_point(0), 10.0);
            let (ia, ib) = (g.champion_id(a), g.champion_id(b));
            g.apply_damage(v, 50.0, DamageType::True, Some(ia));
            g.apply_damage(v, 50.0, DamageType::True, Some(ib));
            g.tick();
            let kills = |s| g.champion_state(s).log.minion_kills;
            assert_eq!(kills(a) + kills(b), 1);
            lower += u64::from(kills(a) == 1);
        }
        lower
    }

    #[test]
    fn simultaneous_kills_are_credited_fairly_on_both_sides() {
        let trials = 400;
        for team in Team::ALL {
            let lower = lower_seat_credits(team, trials);
            assert!(
                (140..=260).contains(&lower),
                "{team:?} victim: lower seat credited {lower} of {trials}"
            );
        }
    }

    #[test]
    fn only_champions_compete_for_minion_credit() {
        let mut g = sandbox();
        let v = spawn_dummy(&mut g, Some(Team::Red), open_point(0), 10.0);
        let helper = spawn_dummy(&mut g, Some(Team::Blue), open_point(1), 10.0);
        let champ = g.champion_id(Seat(0));
        g.apply_damage(v, 50.0, DamageType::True, Some(champ));
        g.apply_damage(v, 50.0, DamageType::True, Some(helper));
        g.tick();
        assert_eq!(g.champion_state(Seat(0)).log.minion_kills, 1);
    }

    fn state_of(g: &Game, id: UnitId) -> &MinionState {
        match &g.unit(id).unwrap().kind {
            UnitKind::Minion(m) => m,
            _ => unreachable!(),
        }
    }

    fn set_state(g: &mut Game, id: UnitId, f: impl FnOnce(&mut MinionState)) {
        if let UnitKind::Minion(m) = &mut g.unit_mut(id).unwrap().kind {
            f(m);
        }
    }

    /// Per team and lane: (minion count, total HP).
    fn lane_summary(g: &Game, team: Team) -> [(usize, f32); 3] {
        let mut out = [(0, 0.0); 3];
        for u in &g.units {
            if let (Some(t), UnitKind::Minion(m)) = (u.team, &u.kind)
                && t == team
            {
                let e = &mut out[m.lane.index()];
                e.0 += 1;
                e.1 += u.hp;
            }
        }
        out
    }

    #[test]
    fn mirrored_waves_stay_equal_for_both_teams() {
        let mut g = waves_only();
        for step in 1..=15 {
            g.advance(secs(20.0));
            let (blue, red) = (lane_summary(&g, Team::Blue), lane_summary(&g, Team::Red));
            assert_eq!(blue, red, "after {} s", step * 20);
        }
        let (blue, red) = (lane_summary(&g, Team::Blue), lane_summary(&g, Team::Red));
        assert!(blue.iter().any(|&(n, _)| n > 0), "someone survived");
        assert_eq!(blue, red);
    }

    /// The nearest (spot, lane, waypoint) in Blue's half of the map, at least 1,000 from
    /// any structure, where the waypoint is hidden behind a wall yet reachable.
    fn blocked_return_spot(g: &Game) -> (Vec2, usize, usize) {
        let map = &g.map;
        let mut best: Option<(f32, Vec2, usize, usize)> = None;
        for gx in 1..48 {
            for gy in 1..48 {
                let p = Vec2::new(gx as f32, gy as f32) * 250.0;
                let far = map
                    .structures
                    .iter()
                    .map(|s| s.pos)
                    .chain(map.fountains)
                    .chain(map.pits)
                    .chain(map.camps.iter().map(|c| c.pos))
                    .all(|q| q.distance(p) > 1000.0);
                if !(far && p.x + p.y < 11_000.0 && map.grid.is_walkable(p)) {
                    continue;
                }
                for (l, lane) in map.lanes[0].iter().enumerate() {
                    for (w, &wp) in lane.iter().enumerate().skip(1) {
                        let d = p.distance(wp);
                        let better = best.is_none_or(|b| d < b.0);
                        if better
                            && d > 300.0
                            && wp.x + wp.y < 11_000.0
                            && !map.grid.line_of_sight(p, wp)
                            && crate::map::find_path(&map.grid, p, wp).is_some()
                        {
                            best = Some((d, p, l, w));
                        }
                    }
                }
            }
        }
        let (_, p, l, w) = best.expect("no blocked spot found");
        (p, l, w)
    }

    #[test]
    fn returning_minion_plans_around_a_wall_throttled_and_rejoins_the_lane() {
        let mut g = sandbox();
        let (p, l, w) = blocked_return_spot(&g);
        let m = spawn_lane_minion(&mut g, Team::Blue, Lane::ALL[l], MinionKind::Melee, p);
        set_state(&mut g, m, |s| s.waypoint = w);
        let lane = g.map.lanes[0][l].clone();
        assert!(!g.map.grid.line_of_sight(p, lane[w]));
        let (mut last_repath, mut plans, mut closest) = (0, Vec::new(), f32::MAX);
        for _ in 0..secs(20.0) {
            if g.tick < 60 {
                // Keep invalidating the path, so the minion wants a plan every tick.
                let u = g.unit_mut(m).unwrap();
                u.path.clear();
                u.path_goal = None;
            }
            g.tick();
            let u = g.unit(m).unwrap();
            if u.repath_at != last_repath {
                last_repath = u.repath_at;
                plans.push(g.tick - 1);
            }
            let on_lane = lane
                .windows(2)
                .map(|s| u.pos.distance_to_segment(s[0], s[1]))
                .fold(f32::MAX, f32::min);
            closest = closest.min(on_lane);
        }
        assert!(plans.len() >= 3, "paths were planned: {plans:?}");
        assert!(
            plans
                .windows(2)
                .all(|p| p[1] - p[0] >= crate::controller::REPATH_TICKS),
            "re-plans are throttled: {plans:?}"
        );
        assert!(closest < 60.0, "back on the lane, closest {closest}");
    }

    /// With no route to its next waypoint, a lane minion heads straight for it rather
    /// than idle, and gets there.
    #[test]
    fn walled_in_minion_walks_straight_for_its_waypoint() {
        let mut g = sandbox();
        let p = open_point(0);
        wall_in(&mut g, p);
        let lane = g.map.lanes[0][Lane::Mid.index()].clone();
        let (w, &dest) = (lane.iter().enumerate())
            .filter(|(_, wp)| wp.distance(p) > 300.0)
            .min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p)))
            .unwrap();
        assert!(crate::map::find_path(&g.map.grid, p, dest).is_none());
        let m = spawn_lane_minion(&mut g, Team::Blue, Lane::Mid, MinionKind::Melee, p);
        set_state(&mut g, m, |s| s.waypoint = w);
        g.tick();
        assert_eq!(g.unit(m).unwrap().path, vec![dest]);
        let speed = g.unit(m).unwrap().stats.move_speed;
        g.advance(secs(dest.distance(p) / speed + 1.0));
        assert!(state_of(&g, m).waypoint > w, "reached waypoint {w}");
    }

    #[test]
    fn returning_minion_resumes_targeting_after_the_timeout() {
        let mut g = sandbox();
        let p = open_point(0);
        let m = spawn_lane_minion(&mut g, Team::Blue, Lane::Mid, MinionKind::Melee, p);
        g.unit_mut(m).unwrap().base.move_speed = 0.0;
        let dummy = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(200.0, 0.0), 1e6);
        let start = g.tick;
        set_state(&mut g, m, |s| s.returning_since = Some(start));
        g.advance(secs(2.9));
        assert_eq!(state_of(&g, m).aggro_target, None);
        g.advance(secs(0.3));
        assert_eq!(state_of(&g, m).aggro_target, Some(dummy));
        assert_eq!(state_of(&g, m).returning_since, None);
    }

    #[test]
    fn leash_restarts_when_the_target_changes() {
        let mut g = sandbox();
        let p = open_point(0);
        let m = spawn_lane_minion(&mut g, Team::Blue, Lane::Mid, MinionKind::Melee, p);
        g.unit_mut(m).unwrap().base.move_speed = 0.0;
        let a = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(100.0, 0.0), 10.0);
        let b = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(150.0, 0.0), 1e6);
        // A chase that began 700 units back, with target A, which is about to die.
        set_state(&mut g, m, |s| {
            s.aggro_target = Some(a);
            s.leash_origin = Some(p + Vec2::new(-700.0, 0.0));
        });
        g.apply_damage(a, 100.0, DamageType::True, None);
        g.advance(2);
        let s = state_of(&g, m);
        assert_eq!(s.aggro_target, Some(b));
        assert_eq!(s.leash_origin, Some(p), "a new chase starts here");
        assert_eq!(s.returning_since, None);
    }

    #[test]
    fn siege_minions_fire_projectiles() {
        let mut g = sandbox();
        let p = open_point(0);
        let siege = spawn_lane_minion(&mut g, Team::Blue, Lane::Mid, MinionKind::Siege, p);
        spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(250.0, 0.0), 1e6);
        let mut fired = false;
        for _ in 0..secs(2.0) {
            g.tick();
            fired |= g.projectiles.iter().any(|pr| pr.owner == siege);
        }
        assert!(fired);
    }
}
