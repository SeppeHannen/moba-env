//! Gold, experience, levels, and respawns.

use crate::balance::EconomyBalance;
use crate::game::{Game, spawn_point};
use crate::stats::{StatMods, effective_stats};
use crate::types::{Seat, Tick, UnitId, secs};
use crate::unit::{AttackState, MinionKind, Unit, UnitKind};

/// Champions stop leveling here (a fixed rule of the game).
pub const MAX_LEVEL: u8 = 18;

/// Experience needed to go from `level` to `level + 1`.
pub fn xp_to_next(b: &EconomyBalance, level: u8) -> f32 {
    b.xp_base + b.xp_step * f32::from(level.saturating_sub(1))
}

/// Experience for killing a champion of `victim_level`, before it is split.
pub fn champion_kill_xp(b: &EconomyBalance, victim_level: u8) -> f32 {
    b.kill_xp_base + b.kill_xp_per_level * f32::from(victim_level)
}

/// Seconds a champion of `level` stays dead when it dies `game_secs` into the match.
pub fn respawn_secs(b: &EconomyBalance, level: u8, game_secs: f32) -> f32 {
    let late_mins = (game_secs / 60.0 - b.respawn_late_start_mins).max(0.0);
    (b.respawn_base_secs + b.respawn_per_level_secs * f32::from(level))
        * (1.0 + b.respawn_late_per_min * late_mins)
}

/// Gives `amount` gold to the champion in `seat`.
pub(crate) fn grant_gold(game: &mut Game, seat: Seat, amount: f32) {
    let id = game.champion_id(seat);
    if let Some(c) = game.unit_mut(id).and_then(Unit::champion_mut) {
        c.gold += amount;
        c.log.gold_earned += amount;
    }
}

/// Gives `amount` experience to the champion in `seat`, leveling it up as often as the
/// amount allows (one skill point per level). Leveling raises stats and keeps the
/// HP and mana ratios.
pub(crate) fn grant_xp(game: &mut Game, seat: Seat, amount: f32) {
    let balance = std::sync::Arc::clone(&game.config.balance);
    let id = game.champion_id(seat);
    let Some(u) = game.unit_mut(id) else { return };
    let Some(c) = u.champion_mut() else { return };
    let start_level = c.level;
    c.xp += amount.max(0.0);
    while c.level < MAX_LEVEL && c.xp >= xp_to_next(&balance.economy, c.level) {
        c.xp -= xp_to_next(&balance.economy, c.level);
        c.level += 1;
        c.skill_points += 1;
    }
    if c.level == MAX_LEVEL {
        c.xp = 0.0;
    }
    let (level, champ) = (c.level, c.champ);
    if level == start_level {
        return;
    }
    let hp_ratio = u.hp / u.stats.max_hp;
    let mana_ratio = u.mana / u.stats.max_mana;
    u.base = balance.champion(champ).stats_at(level);
    u.stats = effective_stats(&balance.combat, &u.base, &u.mods(), u.strongest_slow());
    u.hp = hp_ratio * u.stats.max_hp;
    u.mana = mana_ratio * u.stats.max_mana;
}

/// Experience from `amount` shared among `n` champions: all of it for one, a fraction
/// of it each for more.
fn shared_xp(b: &EconomyBalance, amount: f32, n: usize) -> f32 {
    if n == 1 {
        amount
    } else {
        amount * b.xp_share_factor
    }
}

fn within_window(game: &Game, hit: Tick) -> bool {
    game.tick.saturating_sub(hit) <= secs(game.balance().economy.assist_window_secs)
}

/// Settles the death of a champion: kill and assist gold, experience, logs, and the
/// respawn timer. Returns the credited killer and the assisters for the event.
pub(crate) fn champion_died(
    game: &mut Game,
    victim: UnitId,
    source: Option<UnitId>,
) -> (Option<Seat>, Vec<Seat>) {
    let balance = std::sync::Arc::clone(&game.config.balance);
    let b = &balance.economy;
    let now = game.tick;
    let game_secs = game.game_secs();
    let v = game.unit(victim).expect("victim exists");
    let (victim_pos, victim_team) = (v.pos, v.team);
    let vc = v.champion().expect("victim is a champion");
    let (level, damaged_by) = (vc.level, vc.last_damaged_by);

    let recent: Vec<(Seat, Tick)> = Seat::ALL
        .into_iter()
        .filter_map(|s| {
            damaged_by[s.0 as usize]
                .filter(|&t| within_window(game, t))
                .map(|t| (s, t))
        })
        .collect();
    let direct = source
        .and_then(|s| game.unit(s))
        .filter(|k| k.team != victim_team)
        .and_then(Unit::seat);
    // The latest hit wins; on a tie the lowest seat does.
    let latest = recent
        .iter()
        .fold(None, |best: Option<(Seat, Tick)>, &(s, t)| match best {
            Some((_, bt)) if bt >= t => best,
            _ => Some((s, t)),
        })
        .map(|(s, _)| s);
    let killer = direct.or(latest);
    let assisters: Vec<Seat> = recent
        .iter()
        .map(|&(s, _)| s)
        .filter(|&s| Some(s) != killer)
        .collect();

    if let Some(killer) = killer {
        grant_gold(game, killer, b.kill_gold);
        for &a in &assisters {
            grant_gold(game, a, b.assist_pool / assisters.len() as f32);
        }
        // The killer always shares; assisters must be near the victim.
        let mut sharers = vec![killer];
        sharers.extend(
            assisters
                .iter()
                .copied()
                .filter(|&a| game.champion(a).pos.distance(victim_pos) <= b.xp_share_radius),
        );
        let each = champion_kill_xp(b, level) / sharers.len() as f32;
        for s in sharers {
            grant_xp(game, s, each);
        }
        if let Some(c) = game
            .unit_mut(game.champion_id(killer))
            .and_then(Unit::champion_mut)
        {
            c.log.kills += 1;
        }
        for &a in &assisters {
            if let Some(c) = game
                .unit_mut(game.champion_id(a))
                .and_then(Unit::champion_mut)
            {
                c.log.assists += 1;
            }
        }
    }

    let respawn_at = now + secs(respawn_secs(b, level, game_secs));
    let c = game
        .unit_mut(victim)
        .and_then(Unit::champion_mut)
        .expect("victim is a champion");
    c.log.deaths += 1;
    c.respawn_at = Some(respawn_at);
    c.recall_done_at = None;
    c.last_damaged_by = [None; 10];
    (killer, assisters)
}

/// Settles the death of a minion: last-hit gold to a champion who landed the killing
/// blow, and experience shared among living enemy champions nearby.
pub(crate) fn minion_died(game: &mut Game, minion: UnitId, source: Option<UnitId>) {
    let balance = std::sync::Arc::clone(&game.config.balance);
    let b = &balance.economy;
    let m = game.unit(minion).expect("minion exists");
    let (pos, team) = (m.pos, m.team);
    let UnitKind::Minion(state) = &m.kind else {
        return;
    };
    let kind: MinionKind = state.kind;
    let Some(team) = team else { return };
    let last_hitter = source
        .and_then(|s| game.unit(s))
        .filter(|k| k.team != Some(team))
        .and_then(Unit::seat);
    if let Some(seat) = last_hitter {
        grant_gold(game, seat, b.minion_gold[kind.index()]);
        if let Some(c) = game
            .unit_mut(game.champion_id(seat))
            .and_then(Unit::champion_mut)
        {
            c.log.minion_kills += 1;
        }
    }
    let near: Vec<Seat> = Seat::ALL
        .into_iter()
        .filter(|s| s.team() != team)
        .filter(|&s| {
            let c = game.champion(s);
            c.alive && c.pos.distance(pos) <= b.xp_share_radius
        })
        .collect();
    if near.is_empty() {
        return;
    }
    let each = shared_xp(b, b.minion_xp[kind.index()], near.len());
    for s in near {
        grant_xp(game, s, each);
    }
}

/// Passive income for every champion and respawn of champions whose timer ran out.
pub(crate) fn spawn_phase(game: &mut Game) {
    let balance = std::sync::Arc::clone(&game.config.balance);
    let b = &balance.economy;
    if game.tick >= secs(b.passive_gold_start_secs) {
        for seat in Seat::ALL {
            grant_gold(game, seat, b.passive_gold_per_sec * crate::types::DT);
        }
    }
    for seat in Seat::ALL {
        let due = game
            .champion_state(seat)
            .respawn_at
            .is_some_and(|t| game.tick >= t);
        if due {
            respawn(game, seat);
        }
    }
}

fn respawn(game: &mut Game, seat: Seat) {
    let balance = std::sync::Arc::clone(&game.config.balance);
    let pos = spawn_point(&game.map, seat);
    let now = game.tick;
    let id = game.champion_id(seat);
    let u = game.unit_mut(id).expect("champions are never removed");
    u.alive = true;
    u.pos = pos;
    u.statuses.clear();
    u.stats = effective_stats(&balance.combat, &u.base, &StatMods::default(), 0.0);
    u.hp = u.stats.max_hp;
    u.mana = u.stats.max_mana;
    u.path.clear();
    u.path_goal = None;
    u.attack = AttackState {
        next_attack_at: now,
        ..AttackState::default()
    };
    let c = u.champion_mut().expect("champion state");
    c.respawn_at = None;
    c.order = crate::orders::StandingOrder::Hold;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::balance::Balance;
    use crate::events::Event;
    use crate::math::Vec2;
    use crate::orders::{Command, StandingOrder};
    use crate::stats::DamageType;
    use crate::testkit::*;
    use crate::types::Team;

    fn kill_with(g: &mut Game, killer: Seat, victim: UnitId) {
        let k = g.champion_id(killer);
        g.apply_damage(victim, 100_000.0, DamageType::True, Some(k));
    }

    fn gold(g: &Game, s: u8) -> f32 {
        g.champion_state(Seat(s)).gold
    }

    #[test]
    fn starting_and_passive_gold() {
        let mut g = sandbox();
        assert_eq!(g.champion_state(Seat(0)).gold, 500.0);
        run_secs(&mut g, 60.0);
        assert_eq!(g.champion_state(Seat(0)).gold, 500.0);
        run_secs(&mut g, 10.0);
        assert!((g.champion_state(Seat(0)).gold - 520.0).abs() < 0.01);
    }

    #[test]
    fn xp_curve_and_cap() {
        let b = Balance::default();
        assert_eq!(xp_to_next(&b.economy, 1), 180.0);
        assert_eq!(xp_to_next(&b.economy, 2), 280.0);
        let mut g = sandbox();
        assert_eq!(g.champion_state(Seat(0)).level, 1);
        assert_eq!(g.champion_state(Seat(0)).skill_points, 1);
        grant_xp(&mut g, Seat(0), 1_000_000.0);
        assert_eq!(g.champion_state(Seat(0)).level, 18);
        assert_eq!(g.champion_state(Seat(0)).skill_points, 18);
    }

    #[test]
    fn level_up_raises_stats_keeps_hp_ratio() {
        let mut g = sandbox();
        let id = g.champion_id(Seat(0));
        let def = g
            .balance()
            .champion(g.champion_state(Seat(0)).champ)
            .clone();
        let max = g.champion(Seat(0)).stats.max_hp;
        g.unit_mut(id).unwrap().hp = max / 2.0;
        grant_xp(&mut g, Seat(0), 180.0);
        let u = g.champion(Seat(0));
        assert_eq!(g.champion_state(Seat(0)).level, 2);
        assert_eq!(u.stats.max_hp, def.base.max_hp + def.growth.max_hp);
        assert_eq!(u.base.ad, def.base.ad + def.growth.ad);
        assert!((u.hp / u.stats.max_hp - 0.5).abs() < 1e-4);
    }

    #[test]
    fn last_hit_gold_to_killer_only() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        place(&mut g, Seat(1), p + Vec2::new(100.0, 0.0));
        let m = spawn_minion(
            &mut g,
            Some(Team::Red),
            MinionKind::Melee,
            p + Vec2::new(0.0, 150.0),
            100.0,
        );
        kill_with(&mut g, Seat(0), m);
        g.tick();
        let b = Balance::default().economy;
        assert_eq!(
            gold(&g, 0),
            500.0 + b.minion_gold[MinionKind::Melee.index()]
        );
        assert_eq!(gold(&g, 1), 500.0);
        for s in [0, 1] {
            assert!((g.champion_state(Seat(s)).xp - 39.0).abs() < 1e-3);
        }
        assert_eq!(g.champion_state(Seat(0)).log.minion_kills, 1);
        assert_eq!(g.champion_state(Seat(0)).log.gold_earned, 21.0);
        // Far-away champions and the minion's own team get nothing.
        assert_eq!(g.champion_state(Seat(5)).xp, 0.0);
        assert_eq!(g.champion_state(Seat(2)).xp, 0.0);
    }

    #[test]
    fn minion_kinds_pay_their_own_rewards() {
        let b = Balance::default().economy;
        for kind in MinionKind::ALL {
            let mut g = sandbox();
            let p = open_point(0);
            place(&mut g, Seat(0), p);
            let m = spawn_minion(
                &mut g,
                Some(Team::Red),
                kind,
                p + Vec2::new(0.0, 150.0),
                100.0,
            );
            kill_with(&mut g, Seat(0), m);
            g.tick();
            assert_eq!(gold(&g, 0), 500.0 + b.minion_gold[kind.index()]);
            assert_eq!(g.champion_state(Seat(0)).xp, b.minion_xp[kind.index()]);
        }
    }

    #[test]
    fn minion_killed_by_minion_gives_xp_no_gold() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        let victim = spawn_minion(
            &mut g,
            Some(Team::Red),
            MinionKind::Melee,
            p + Vec2::new(0.0, 150.0),
            100.0,
        );
        let killer = spawn_minion(
            &mut g,
            Some(Team::Blue),
            MinionKind::Melee,
            p + Vec2::new(0.0, 250.0),
            100.0,
        );
        g.apply_damage(victim, 1000.0, DamageType::True, Some(killer));
        g.tick();
        assert_eq!(gold(&g, 0), 500.0);
        assert_eq!(g.champion_state(Seat(0)).xp, 60.0);
    }

    #[test]
    fn xp_ignores_champions_beyond_the_share_radius() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        place(&mut g, Seat(1), p + Vec2::new(1500.0, 0.0));
        let m = spawn_minion(
            &mut g,
            Some(Team::Red),
            MinionKind::Caster,
            p + Vec2::new(0.0, 100.0),
            100.0,
        );
        kill_with(&mut g, Seat(0), m);
        g.tick();
        assert_eq!(g.champion_state(Seat(0)).xp, 30.0);
        assert_eq!(g.champion_state(Seat(1)).xp, 0.0);
    }

    #[test]
    fn kill_and_assist_gold() {
        let mut g = sandbox();
        let p = open_point(0);
        for s in [0, 1, 2, 5] {
            place(&mut g, Seat(s), p);
        }
        let victim = g.champion_id(Seat(5));
        for s in [1, 2] {
            let id = g.champion_id(Seat(s));
            g.apply_damage(victim, 10.0, DamageType::True, Some(id));
        }
        g.advance(20);
        kill_with(&mut g, Seat(0), victim);
        g.tick();
        assert_eq!(gold(&g, 0), 800.0);
        assert_eq!(gold(&g, 1), 575.0);
        assert_eq!(gold(&g, 2), 575.0);
        assert_eq!(gold(&g, 3), 500.0);
        assert_eq!(gold(&g, 5), 500.0);
        let log = |s: u8| g.champion_state(Seat(s)).log.clone();
        assert_eq!((log(0).kills, log(1).assists, log(2).assists), (1, 1, 1));
        assert_eq!(log(5).deaths, 1);
        // 140 + 30 * 1 split three ways.
        for s in [0, 1, 2] {
            assert!((g.champion_state(Seat(s)).xp - 170.0 / 3.0).abs() < 1e-3);
        }
        assert!(g.events.iter().any(|(_, e)| matches!(
            e,
            Event::ChampionKilled { victim: Seat(5), killer: Some(Seat(0)), assists } if assists == &vec![Seat(1), Seat(2)]
        )));
    }

    #[test]
    fn stale_damage_is_not_an_assist() {
        let mut g = sandbox();
        let victim = g.champion_id(Seat(5));
        let helper = g.champion_id(Seat(1));
        g.apply_damage(victim, 10.0, DamageType::True, Some(helper));
        run_secs(&mut g, 10.5);
        kill_with(&mut g, Seat(0), victim);
        g.tick();
        assert_eq!(gold(&g, 0), 800.0);
        assert_eq!(gold(&g, 1), 500.0);
    }

    #[test]
    fn non_champion_kill_credits_recent_damager() {
        let mut g = sandbox();
        let victim = g.champion_id(Seat(5));
        let a = g.champion_id(Seat(0));
        let b = g.champion_id(Seat(1));
        g.apply_damage(victim, 10.0, DamageType::True, Some(a));
        g.advance(5);
        g.apply_damage(victim, 10.0, DamageType::True, Some(b));
        g.advance(5);
        g.apply_damage(victim, 100_000.0, DamageType::True, None);
        g.tick();
        assert_eq!(gold(&g, 1), 800.0);
        assert_eq!(gold(&g, 0), 650.0);
        assert!(g.events.iter().any(|(_, e)| matches!(
            e,
            Event::ChampionKilled {
                killer: Some(Seat(1)),
                ..
            }
        )));
    }

    #[test]
    fn unattributed_death_pays_nothing() {
        let mut g = sandbox();
        let victim = g.champion_id(Seat(5));
        g.apply_damage(victim, 100_000.0, DamageType::True, None);
        g.tick();
        for s in 0..5 {
            assert_eq!(gold(&g, s), 500.0);
        }
        assert_eq!(g.champion_state(Seat(5)).log.deaths, 1);
        assert!(g.champion_state(Seat(5)).respawn_at.is_some());
    }

    #[test]
    fn mutual_kill_same_tick() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        place(&mut g, Seat(5), p + Vec2::new(100.0, 0.0));
        for s in [0, 5] {
            let id = g.champion_id(Seat(s));
            g.unit_mut(id).unwrap().hp = 1.0;
        }
        for (s, t) in [(0, 5), (5, 0)] {
            let target = g.champion_id(Seat(t));
            let order = StandingOrder::AttackUnit {
                target,
                cast: vec![],
            };
            g.issue(Seat(s), Command::Order(order)).unwrap();
        }
        run_secs(&mut g, 3.0);
        assert!(!g.champion(Seat(0)).alive || g.champion_state(Seat(0)).respawn_at.is_some());
        let kills: Vec<_> = g
            .events
            .iter()
            .filter(|(_, e)| matches!(e, Event::ChampionKilled { .. }))
            .collect();
        assert_eq!(kills.len(), 2);
        assert_eq!(kills[0].0, kills[1].0);
        assert_eq!(gold(&g, 0), 800.0);
        assert_eq!(gold(&g, 5), 800.0);
    }

    #[test]
    fn respawn_timing() {
        let b = Balance::default();
        assert_eq!(respawn_secs(&b.economy, 1, 300.0), 6.5);
        assert!((respawn_secs(&b.economy, 10, 1500.0) - 31.9).abs() < 0.01);
    }

    #[test]
    fn respawn_in_fountain_full_hp() {
        let mut g = sandbox();
        place(&mut g, Seat(0), open_point(0));
        g.issue(
            Seat(0),
            Command::Order(StandingOrder::MoveTo(open_point(1))),
        )
        .unwrap();
        let victim = g.champion_id(Seat(0));
        kill_with(&mut g, Seat(5), victim);
        g.tick();
        assert!(!g.champion(Seat(0)).alive);
        run_secs(&mut g, 6.0);
        assert!(!g.champion(Seat(0)).alive);
        g.advance(secs(0.5) + 1);
        let u = g.champion(Seat(0));
        assert!(u.alive);
        assert_eq!(u.pos, spawn_point(&g.map, Seat(0)));
        assert_eq!(u.hp, u.stats.max_hp);
        assert_eq!(u.mana, u.stats.max_mana);
        assert_eq!(g.champion_state(Seat(0)).order, StandingOrder::Hold);
        assert_eq!(g.champion_state(Seat(0)).respawn_at, None);
    }
}
