//! Gold, experience, levels, and respawns.

use crate::balance::EconomyBalance;
use crate::game::{Game, spawn_point};
use crate::items;
use crate::stats::effective_stats;
use crate::ties::{self, Site};
use crate::types::{Seat, Tick, UnitId, secs};
use crate::unit::{AttackState, MinionKind, MonsterKind, Unit, UnitKind};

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
        game.teams[seat.team().index()].gold_earned += amount;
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
    let (old_hp, old_mana) = (u.hp, u.mana);
    let (old_max_hp, old_max_mana) = (u.stats.max_hp, u.stats.max_mana);
    u.base = balance.champion(champ).stats_at(level);
    let mods = u.mods() + items::persistent_mods(&balance, u);
    u.stats = effective_stats(&balance.combat, &u.base, &mods, u.strongest_slow());
    u.hp = keep_ratio(old_hp, old_max_hp, u.stats.max_hp);
    u.mana = keep_ratio(old_mana, old_max_mana, u.stats.max_mana);
}

/// `value` out of `old_max`, rescaled to `new_max`. With no old maximum there is no
/// ratio to keep, so the value stays (capped at the new maximum).
fn keep_ratio(value: f32, old_max: f32, new_max: f32) -> f32 {
    if old_max > 0.0 {
        value / old_max * new_max
    } else {
        value.min(new_max)
    }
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

/// What settling a champion's death reads, captured before any death in the same
/// phase is settled (settling grants experience, which can change levels).
pub(crate) struct VictimSnapshot {
    level: u8,
    damaged_by: [Option<Tick>; 10],
    damage_log: Vec<(Tick, Seat, f32)>,
}

pub(crate) fn snapshot(game: &Game, victim: UnitId) -> Option<VictimSnapshot> {
    let c = game.unit(victim)?.champion()?;
    Some(VictimSnapshot {
        level: c.level,
        damaged_by: c.last_damaged_by,
        damage_log: c.damage_log.clone(),
    })
}

/// Settles the death of a champion: kill and assist gold, experience, logs, and the
/// respawn timer. `blows` are the sources of every hit that landed on it at zero HP.
/// Among enemy champions among them, the one with the most damage to the victim in the
/// assist window gets the kill (ties: lower seat), so same-tick hits do not favor
/// whoever is processed first. Otherwise the latest enemy champion damager is credited.
/// Returns the credited killer and the assisters for the event.
pub(crate) fn champion_died(
    game: &mut Game,
    victim: UnitId,
    blows: &[Option<UnitId>],
    snap: &VictimSnapshot,
) -> (Option<Seat>, Vec<Seat>) {
    let balance = std::sync::Arc::clone(&game.config.balance);
    let b = &balance.economy;
    let now = game.tick;
    let game_secs = game.game_secs();
    let v = game.unit(victim).expect("victim exists");
    let (victim_pos, victim_team) = (v.pos, v.team);
    let level = snap.level;

    let recent: Vec<(Seat, Tick)> = Seat::ALL
        .into_iter()
        .filter_map(|s| {
            snap.damaged_by[s.0 as usize]
                .filter(|&t| within_window(game, t))
                .map(|t| (s, t))
        })
        .collect();
    let total_damage = |s: Seat| -> f32 {
        snap.damage_log
            .iter()
            .filter(|&&(t, seat, _)| seat == s && within_window(game, t))
            .map(|&(_, _, d)| d)
            .sum()
    };
    let lethal: Vec<Seat> = blows
        .iter()
        .filter_map(|s| s.and_then(|s| game.unit(s)))
        .filter(|k| k.team != victim_team)
        .filter_map(Unit::seat)
        .collect();
    let direct = lethal
        .iter()
        .copied()
        .fold(None, |best: Option<Seat>, s| match best {
            Some(b) if (total_damage(b), -(b.0 as i32)) >= (total_damage(s), -(s.0 as i32)) => best,
            _ => Some(s),
        });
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
        game.teams[killer.team().index()].kills += 1;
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
    (killer, assisters)
}

/// The unit credited with killing a minion, monster, or structure `victim`, from the
/// sources of every lethal hit this tick. Champions not on the victim's team compete
/// (every champion, for a neutral monster); only when none landed one do the other
/// sources still on the map compete. When several do, `ties::pick` chooses one, so
/// that neither side nor the order of the hits is favored.
pub(crate) fn credit_kill(
    game: &Game,
    victim: UnitId,
    sources: &[Option<UnitId>],
) -> Option<UnitId> {
    let team = game.unit(victim).and_then(|u| u.team);
    let mut champions: Vec<(Seat, UnitId)> = sources
        .iter()
        .flatten()
        .filter_map(|&id| {
            let u = game.unit(id)?;
            (u.team != team).then_some(u.seat()?).map(|seat| (seat, id))
        })
        .collect();
    champions.sort();
    champions.dedup();
    match champions.len() {
        0 => {
            let mut others: Vec<UnitId> = Vec::new();
            for &id in sources.iter().flatten() {
                if game.unit(id).is_some() && !others.contains(&id) {
                    others.push(id);
                }
            }
            (!others.is_empty()).then(|| ties::pick(game, Site::KillCredit, victim, &others))
        }
        1 => Some(champions[0].1),
        _ => {
            let ids: Vec<UnitId> = champions.iter().map(|&(_, id)| id).collect();
            Some(ties::pick(game, Site::KillCredit, victim, &ids))
        }
    }
}

/// Settles the gold and experience of a monster's death. The credited champion gets
/// them for a camp monster; for Ember and Titan every member of its team does, dead
/// or alive (spec section 6.9).
pub(crate) fn monster_died(game: &mut Game, kind: MonsterKind, killer: Option<Seat>) {
    let Some(killer) = killer else { return };
    let def = game.balance().jungle.monster(kind);
    let (gold, xp) = (def.gold, def.xp);
    let earners: Vec<Seat> = match kind.objective() {
        Some(_) => Seat::ALL
            .into_iter()
            .filter(|s| s.team() == killer.team())
            .collect(),
        None => vec![killer],
    };
    for seat in earners {
        grant_gold(game, seat, gold);
        grant_xp(game, seat, xp);
    }
    if let Some(c) = game
        .unit_mut(game.champion_id(killer))
        .and_then(Unit::champion_mut)
    {
        c.log.monster_kills += 1;
    }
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
    game.note_death(minion, source, b.minion_gold[kind.index()]);
    if let Some(seat) = last_hitter {
        let award = b.minion_gold[kind.index()];
        grant_gold(game, seat, award);
        game.signal_last_hit(seat, minion, award);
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
        let income = b.passive_gold_per_sec * crate::types::DT;
        if let Some(drill) = &mut game.drill {
            drill.passive += f64::from(income);
        }
        for seat in Seat::ALL {
            grant_gold(game, seat, income);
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
    // Statuses end with the death; whatever else feeds `mods()` persists.
    u.statuses.clear();
    let mods = u.mods() + items::persistent_mods(&balance, u);
    u.stats = effective_stats(&balance.combat, &u.base, &mods, u.strongest_slow());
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
    // The record of the hits it took covers one life, kept readable until now.
    c.last_damaged_by = [None; 10];
    c.damage_log.clear();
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
    use crate::types::{TICKS_PER_SEC, Team};
    use crate::unit::Unit;

    fn kill_with(g: &mut Game, killer: Seat, victim: UnitId) {
        let k = g.champion_id(killer);
        g.apply_damage(victim, 100_000.0, DamageType::True, Some(k));
    }

    fn gold(g: &Game, s: u8) -> f32 {
        g.champion_state(Seat(s)).gold
    }

    /// Starting gold plus `extra`.
    fn start_plus(extra: f32) -> f32 {
        Balance::default().economy.starting_gold + extra
    }

    fn kill_gold() -> f32 {
        start_plus(Balance::default().economy.kill_gold)
    }

    /// The gold of one of `n` assisters.
    fn assist_gold(n: f32) -> f32 {
        start_plus(Balance::default().economy.assist_pool / n)
    }

    #[test]
    fn starting_and_passive_gold() {
        let e = Balance::default().economy;
        let mut g = sandbox();
        assert_eq!(g.champion_state(Seat(0)).gold, e.starting_gold);
        run_secs(&mut g, e.passive_gold_start_secs);
        assert_eq!(g.champion_state(Seat(0)).gold, e.starting_gold);
        run_secs(&mut g, 10.0);
        let want = e.starting_gold + 10.0 * e.passive_gold_per_sec;
        assert!((g.champion_state(Seat(0)).gold - want).abs() < 0.01);
    }

    #[test]
    fn xp_curve_and_cap() {
        let b = Balance::default();
        let e = &b.economy;
        assert_eq!(xp_to_next(e, 1), e.xp_base);
        assert_eq!(xp_to_next(e, 2), e.xp_base + e.xp_step);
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
        grant_xp(&mut g, Seat(0), Balance::default().economy.xp_base);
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
            start_plus(b.minion_gold[MinionKind::Melee.index()])
        );
        assert_eq!(gold(&g, 1), start_plus(0.0));
        for s in [0, 1] {
            assert!((g.champion_state(Seat(s)).xp - 39.0).abs() < 1e-3);
        }
        assert_eq!(g.champion_state(Seat(0)).log.minion_kills, 1);
        assert_eq!(
            g.champion_state(Seat(0)).log.gold_earned,
            b.minion_gold[MinionKind::Melee.index()]
        );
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
            assert_eq!(gold(&g, 0), start_plus(b.minion_gold[kind.index()]));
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
        assert_eq!(gold(&g, 0), start_plus(0.0));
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
        assert_eq!(gold(&g, 0), kill_gold());
        assert_eq!(gold(&g, 1), assist_gold(2.0));
        assert_eq!(gold(&g, 2), assist_gold(2.0));
        assert_eq!(gold(&g, 3), start_plus(0.0));
        assert_eq!(gold(&g, 5), start_plus(0.0));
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

    /// An assister beyond the experience share radius of the victim gets its share
    /// of the assist gold but no experience; the killer and the near assister split
    /// the kill's experience.
    #[test]
    fn assister_beyond_the_share_radius_gets_gold_but_no_xp() {
        let b = Balance::default().economy;
        let mut g = sandbox();
        let p = open_point(0);
        for s in [0, 1, 5] {
            place(&mut g, Seat(s), p);
        }
        place(
            &mut g,
            Seat(2),
            p + Vec2::new(b.xp_share_radius + 100.0, 0.0),
        );
        let victim = g.champion_id(Seat(5));
        for s in [1, 2] {
            let id = g.champion_id(Seat(s));
            g.apply_damage(victim, 10.0, DamageType::True, Some(id));
        }
        kill_with(&mut g, Seat(0), victim);
        g.tick();
        assert_eq!(gold(&g, 0), kill_gold());
        assert_eq!(gold(&g, 1), assist_gold(2.0));
        assert_eq!(gold(&g, 2), assist_gold(2.0));
        let half = champion_kill_xp(&b, 1) / 2.0;
        assert_eq!(g.champion_state(Seat(0)).xp, half);
        assert_eq!(g.champion_state(Seat(1)).xp, half);
        assert_eq!(g.champion_state(Seat(2)).xp, 0.0);
        assert_eq!(g.champion_state(Seat(2)).log.assists, 1);
    }

    /// Experience past several levels carries over: each level up uses its own
    /// requirement, and what is left stays as experience toward the next.
    #[test]
    fn grant_xp_carries_over_across_levels() {
        let b = Balance::default();
        let e = &b.economy;
        let mut g = sandbox();
        grant_xp(&mut g, Seat(0), xp_to_next(e, 1) + xp_to_next(e, 2) + 37.0);
        let c = g.champion_state(Seat(0));
        assert_eq!((c.level, c.skill_points), (3, 3));
        assert!((c.xp - 37.0).abs() < 1e-3, "{}", c.xp);
        let def = b.champion(c.champ);
        assert_eq!(g.champion(Seat(0)).base, def.stats_at(3));
        grant_xp(&mut g, Seat(0), xp_to_next(e, 3) - 37.0);
        assert_eq!(g.champion_state(Seat(0)).level, 4);
        assert!(g.champion_state(Seat(0)).xp.abs() < 1e-3);
    }

    /// A champion that dies late in the match waits longer: the respawn time grows by
    /// `respawn_late_per_min` for each minute past `respawn_late_start_mins`.
    #[test]
    fn late_deaths_wait_longer_to_respawn() {
        let b = Balance::default().economy;
        let mut g = sandbox();
        let mins = 35.0;
        g.tick = secs(mins * 60.0);
        let victim = g.champion_id(Seat(0));
        kill_with(&mut g, Seat(5), victim);
        let died = g.tick;
        g.tick();
        let level = g.champion_state(Seat(0)).level;
        let early = b.respawn_base_secs + b.respawn_per_level_secs * f32::from(level);
        let late = early * (1.0 + b.respawn_late_per_min * (mins - b.respawn_late_start_mins));
        assert!(late > early);
        let respawn_at = died + secs(late);
        assert_eq!(g.champion_state(Seat(0)).respawn_at, Some(respawn_at));
        g.advance(respawn_at - g.tick);
        assert!(!g.champion(Seat(0)).alive);
        g.tick();
        assert!(g.champion(Seat(0)).alive);
    }

    /// Passive income keeps coming while a champion is dead, and counts as gold
    /// earned for it and its team.
    #[test]
    fn passive_gold_accrues_while_dead() {
        let b = Balance::default().economy;
        let mut g = sandbox();
        run_secs(&mut g, b.passive_gold_start_secs);
        let victim = g.champion_id(Seat(0));
        g.apply_damage(victim, 100_000.0, DamageType::True, None);
        g.tick();
        assert!(!g.champion(Seat(0)).alive);
        let (gold0, earned0) = (gold(&g, 0), g.champion_state(Seat(0)).log.gold_earned);
        let team0 = g.teams[Team::Blue.index()].gold_earned;
        run_secs(&mut g, 2.0);
        assert!(!g.champion(Seat(0)).alive);
        let income = 2.0 * b.passive_gold_per_sec;
        assert!((gold(&g, 0) - gold0 - income).abs() < 0.01);
        let earned = g.champion_state(Seat(0)).log.gold_earned - earned0;
        assert!((earned - income).abs() < 0.01);
        let team = g.teams[Team::Blue.index()].gold_earned - team0;
        assert!((team - 5.0 * income).abs() < 0.01);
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
        assert_eq!(gold(&g, 0), kill_gold());
        assert_eq!(gold(&g, 1), start_plus(0.0));
    }

    /// Kill credit covers one life: hits taken before a death earn no kill or assist
    /// for a death soon after the respawn, though still inside the assist window.
    #[test]
    fn hits_before_a_death_earn_nothing_after_the_respawn() {
        let e = Balance::default().economy;
        let mut g = sandbox();
        let (victim, helper) = (g.champion_id(Seat(5)), g.champion_id(Seat(1)));
        g.apply_damage(victim, 10.0, DamageType::True, Some(helper));
        kill_with(&mut g, Seat(0), victim);
        let died = g.tick;
        g.tick();
        let respawn_at = g.champion_state(Seat(5)).respawn_at.unwrap();
        g.advance(respawn_at + 1 - g.tick);
        assert!(g.champion(Seat(5)).alive);
        assert!(g.tick - died <= secs(e.assist_window_secs));
        g.apply_damage(victim, 100_000.0, DamageType::True, None);
        g.tick();
        let deaths: Vec<(Option<Seat>, Vec<Seat>)> = (g.events.iter())
            .filter_map(|(_, e)| match e {
                Event::ChampionKilled {
                    killer, assists, ..
                } => Some((*killer, assists.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            deaths,
            [(Some(Seat(0)), vec![Seat(1)]), (None, vec![])],
            "the second death is no one's kill"
        );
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
        assert_eq!(gold(&g, 1), kill_gold());
        assert_eq!(gold(&g, 0), assist_gold(1.0));
        assert!(g.events.iter().any(|(_, e)| matches!(
            e,
            Event::ChampionKilled {
                killer: Some(Seat(1)),
                ..
            }
        )));
    }

    /// A minion two non-champions hit lethally in one tick is credited to the same one
    /// (by position) whichever spawned first and hit first. The credit pays no one
    /// today, so the test reads `credit_kill` itself.
    #[test]
    fn non_champion_kill_credit_ignores_hit_and_spawn_order() {
        let credited_at = |reversed: bool| {
            let mut g = sandbox();
            let p = open_point(0);
            let victim = spawn_dummy(&mut g, Some(Team::Red), p, 10.0);
            let mut at = [p - Vec2::new(100.0, 0.0), p + Vec2::new(100.0, 0.0)];
            if reversed {
                at.reverse();
            }
            let sources = at.map(|q| Some(spawn_dummy(&mut g, Some(Team::Blue), q, 10.0)));
            let credited = credit_kill(&g, victim, &sources).unwrap();
            g.unit(credited).unwrap().pos
        };
        assert_eq!(credited_at(false), credited_at(true));
    }

    /// A champion a minion kills, with no enemy champion damage in the assist window
    /// (none, or only older), is no one's kill: the event names no killer or
    /// assisters, and no one is paid.
    #[test]
    fn minion_kill_without_recent_champion_damage_has_no_killer() {
        for poked_first in [false, true] {
            let mut g = sandbox();
            let p = open_point(0);
            place(&mut g, Seat(5), p);
            let victim = g.champion_id(Seat(5));
            if poked_first {
                let blue = g.champion_id(Seat(0));
                g.apply_damage(victim, 10.0, DamageType::True, Some(blue));
                run_secs(&mut g, 10.5);
            }
            let minion = spawn_dummy(&mut g, Some(Team::Blue), p + Vec2::new(100.0, 0.0), 100.0);
            g.apply_damage(victim, 100_000.0, DamageType::True, Some(minion));
            g.tick();
            let killed = g.events.iter().find_map(|(_, e)| match e {
                Event::ChampionKilled {
                    victim: Seat(5),
                    killer,
                    assists,
                } => Some((*killer, assists.clone())),
                _ => None,
            });
            assert_eq!(killed, Some((None, vec![])), "poked first: {poked_first}");
            for s in 0..5 {
                assert_eq!(g.champion_state(Seat(s)).log.gold_earned, 0.0);
                assert_eq!(g.champion_state(Seat(s)).xp, 0.0);
            }
        }
    }

    #[test]
    fn unattributed_death_pays_nothing() {
        let mut g = sandbox();
        let victim = g.champion_id(Seat(5));
        g.apply_damage(victim, 100_000.0, DamageType::True, None);
        g.tick();
        for s in 0..5 {
            assert_eq!(gold(&g, s), start_plus(0.0));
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
        for s in [0, 5] {
            assert!(!g.champion(Seat(s)).alive);
            assert!(g.champion_state(Seat(s)).respawn_at.is_some());
        }
        let kills: Vec<_> = g
            .events
            .iter()
            .filter(|(_, e)| matches!(e, Event::ChampionKilled { .. }))
            .collect();
        assert_eq!(kills.len(), 2);
        assert_eq!(kills[0].0, kills[1].0);
        assert_eq!(gold(&g, 0), kill_gold());
        assert_eq!(gold(&g, 5), kill_gold());
    }

    /// Seats `a` and `b` (opposite teams) at 1 HP and `a_xp` / 0 xp trade killing blows.
    fn mutual_kill_with_xp(a: u8, b: u8, a_xp: f32) -> Game {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(a), p);
        place(&mut g, Seat(b), p + Vec2::new(100.0, 0.0));
        g.unit_mut(g.champion_id(Seat(a)))
            .and_then(Unit::champion_mut)
            .unwrap()
            .xp = a_xp;
        for (s, t) in [(a, b), (b, a)] {
            let id = g.champion_id(Seat(s));
            g.unit_mut(id).unwrap().hp = 1.0;
            let target = g.champion_id(Seat(t));
            let order = StandingOrder::AttackUnit {
                target,
                cast: vec![],
            };
            g.issue(Seat(s), Command::Order(order)).unwrap();
        }
        run_secs(&mut g, 3.0);
        g
    }

    #[test]
    fn mutual_kill_levels_do_not_depend_on_settlement_order() {
        let b = Balance::default().economy;
        let kill_xp = champion_kill_xp(&b, 1);
        // The 1-xp-short champion is the lower seat in one game and the higher in the other.
        for (short, other) in [(0, 5), (5, 0)] {
            let g = mutual_kill_with_xp(short, other, b.xp_base - 1.0);
            let death_tick = g
                .events
                .iter()
                .find(|(_, e)| matches!(e, Event::ChampionKilled { .. }))
                .unwrap()
                .0;
            for s in [short, other] {
                let c = g.champion_state(Seat(s));
                assert_eq!(
                    c.respawn_at,
                    Some(
                        death_tick
                            + secs(respawn_secs(
                                &b,
                                1,
                                death_tick as f32 / TICKS_PER_SEC as f32
                            ))
                    )
                );
                assert_eq!(c.log.deaths, 1);
            }
            assert_eq!(g.champion_state(Seat(other)).xp, kill_xp);
            assert_eq!(g.champion_state(Seat(other)).level, 1);
            assert_eq!(g.champion_state(Seat(short)).level, 2);
            assert_eq!(g.champion_state(Seat(short)).xp, kill_xp - 1.0);
        }
    }

    #[test]
    fn same_tick_lethal_hits_go_to_the_biggest_hitter() {
        // (victim, hitters in call order with damage, expected killer, expected assister)
        let cases = [
            (5, [(0, 100.0), (1, 100.0)], 0, 1),
            (5, [(1, 100.0), (0, 100.0)], 0, 1),
            (5, [(1, 150.0), (0, 100.0)], 1, 0),
            (5, [(0, 100.0), (1, 150.0)], 1, 0),
            (0, [(5, 100.0), (6, 100.0)], 5, 6),
            (0, [(6, 100.0), (5, 100.0)], 5, 6),
            (0, [(6, 150.0), (5, 100.0)], 6, 5),
            (0, [(5, 100.0), (6, 150.0)], 6, 5),
        ];
        for (victim, hitters, killer, assister) in cases {
            let mut g = sandbox();
            let v = g.champion_id(Seat(victim));
            g.unit_mut(v).unwrap().hp = 100.0;
            for (s, dmg) in hitters {
                let id = g.champion_id(Seat(s));
                g.apply_damage(v, dmg, DamageType::True, Some(id));
            }
            g.tick();
            let log = |s: u8| g.champion_state(Seat(s)).log.clone();
            assert_eq!(log(killer).kills, 1, "{victim} {hitters:?}");
            assert_eq!(log(assister).assists, 1, "{victim} {hitters:?}");
            assert_eq!(gold(&g, killer), kill_gold());
            assert_eq!(gold(&g, assister), assist_gold(1.0));
        }
    }

    #[test]
    fn leveling_without_mana_makes_no_nan() {
        let mut g = sandbox();
        let id = g.champion_id(Seat(0));
        let u = g.unit_mut(id).unwrap();
        u.base.max_mana = 0.0;
        u.stats.max_mana = 0.0;
        u.mana = 0.0;
        grant_xp(&mut g, Seat(0), Balance::default().economy.xp_base);
        let u = g.champion(Seat(0));
        assert_eq!(g.champion_state(Seat(0)).level, 2);
        assert!(u.hp.is_finite() && u.mana.is_finite());
        assert_eq!(u.mana, 0.0);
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
