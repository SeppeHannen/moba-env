//! Towers, barracks, cores, and fountains: tower targeting and shots, the order in
//! which structures can be destroyed, barracks respawns, fountain effects, and the
//! end of the match.

use crate::combat::{OnHit, Projectile, ProjectileKind};
use crate::events::Event;
use crate::game::{EndReason, Game, Outcome};
use crate::map::{StructureKind, TowerTier};
use crate::stats::DamageType;
use crate::ties;
use crate::types::{DT, Lane, Seat, Team, UnitId, secs};
use crate::unit::{AttackState, Unit, UnitKind};
use std::sync::Arc;

/// The unit of the given team's structure of `kind`, alive or not.
pub(crate) fn structure_id(game: &Game, team: Team, kind: StructureKind) -> Option<UnitId> {
    game.units
        .iter()
        .find(|u| {
            u.team == Some(team) && matches!(&u.kind, UnitKind::Structure(s) if s.kind == kind)
        })
        .map(|u| u.id)
}

fn standing(game: &Game, team: Team, kind: StructureKind) -> bool {
    structure_id(game, team, kind)
        .and_then(|id| game.unit(id))
        .is_some_and(|u| u.alive)
}

/// Whether the order of destruction (spec section 6.3) allows damaging this structure.
fn order_allows(game: &Game, team: Team, kind: StructureKind) -> bool {
    let tower = |lane, tier| StructureKind::Tower { lane, tier };
    match kind {
        StructureKind::Tower {
            tier: TowerTier::Outer,
            ..
        } => true,
        StructureKind::Tower {
            lane,
            tier: TowerTier::Inner,
        } => !standing(game, team, tower(lane, TowerTier::Outer)),
        StructureKind::Tower {
            lane,
            tier: TowerTier::Base,
        } => !standing(game, team, tower(lane, TowerTier::Inner)),
        StructureKind::Barracks { lane } => !standing(game, team, tower(lane, TowerTier::Base)),
        StructureKind::CoreTower { .. } => Lane::ALL
            .into_iter()
            .any(|lane| !standing(game, team, StructureKind::Barracks { lane })),
        StructureKind::Core => {
            !standing(game, team, StructureKind::CoreTower { index: 1 })
                && !standing(game, team, StructureKind::CoreTower { index: 2 })
        }
    }
}

/// A living structure that currently takes damage. False for dead structures and
/// for units that are not structures.
pub fn is_vulnerable(game: &Game, structure: UnitId) -> bool {
    let Some(u) = game.unit(structure) else {
        return false;
    };
    let (UnitKind::Structure(s), Some(team)) = (&u.kind, u.team) else {
        return false;
    };
    u.alive && order_allows(game, team, s.kind)
}

/// Everything but an invulnerable structure can be damaged.
pub(crate) fn can_be_damaged(game: &Game, target: &Unit) -> bool {
    match (&target.kind, target.team) {
        (UnitKind::Structure(s), Some(team)) => order_allows(game, team, s.kind),
        _ => true,
    }
}

fn is_tower(kind: StructureKind) -> bool {
    matches!(
        kind,
        StructureKind::Tower { .. } | StructureKind::CoreTower { .. }
    )
}

/// The closest unit to the tower `from`, with ties broken as its team sees the map
/// (see `ties::side_key`).
fn nearest<'a>(from: &Unit, team: Team, units: impl Iterator<Item = &'a Unit>) -> Option<&'a Unit> {
    units.min_by(|a, b| {
        let (da, db) = (a.pos.distance_sq(from.pos), b.pos.distance_sq(from.pos));
        let tie = || ties::side_key(team, a).cmp(&ties::side_key(team, b));
        da.total_cmp(&db).then_with(tie)
    })
}

/// Spec section 6.3 targeting for the tower at `units[tower]`: an enemy champion that
/// hit an allied champion inside range in the last seconds, else the current target
/// while still valid, else the nearest enemy minion, else the nearest enemy champion.
/// Only enemies the tower's team sees are valid.
fn choose_target(game: &Game, tower: usize, current: Option<UnitId>) -> Option<UnitId> {
    let t = &game.units[tower];
    let team = t.team?;
    let b = &game.balance().structures;
    let range = t.stats.attack_range;
    let aggro_ticks = secs(b.tower_aggro_secs);
    let candidates = || {
        game.units.iter().filter(|e| {
            e.team == Some(team.other())
                && e.can_act()
                && e.visible_to[team.index()]
                && matches!(e.kind, UnitKind::Champion(_) | UnitKind::Minion(_))
                && t.in_range(e, range)
        })
    };
    let aggressor = |e: &&Unit| {
        e.champion()
            .and_then(|c| c.last_champion_damage)
            .is_some_and(|(tick, victim)| {
                game.tick.saturating_sub(tick) <= aggro_ticks
                    && game.unit(victim).is_some_and(|v| {
                        v.can_act() && v.champion().is_some() && t.in_range(v, range)
                    })
            })
    };
    if let Some(cur) = current.and_then(|id| candidates().find(|e| e.id == id))
        && aggressor(&cur)
    {
        return Some(cur.id);
    }
    if let Some(e) = nearest(t, team, candidates().filter(aggressor)) {
        return Some(e.id);
    }
    if let Some(cur) = current.filter(|&id| candidates().any(|e| e.id == id)) {
        return Some(cur);
    }
    let minions = candidates().filter(|e| matches!(e.kind, UnitKind::Minion(_)));
    nearest(t, team, minions)
        .or_else(|| nearest(t, team, candidates()))
        .map(|e| e.id)
}

/// Towers choose targets and fire homing shots. Every tower decides from the same
/// state (nothing changes until the combat phase), so neither team acts first.
pub(crate) fn tower_phase(game: &mut Game) {
    let balance = Arc::clone(&game.config.balance);
    let b = &balance.structures;
    let now = game.tick;
    for i in 0..game.units.len() {
        let u = &game.units[i];
        let UnitKind::Structure(state) = &u.kind else {
            continue;
        };
        let (Some(team), true) = (u.team, is_tower(state.kind) && u.can_act()) else {
            continue;
        };
        let (current, mut ramp) = (state.last_target, state.ramp);
        let target = choose_target(game, i, current);
        if target != current {
            ramp = 0;
        }
        let mut shot = None;
        let u = &game.units[i];
        if let Some(victim) = target.and_then(|id| game.unit(id))
            && now >= u.attack.next_attack_at
            && u.stats.attack_speed > 0.0
        {
            let damage = match &victim.kind {
                UnitKind::Minion(m) => {
                    b.tower_minion_damage_frac[m.kind.index()] * victim.stats.max_hp
                }
                _ => b.tower_champion_damage * (1.0 + b.tower_ramp_step * f32::from(ramp)),
            };
            let champion = victim.champion().is_some();
            shot = Some((
                victim.id,
                damage,
                champion,
                secs(1.0 / u.stats.attack_speed),
            ));
        }
        let (id, pos) = (u.id, u.pos);
        if let Some((victim, damage, champion, cooldown)) = shot {
            game.signal(id, crate::orders::CastTarget::Unit(victim), "release");
            game.projectiles.push(Projectile {
                owner: id,
                team,
                pos,
                speed: b.tower_projectile_speed,
                kind: ProjectileKind::Homing {
                    target: victim,
                    damage,
                    dtype: DamageType::Physical,
                    on_hit: OnHit::None,
                },
            });
            game.units[i].attack.next_attack_at = now + cooldown;
            ramp = if champion {
                (ramp + 1).min(b.tower_ramp_max)
            } else {
                0
            };
        }
        if let UnitKind::Structure(state) = &mut game.units[i].kind {
            state.last_target = target;
            state.ramp = ramp;
        }
    }
}

/// Allied champions in their team's fountain regain health and mana; enemy champions
/// and minions in it take true damage.
pub(crate) fn fountain_phase(game: &mut Game) {
    let balance = Arc::clone(&game.config.balance);
    let b = &balance.structures;
    let radius = game.map.fountain_radius;
    let mut burned = Vec::new();
    for team in Team::ALL {
        let center = game.map.fountains[team.index()];
        for u in &mut game.units {
            if !u.can_act() || u.pos.distance(center) > radius {
                continue;
            }
            match (&u.kind, u.team) {
                (UnitKind::Champion(_), Some(t)) if t == team => {
                    let f = b.fountain_regen_frac * DT;
                    u.hp = (u.hp + u.stats.max_hp * f).min(u.stats.max_hp);
                    u.mana = (u.mana + u.stats.max_mana * f).min(u.stats.max_mana);
                }
                (UnitKind::Champion(_) | UnitKind::Minion(_), Some(t)) if t != team => {
                    burned.push(u.id);
                }
                _ => {}
            }
        }
    }
    for id in burned {
        game.apply_damage(id, b.fountain_dps * DT, DamageType::True, None);
    }
}

/// Barracks whose respawn timer ran out come back at full health.
pub(crate) fn spawn_phase(game: &mut Game) {
    let now = game.tick;
    for i in 0..game.units.len() {
        let u = &mut game.units[i];
        let (Some(team), UnitKind::Structure(s)) = (u.team, &mut u.kind) else {
            continue;
        };
        let StructureKind::Barracks { lane } = s.kind else {
            continue;
        };
        if u.alive || s.respawn_at.is_none_or(|t| now < t) {
            continue;
        }
        s.respawn_at = None;
        s.ramp = 0;
        s.last_target = None;
        u.alive = true;
        u.hp = u.stats.max_hp;
        u.attack = AttackState {
            next_attack_at: now,
            ..AttackState::default()
        };
        game.events
            .push((now, Event::BarracksRespawned { team, lane }));
    }
}

/// Settles the destruction of `team`'s structure `id`: the other team's tally and gold,
/// and the barracks respawn timer.
pub(crate) fn structure_died(game: &mut Game, id: UnitId, team: Team, kind: StructureKind) {
    let balance = Arc::clone(&game.config.balance);
    let gold = match kind {
        StructureKind::Tower { .. } | StructureKind::CoreTower { .. } => {
            balance.economy.tower_gold_each
        }
        StructureKind::Barracks { .. } => balance.economy.barracks_gold_each,
        StructureKind::Core => 0.0,
    };
    let winner = team.other();
    game.teams[winner.index()].structures_destroyed += 1;
    for seat in Seat::ALL.into_iter().filter(|s| s.team() == winner) {
        crate::economy::grant_gold(game, seat, gold);
    }
    if matches!(kind, StructureKind::Barracks { .. }) {
        let at = game.tick + secs(balance.structures.barracks_respawn_secs);
        if let Some(UnitKind::Structure(s)) = game.unit_mut(id).map(|u| &mut u.kind) {
            s.respawn_at = Some(at);
        }
    }
}

/// Ends the match when a core is down (both on one tick is a draw) or the time cap
/// is reached.
pub(crate) fn check_outcome(game: &mut Game) {
    if game.outcome.is_some() {
        return;
    }
    let down = Team::ALL.map(|t| !standing(game, t, StructureKind::Core));
    let (winner, reason) = match down {
        [false, false] => {
            if game.tick.saturating_add(1) < secs(game.config.max_game_secs as f32) {
                return;
            }
            (tiebreak(game), EndReason::TimeCap)
        }
        [true, true] => (None, EndReason::CoreDestroyed),
        [blue_down, _] => (
            Some(if blue_down { Team::Red } else { Team::Blue }),
            EndReason::CoreDestroyed,
        ),
    };
    let outcome = Outcome {
        winner,
        reason,
        tick: game.tick + 1,
    };
    game.outcome = Some(outcome);
    game.events.push((game.tick, Event::GameOver(outcome)));
}

/// More structures destroyed, then more whole gold earned (so float rounding between
/// near-mirrored games decides nothing); otherwise a draw.
fn tiebreak(game: &Game) -> Option<Team> {
    let [blue, red] = &game.teams;
    let whole_gold = |gold: f32| gold.floor();
    let order = blue
        .structures_destroyed
        .cmp(&red.structures_destroyed)
        .then(whole_gold(blue.gold_earned).total_cmp(&whole_gold(red.gold_earned)));
    match order {
        std::cmp::Ordering::Greater => Some(Team::Blue),
        std::cmp::Ordering::Less => Some(Team::Red),
        std::cmp::Ordering::Equal => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Vec2;
    use crate::game::GameConfig;
    use crate::map::TowerTier::{Base, Inner, Outer};
    use crate::orders::{Command, StandingOrder};
    use crate::testkit::*;
    use crate::types::Seat;
    use crate::unit::MinionKind;

    const MID_OUTER: StructureKind = StructureKind::Tower {
        lane: Lane::Mid,
        tier: Outer,
    };

    fn sid(g: &Game, team: Team, kind: StructureKind) -> UnitId {
        structure_id(g, team, kind).expect("structure exists")
    }

    fn alive(g: &Game, id: UnitId) -> bool {
        g.unit(id).unwrap().alive
    }

    /// Kills a structure with a lethal hit and settles it.
    fn destroy(g: &mut Game, team: Team, kind: StructureKind) {
        let id = sid(g, team, kind);
        g.apply_damage(id, 1.0e6, DamageType::True, None);
        g.tick();
    }

    /// Marks structures dead without any consequences (test setup only).
    fn raze(g: &mut Game, team: Team, pred: impl Fn(StructureKind) -> bool) {
        for u in &mut g.units {
            if let (Some(t), UnitKind::Structure(s)) = (u.team, &u.kind)
                && t == team
                && pred(s.kind)
            {
                u.alive = false;
                u.hp = 0.0;
            }
        }
    }

    fn tower_pos(g: &Game, team: Team, kind: StructureKind) -> Vec2 {
        g.unit(sid(g, team, kind)).unwrap().pos
    }

    /// A champion that no damage or regeneration changes noticeably.
    fn make_tank(g: &mut Game, seat: Seat) {
        let u = g.unit_mut(g.champion_id(seat)).unwrap();
        u.base.max_hp = 100_000.0;
        u.base.armor = 0.0;
        u.base.hp_regen = 0.0;
        u.stats.max_hp = 100_000.0;
        u.stats.armor = 0.0;
        u.hp = 100_000.0;
    }

    fn orders(g: &mut Game, seat: Seat, target: UnitId) {
        let order = StandingOrder::AttackUnit {
            target,
            cast: vec![],
        };
        g.issue(seat, Command::Order(order)).unwrap();
    }

    fn last_target(g: &Game, tower: UnitId) -> Option<UnitId> {
        match &g.unit(tower).unwrap().kind {
            UnitKind::Structure(s) => s.last_target,
            _ => unreachable!(),
        }
    }

    #[test]
    fn lane_towers_ordered_outer_inner_base() {
        let g = sandbox();
        for team in Team::ALL {
            let fountain = g.map.fountains[team.index()];
            for lane in Lane::ALL {
                let d = |tier| {
                    tower_pos(&g, team, StructureKind::Tower { lane, tier }).distance(fountain)
                };
                assert!(d(Outer) > d(Inner), "{team:?} {lane:?}");
                assert!(d(Inner) > d(Base), "{team:?} {lane:?}");
            }
        }
    }

    #[test]
    fn tower_shoots_minion_in_range() {
        let mut g = sandbox();
        let tower = tower_pos(&g, Team::Blue, MID_OUTER);
        let d = spawn_dummy(
            &mut g,
            Some(Team::Red),
            tower + Vec2::new(700.0, 0.0),
            10_000.0,
        );
        run_secs(&mut g, 2.0);
        assert!(hp(&g, d) < 10_000.0);
    }

    #[test]
    fn tower_ignores_minion_out_of_range_and_neutrals() {
        let mut g = sandbox();
        let tower = tower_pos(&g, Team::Blue, MID_OUTER);
        let far = spawn_dummy(
            &mut g,
            Some(Team::Red),
            tower + Vec2::new(1000.0, 0.0),
            1000.0,
        );
        let neutral = spawn_dummy(&mut g, None, tower + Vec2::new(0.0, 300.0), 1000.0);
        run_secs(&mut g, 3.0);
        assert_eq!((hp(&g, far), hp(&g, neutral)), (1000.0, 1000.0));
    }

    #[test]
    fn tower_minion_damage_uses_kind_fraction() {
        for kind in MinionKind::ALL {
            let mut g = sandbox();
            let tower = tower_pos(&g, Team::Blue, MID_OUTER);
            let at = tower + Vec2::new(300.0, 0.0);
            let m = spawn_minion(&mut g, Some(Team::Red), kind, at, 1000.0);
            run_secs(&mut g, 1.0); // one shot: the cooldown is longer than a second
            let want = g.balance().structures.tower_minion_damage_frac[kind.index()] * 1000.0;
            let lost = 1000.0 - hp(&g, m);
            assert!((lost - want).abs() < 0.01, "{kind:?}: {lost} vs {want}");
        }
    }

    #[test]
    fn tower_switches_to_champion_hitting_ally_champion() {
        let mut g = sandbox();
        let tower = sid(&g, Team::Blue, MID_OUTER);
        let pos = tower_pos(&g, Team::Blue, MID_OUTER);
        let minion = spawn_dummy(
            &mut g,
            Some(Team::Red),
            pos + Vec2::new(0.0, 500.0),
            100_000.0,
        );
        // Out of each other's attack range until Seat(5) is ordered to attack.
        place(&mut g, Seat(0), pos + Vec2::new(300.0, 0.0));
        place(&mut g, Seat(5), pos + Vec2::new(700.0, 0.0));
        make_tank(&mut g, Seat(0));
        make_tank(&mut g, Seat(5));
        run_secs(&mut g, 1.0);
        assert_eq!(last_target(&g, tower), Some(minion));
        let (blue, red) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        orders(&mut g, Seat(5), blue);
        let mut switched = false;
        for _ in 0..secs(4.0) {
            g.tick();
            switched |= last_target(&g, tower) == Some(red);
        }
        assert!(switched);
        assert!(hp(&g, blue) < 100_000.0);
    }

    #[test]
    fn tower_ignores_champion_that_hit_nobody_inside_its_range() {
        let mut g = sandbox();
        let tower = sid(&g, Team::Blue, MID_OUTER);
        let pos = tower_pos(&g, Team::Blue, MID_OUTER);
        let minion = spawn_dummy(
            &mut g,
            Some(Team::Red),
            pos + Vec2::new(0.0, 500.0),
            100_000.0,
        );
        // The victim stands outside the tower's range.
        place(&mut g, Seat(0), pos + Vec2::new(1500.0, 0.0));
        place(&mut g, Seat(5), pos + Vec2::new(300.0, 0.0));
        make_tank(&mut g, Seat(0));
        make_tank(&mut g, Seat(5));
        let blue = g.champion_id(Seat(0));
        g.apply_damage(blue, 10.0, DamageType::True, Some(g.champion_id(Seat(5))));
        run_secs(&mut g, 1.0);
        assert_eq!(last_target(&g, tower), Some(minion));
    }

    #[test]
    fn tower_ramp_capped() {
        let mut g = sandbox();
        let pos = tower_pos(&g, Team::Blue, MID_OUTER);
        place(&mut g, Seat(5), pos + Vec2::new(400.0, 0.0));
        make_tank(&mut g, Seat(5));
        let red = g.champion_id(Seat(5));
        let mut last = hp(&g, red);
        let mut hits = Vec::new();
        for _ in 0..secs(8.0) {
            g.tick();
            let now = hp(&g, red);
            if now < last {
                hits.push(last - now);
            }
            last = now;
        }
        assert!(hits.len() >= 5, "{hits:?}");
        for (hit, want) in hits.iter().zip([160.0, 224.0, 288.0, 352.0, 352.0]) {
            assert!((hit - want).abs() < 0.1, "{hits:?}");
        }
    }

    #[test]
    fn tower_ramp_resets_when_target_changes() {
        let mut g = sandbox();
        let tower = sid(&g, Team::Blue, MID_OUTER);
        let pos = tower_pos(&g, Team::Blue, MID_OUTER);
        place(&mut g, Seat(5), pos + Vec2::new(400.0, 0.0));
        make_tank(&mut g, Seat(5));
        run_secs(&mut g, 4.0);
        let ramp = |g: &Game| match &g.unit(tower).unwrap().kind {
            UnitKind::Structure(s) => s.ramp,
            _ => unreachable!(),
        };
        assert_eq!(ramp(&g), 3);
        place(&mut g, Seat(5), pos + Vec2::new(5000.0, 0.0));
        g.tick();
        assert_eq!(ramp(&g), 0);
    }

    #[test]
    fn tower_order_enforced() {
        let mut g = sandbox();
        let inner = sid(
            &g,
            Team::Blue,
            StructureKind::Tower {
                lane: Lane::Mid,
                tier: Inner,
            },
        );
        let full = hp(&g, inner);
        assert_eq!(g.apply_damage(inner, 500.0, DamageType::True, None), 0.0);
        assert_eq!(hp(&g, inner), full);
        destroy(&mut g, Team::Blue, MID_OUTER);
        assert!(g.apply_damage(inner, 500.0, DamageType::True, None) > 0.0);
        assert_eq!(hp(&g, inner), full - 500.0);
    }

    #[test]
    fn barracks_core_tower_core_vulnerability_chain() {
        let mut g = sandbox();
        let team = Team::Blue;
        let tower = |tier| StructureKind::Tower {
            lane: Lane::Top,
            tier,
        };
        let barracks = StructureKind::Barracks { lane: Lane::Top };
        let ct = |index| StructureKind::CoreTower { index };
        let vulnerable = |g: &Game, kind| is_vulnerable(g, sid(g, team, kind));
        let all = [
            tower(Outer),
            tower(Inner),
            tower(Base),
            barracks,
            ct(1),
            ct(2),
            StructureKind::Core,
        ];
        let flags = |g: &Game| all.map(|k| vulnerable(g, k));
        assert_eq!(flags(&g), [true, false, false, false, false, false, false]);
        destroy(&mut g, team, tower(Outer));
        assert_eq!(flags(&g), [false, true, false, false, false, false, false]);
        destroy(&mut g, team, tower(Inner));
        assert_eq!(flags(&g), [false, false, true, false, false, false, false]);
        destroy(&mut g, team, tower(Base));
        assert_eq!(flags(&g), [false, false, false, true, false, false, false]);
        destroy(&mut g, team, barracks);
        assert_eq!(flags(&g), [false, false, false, false, true, true, false]);
        destroy(&mut g, team, ct(1));
        assert_eq!(flags(&g), [false, false, false, false, false, true, false]);
        destroy(&mut g, team, ct(2));
        assert_eq!(flags(&g), [false, false, false, false, false, false, true]);
    }

    #[test]
    fn barracks_respawn_after_240s() {
        let mut g = sandbox();
        let kind = StructureKind::Barracks { lane: Lane::Top };
        raze(&mut g, Team::Blue, |k| {
            k == StructureKind::Tower {
                lane: Lane::Top,
                tier: Base,
            }
        });
        destroy(&mut g, Team::Blue, kind);
        let id = sid(&g, Team::Blue, kind);
        assert!(!alive(&g, id));
        assert!(g.events.iter().any(|(_, e)| matches!(
            e,
            Event::StructureDestroyed {
                team: Team::Blue,
                kind: k,
                ..
            } if *k == kind
        )));
        g.advance(secs(240.0) - 1);
        assert!(!alive(&g, id));
        g.tick();
        assert!(alive(&g, id));
        assert_eq!(hp(&g, id), g.unit(id).unwrap().stats.max_hp);
        assert!(g.events.iter().any(|(_, e)| *e
            == Event::BarracksRespawned {
                team: Team::Blue,
                lane: Lane::Top
            }));
    }

    /// Once every barracks of a team stands again, its core towers are invulnerable
    /// again, and one keeps the damage it took while exposed.
    #[test]
    fn barracks_respawn_protects_core_towers_again() {
        let mut g = sandbox();
        let team = Team::Blue;
        raze(&mut g, team, |k| {
            k == StructureKind::Tower {
                lane: Lane::Top,
                tier: Base,
            }
        });
        destroy(&mut g, team, StructureKind::Barracks { lane: Lane::Top });
        let ct = sid(&g, team, StructureKind::CoreTower { index: 1 });
        let full = hp(&g, ct);
        assert!(is_vulnerable(&g, ct));
        assert_eq!(g.apply_damage(ct, 500.0, DamageType::True, None), 500.0);
        g.advance(secs(240.0));
        assert!(!is_vulnerable(&g, ct));
        assert_eq!(g.apply_damage(ct, 500.0, DamageType::True, None), 0.0);
        assert_eq!(hp(&g, ct), full - 500.0);
    }

    /// Structures next to each other in the order of destruction never fall on one
    /// tick, whichever is hit first: the next one stays invulnerable until the death
    /// phase settles the one before it. Core towers do not guard each other, so both
    /// can fall on one tick, but the core they guard takes nothing on that tick.
    #[test]
    fn adjacent_structures_never_fall_on_the_same_tick() {
        let tower = |tier| StructureKind::Tower {
            lane: Lane::Mid,
            tier,
        };
        for hit_first in [Outer, Inner] {
            let mut g = sandbox();
            let (outer, inner) = (
                sid(&g, Team::Blue, tower(Outer)),
                sid(&g, Team::Blue, tower(Inner)),
            );
            let order = if hit_first == Outer {
                [outer, inner]
            } else {
                [inner, outer]
            };
            for id in order {
                g.apply_damage(id, 1.0e6, DamageType::True, None);
            }
            g.tick();
            assert!(!alive(&g, outer), "{hit_first:?} first");
            assert_eq!(
                hp(&g, inner),
                g.unit(inner).unwrap().stats.max_hp,
                "{hit_first:?} first"
            );
            assert!(is_vulnerable(&g, inner), "{hit_first:?} first");
        }
        let mut g = sandbox();
        raze(&mut g, Team::Blue, |k| {
            k == StructureKind::Barracks { lane: Lane::Top }
        });
        let ct = |index| sid(&g, Team::Blue, StructureKind::CoreTower { index });
        let (ct1, ct2, core) = (ct(1), ct(2), sid(&g, Team::Blue, StructureKind::Core));
        for id in [ct1, ct2, core] {
            g.apply_damage(id, 1.0e6, DamageType::True, None);
        }
        g.tick();
        assert!(!alive(&g, ct1) && !alive(&g, ct2));
        assert_eq!(hp(&g, core), g.unit(core).unwrap().stats.max_hp);
        assert!(g.outcome.is_none());
    }

    #[test]
    fn fountain_heals_and_kills() {
        let mut g = sandbox();
        let fountain = g.map.fountains[0];
        place(&mut g, Seat(0), fountain);
        let id = g.champion_id(Seat(0));
        let max = g.champion(Seat(0)).stats.max_hp;
        g.unit_mut(id).unwrap().hp = max / 2.0;
        g.unit_mut(id).unwrap().mana = g.champion(Seat(0)).stats.max_mana / 2.0;
        run_secs(&mut g, 5.0);
        let c = g.champion(Seat(0));
        assert_eq!(c.hp, max);
        assert_eq!(c.mana, c.stats.max_mana);

        place(&mut g, Seat(5), fountain);
        run_secs(&mut g, 1.5);
        assert!(!g.champion(Seat(5)).alive);
    }

    #[test]
    fn fountain_burns_enemy_minions_but_not_allies() {
        let mut g = sandbox();
        let fountain = g.map.fountains[0];
        let enemy = spawn_dummy(&mut g, Some(Team::Red), fountain, 5000.0);
        let ally = spawn_dummy(&mut g, Some(Team::Blue), fountain, 5000.0);
        run_secs(&mut g, 1.0);
        assert!(!alive(&g, enemy) || hp(&g, enemy) < 5000.0);
        assert_eq!(hp(&g, ally), 5000.0);
    }

    #[test]
    fn tower_kill_pays_each_member() {
        let mut g = sandbox();
        let before: Vec<f32> = Seat::ALL.map(|s| g.champion_state(s).gold).to_vec();
        let tower = sid(&g, Team::Blue, MID_OUTER);
        let killer = g.champion_id(Seat(5));
        g.apply_damage(tower, 1.0e6, DamageType::True, Some(killer));
        g.tick();
        for s in Seat::ALL {
            let delta = g.champion_state(s).gold - before[s.0 as usize];
            let want = if s.team() == Team::Red { 150.0 } else { 0.0 };
            assert_eq!(delta, want, "{s:?}");
        }
        assert_eq!(g.teams[Team::Red.index()].structures_destroyed, 1);
        assert_eq!(g.teams[Team::Red.index()].gold_earned, 750.0);
        assert_eq!(g.teams[Team::Blue.index()].structures_destroyed, 0);
        assert!(g.events.iter().any(|(_, e)| matches!(
            e,
            Event::StructureDestroyed {
                by: Some(Seat(5)),
                ..
            }
        )));
    }

    /// A structure that falls emits one `StructureDestroyed` on its death tick, naming
    /// its team, its kind, and the enemy champion credited (none without one); one that
    /// cannot be damaged yet emits nothing.
    #[test]
    fn structure_destroyed_is_emitted_once_on_the_death_tick() {
        let mut g = sandbox();
        let red = g.champion_id(Seat(5));
        let mid_inner = StructureKind::Tower {
            lane: Lane::Mid,
            tier: Inner,
        };
        let inner = sid(&g, Team::Blue, mid_inner);
        g.apply_damage(inner, 1.0e6, DamageType::True, Some(red));
        let outer = sid(&g, Team::Blue, MID_OUTER);
        g.apply_damage(outer, 1.0e6, DamageType::True, Some(red));
        let outer_at = g.tick;
        g.advance(20);
        assert!(alive(&g, inner) && !alive(&g, outer));
        g.apply_damage(inner, 1.0e6, DamageType::True, None);
        let inner_at = g.tick;
        g.advance(20);
        let destroyed: Vec<_> = (g.events.iter())
            .filter(|(_, e)| matches!(e, Event::StructureDestroyed { .. }))
            .cloned()
            .collect();
        let event = |kind, by| Event::StructureDestroyed {
            team: Team::Blue,
            kind,
            by,
        };
        assert_eq!(
            destroyed,
            vec![
                (outer_at, event(MID_OUTER, Some(Seat(5)))),
                (inner_at, event(mid_inner, None)),
            ]
        );
    }

    /// The `by` of the first `StructureDestroyed` after the given sources land lethal
    /// hits on Blue's mid outer tower in one tick, in the given order.
    fn destroyed_by(g: &mut Game, sources: &[UnitId]) -> Option<Seat> {
        let tower = sid(g, Team::Blue, MID_OUTER);
        g.unit_mut(tower).unwrap().hp = 10.0;
        for &source in sources {
            g.apply_damage(tower, 100.0, DamageType::True, Some(source));
        }
        g.tick();
        let by = g.events.iter().find_map(|(_, e)| match e {
            Event::StructureDestroyed { by, .. } => Some(*by),
            _ => None,
        });
        by.expect("the tower fell")
    }

    /// Same-tick lethal hits on a structure credit it the way kill credit does
    /// (`economy::credit_kill`): an enemy champion over a minion, and among champions
    /// one chosen by `ties::pick`, whatever order the hits landed in.
    #[test]
    fn structure_destroyed_credit_ignores_hit_order() {
        let both = |g: &mut Game| {
            let at = tower_pos(g, Team::Blue, MID_OUTER) + Vec2::new(300.0, 0.0);
            let minion = spawn_dummy(g, Some(Team::Red), at, 100.0);
            [minion, g.champion_id(Seat(5))]
        };
        let mut g = sandbox();
        let [minion, champion] = both(&mut g);
        assert_eq!(destroyed_by(&mut g, &[minion, champion]), Some(Seat(5)));
        let mut g = sandbox();
        let [minion, champion] = both(&mut g);
        assert_eq!(destroyed_by(&mut g, &[champion, minion]), Some(Seat(5)));
        // A minion alone is no champion's kill.
        let mut g = sandbox();
        let [minion, _] = both(&mut g);
        assert_eq!(destroyed_by(&mut g, &[minion]), None);
        // Two champions: the same one whichever hit first.
        let champions = |g: &Game| [Seat(5), Seat(6)].map(|s| g.champion_id(s));
        let mut g = sandbox();
        let in_order = champions(&g);
        let first = destroyed_by(&mut g, &in_order);
        let mut g = sandbox();
        let mut reversed = champions(&g);
        reversed.reverse();
        assert_eq!(destroyed_by(&mut g, &reversed), first);
        assert!(first.is_some());
    }

    #[test]
    fn tower_last_hit_gives_no_gold() {
        let mut g = sandbox();
        let red_tower = tower_pos(&g, Team::Red, MID_OUTER);
        let near = red_tower + Vec2::new(300.0, 0.0);
        place(&mut g, Seat(5), near);
        hold_fire(&mut g, Seat(5));
        let minion = spawn_dummy(
            &mut g,
            Some(Team::Blue),
            near + Vec2::new(0.0, 200.0),
            100.0,
        );
        let gold = g.champion_state(Seat(5)).gold;
        run_secs(&mut g, 5.0);
        assert!(g.unit(minion).is_none());
        assert_eq!(g.champion_state(Seat(5)).gold, gold);
    }

    #[test]
    fn core_destroyed_ends_game() {
        let mut g = sandbox();
        raze(&mut g, Team::Red, |k| {
            matches!(k, StructureKind::CoreTower { .. })
        });
        let core = sid(&g, Team::Red, StructureKind::Core);
        let killer = g.champion_id(Seat(0));
        g.apply_damage(core, 1.0e6, DamageType::True, Some(killer));
        g.tick();
        let outcome = g.outcome.expect("game over");
        assert_eq!(outcome.winner, Some(Team::Blue));
        assert_eq!(outcome.reason, EndReason::CoreDestroyed);
        assert!(g.events.iter().any(|(_, e)| *e == Event::GameOver(outcome)));
        let t = g.tick;
        let events = g.events.len();
        g.advance(50);
        assert_eq!((g.tick, g.events.len()), (t, events));
        assert_eq!(outcome.tick, t);
    }

    #[test]
    fn core_is_invulnerable_while_core_towers_stand() {
        let mut g = sandbox();
        let core = sid(&g, Team::Red, StructureKind::Core);
        g.apply_damage(core, 1.0e6, DamageType::True, None);
        g.tick();
        assert!(g.outcome.is_none() && alive(&g, core));
    }

    #[test]
    fn both_cores_same_tick_is_draw() {
        let mut g = sandbox();
        for team in Team::ALL {
            raze(&mut g, team, |k| {
                matches!(k, StructureKind::CoreTower { .. })
            });
        }
        for team in Team::ALL {
            let core = sid(&g, team, StructureKind::Core);
            g.unit_mut(core).unwrap().hp = 1.0;
            g.apply_damage(core, 100.0, DamageType::True, None);
        }
        g.tick();
        let outcome = g.outcome.expect("game over");
        assert_eq!(outcome.winner, None);
        assert_eq!(outcome.reason, EndReason::CoreDestroyed);
    }

    fn capped_game() -> Game {
        Game::new(GameConfig {
            max_game_secs: 10,
            ..GameConfig::sandbox(0)
        })
    }

    #[test]
    fn time_cap_tiebreak() {
        let mut g = capped_game();
        destroy(&mut g, Team::Red, MID_OUTER);
        g.advance(secs(10.0));
        let outcome = g.outcome.expect("time cap");
        assert_eq!(outcome.winner, Some(Team::Blue));
        assert_eq!(outcome.reason, EndReason::TimeCap);
        assert_eq!(g.tick, secs(10.0));
        assert_eq!(outcome.tick, secs(10.0));
    }

    #[test]
    fn time_cap_falls_back_to_gold_then_draw() {
        let mut g = capped_game();
        g.advance(secs(10.0));
        assert_eq!(
            g.outcome.map(|o| (o.winner, o.reason)),
            Some((None, EndReason::TimeCap))
        );

        let mut g = capped_game();
        g.teams[Team::Red.index()].gold_earned += 1.0;
        g.advance(secs(10.0));
        assert_eq!(g.outcome.and_then(|o| o.winner), Some(Team::Red));

        // Gold counts in whole pieces, so float rounding between two near-mirrored
        // games decides nothing.
        let mut g = capped_game();
        g.teams[Team::Red.index()].gold_earned += 0.25;
        g.advance(secs(10.0));
        let [blue, red] = g.teams.clone().map(|t| t.gold_earned);
        assert!(red > blue && red.floor() == blue.floor(), "{blue} {red}");
        assert_eq!(g.outcome.map(|o| o.winner), Some(None));
    }

    #[test]
    fn structures_beat_gold_in_the_tiebreak() {
        let mut g = capped_game();
        g.teams[Team::Red.index()].gold_earned += 5000.0;
        g.teams[Team::Blue.index()].structures_destroyed = 1;
        g.advance(secs(10.0));
        assert_eq!(g.outcome.and_then(|o| o.winner), Some(Team::Blue));
    }

    /// Two enemy minions equally near a tower, spawned in either order: the tower
    /// shoots the same one whatever their internal ids, and the mirror tower the
    /// mirror-image one.
    #[test]
    fn tied_tower_targets_ignore_ids_and_mirror_across_teams() {
        let target = |team: Team, reversed: bool| {
            let side = |p: Vec2| match team {
                Team::Blue => p,
                Team::Red => crate::map::mirror(p),
            };
            let mut g = sandbox();
            let at = tower_pos(&g, Team::Blue, MID_OUTER);
            let mut spots = [at + Vec2::new(400.0, 0.0), at + Vec2::new(0.0, 400.0)];
            if reversed {
                spots.reverse();
            }
            for p in spots {
                spawn_dummy(&mut g, Some(team.other()), side(p), 1e6);
            }
            let tower = sid(&g, team, MID_OUTER);
            g.tick();
            side(g.unit(last_target(&g, tower).unwrap()).unwrap().pos)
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
    fn towers_of_both_teams_shoot_on_the_same_tick() {
        let mut g = sandbox();
        let blue = tower_pos(&g, Team::Blue, MID_OUTER);
        let red = tower_pos(&g, Team::Red, MID_OUTER);
        let on_red = spawn_dummy(
            &mut g,
            Some(Team::Blue),
            red + Vec2::new(-300.0, 0.0),
            10_000.0,
        );
        let on_blue = spawn_dummy(
            &mut g,
            Some(Team::Red),
            blue + Vec2::new(300.0, 0.0),
            10_000.0,
        );
        for _ in 0..secs(5.0) {
            g.tick();
            // The shots kill both on the same tick, removing both.
            assert_eq!(g.unit(on_red).map(|u| u.hp), g.unit(on_blue).map(|u| u.hp));
        }
        assert!(g.unit(on_red).is_none_or(|u| u.hp < 10_000.0));
    }

    #[test]
    fn gold_grants_accumulate_in_team_stats() {
        let mut g = sandbox();
        run_secs(&mut g, 61.0);
        let per_team: Vec<f32> = Team::ALL.map(|t| g.teams[t.index()].gold_earned).to_vec();
        assert!((per_team[0] - per_team[1]).abs() < 0.01);
        let seats: f32 = Seat::ALL
            .into_iter()
            .filter(|s| s.team() == Team::Blue)
            .map(|s| g.champion_state(s).log.gold_earned)
            .sum();
        assert!((per_team[0] - seats).abs() < 0.01);
        assert!(seats > 0.0);
    }
}
