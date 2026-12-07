//! Jungle camps and epic objectives: spawn and respawn timers, monster targeting with
//! a leash and reset, camp buffs, Ember stacks, and the Titan blessing.

use crate::balance::JungleBalance;
use crate::controller;
use crate::economy;
use crate::effects::push_status;
use crate::events::Event;
use crate::game::{Game, GameConfig};
use crate::map::{CampId, Objective};
use crate::math::Vec2;
use crate::stats::{StatMods, Stats};
use crate::ties::{self, Site};
use crate::types::{Seat, Team, Tick, UnitId, secs};
use crate::unit::{MonsterKind, MonsterState, StatusKind, Unit, UnitKind};
use std::sync::Arc;

/// When each camp and epic objective next spawns: the game time, in ticks, by which
/// it is up (it spawns on the tick that completes that time). `None` while it is up,
/// and always when the config spawns no camps or no objectives.
#[derive(Clone, Debug, PartialEq)]
pub struct JungleState {
    /// Indexed by `CampId`.
    pub camp_spawn_at: Vec<Option<Tick>>,
    /// Indexed by `Objective as usize`.
    pub objective_spawn_at: [Option<Tick>; 2],
}

impl JungleState {
    pub(crate) fn new(config: &GameConfig, camps: usize) -> JungleState {
        let b = &config.balance.jungle;
        let first = |on: bool, at: f32| on.then(|| secs(at));
        JungleState {
            camp_spawn_at: vec![first(config.spawn_jungle, b.camp_first_spawn_secs); camps],
            objective_spawn_at: [
                first(config.spawn_objectives, b.ember_first_spawn_secs),
                first(config.spawn_objectives, b.titan_first_spawn_secs),
            ],
        }
    }
}

/// Spawns every camp and epic objective whose time has come.
pub(crate) fn spawn_phase(game: &mut Game) {
    // Due on the tick that completes the time.
    let done = game.tick + 1;
    let due = |at: Option<Tick>| at.is_some_and(|t| done >= t);
    for i in 0..game.jungle.camp_spawn_at.len() {
        if due(game.jungle.camp_spawn_at[i]) {
            game.jungle.camp_spawn_at[i] = None;
            spawn_camp(game, CampId(i as u8));
        }
    }
    for o in [Objective::Ember, Objective::Titan] {
        if due(game.jungle.objective_spawn_at[o as usize]) {
            game.jungle.objective_spawn_at[o as usize] = None;
            spawn_objective(game, o);
        }
    }
}

/// Spawns the monsters of `camp` at their homes; returns them in spawn order.
pub(crate) fn spawn_camp(game: &mut Game, camp: CampId) -> Vec<UnitId> {
    let map = Arc::clone(&game.map);
    let spec = &map.camps[camp.0 as usize];
    let kind = MonsterKind::for_camp(spec.kind);
    spec.monster_offsets
        .iter()
        .map(|&offset| add_monster(game, kind, Some(camp), spec.pos + offset))
        .collect()
}

/// Spawns `o` in its pit and announces it.
pub(crate) fn spawn_objective(game: &mut Game, o: Objective) -> UnitId {
    let pit = game.map.pit(o);
    let id = add_monster(game, MonsterKind::for_objective(o), None, pit);
    game.events.push((game.tick, Event::ObjectiveSpawned(o)));
    id
}

fn add_monster(game: &mut Game, kind: MonsterKind, camp: Option<CampId>, home: Vec2) -> UnitId {
    let balance = Arc::clone(&game.config.balance);
    game.spawn_unit(
        None,
        UnitKind::Monster(MonsterState::new(kind, camp, home)),
        home,
        balance.combat.monster_radius(kind),
        balance.jungle.monster(kind).stats,
    )
}

/// The living monsters of `camp`, in id order.
pub fn camp_monsters(game: &Game, camp: CampId) -> Vec<UnitId> {
    let of_camp = |u: &&Unit| u.alive && u.monster().is_some_and(|m| m.camp == Some(camp));
    game.units.iter().filter(of_camp).map(|u| u.id).collect()
}

/// The monster that is `o`, while it is alive.
pub fn objective_unit(game: &Game, o: Objective) -> Option<UnitId> {
    let kind = MonsterKind::for_objective(o);
    let is_it = |u: &&Unit| u.alive && u.monster().is_some_and(|m| m.kind == kind);
    game.units.iter().find(is_it).map(|u| u.id)
}

/// A monster walking home after a leash takes no damage and no statuses.
pub(crate) fn is_invulnerable(u: &Unit) -> bool {
    u.monster().is_some_and(|m| m.resetting)
}

/// Notes that `source` damaged `target`: when that is a champion hitting a monster,
/// the monster and its living campmates may turn on that champion.
pub(crate) fn record_attacker(game: &mut Game, target: UnitId, source: UnitId) {
    if game.unit(source).is_none_or(|s| s.champion().is_none()) {
        return;
    }
    let Some(camp) = game.unit(target).and_then(Unit::monster).map(|m| m.camp) else {
        return;
    };
    for u in &mut game.units {
        let (id, alive) = (u.id, u.alive);
        if let UnitKind::Monster(m) = &mut u.kind
            && (id == target || (alive && camp.is_some() && m.camp == camp))
            && !m.resetting
            && let Err(at) = m.attackers.binary_search(&source)
        {
            m.attackers.insert(at, source);
        }
    }
}

/// Every monster keeps or picks a target and fights it, or walks home to reset.
/// Targets are chosen from state nothing in this phase changes, and a choice among
/// several champions goes to `ties::pick`, so unit id order favors no team.
pub(crate) fn monster_phase(game: &mut Game) {
    for i in 0..game.units.len() {
        if game.units[i].can_act() && game.units[i].monster().is_some() {
            run_monster(game, i);
        }
    }
}

/// A monster keeps its target while that champion is alive and within the leash
/// radius of the monster's home. Without one it turns on one of its `attackers`
/// within that radius, chosen with `ties::pick`: for an idle monster, the
/// champions that hit it (or a campmate) since its previous pass; for one that lost
/// its target, those that hit it during the fight. Failing that it forgets its
/// attackers, and if it is away from home or hurt, or once it is itself beyond the
/// leash radius, it resets: it walks home invulnerable and is restored to full HP
/// there.
fn run_monster(game: &mut Game, i: usize) {
    let leash = game.balance().jungle.leash_range;
    let u = &game.units[i];
    let Some(state) = u.monster() else {
        return;
    };
    let mut m = state.clone();
    let (monster, pos, hurt) = (u.id, u.pos, u.hp < u.stats.max_hp);
    if !m.resetting {
        let within = |id: UnitId| {
            game.unit(id)
                .is_some_and(|t| t.can_act() && t.pos.distance(m.home) <= leash)
        };
        let leashed = pos.distance(m.home) > leash;
        let held = m.leash_target.filter(|&t| within(t));
        let candidates: Vec<UnitId> = m
            .attackers
            .iter()
            .copied()
            .filter(|&id| within(id))
            .collect();
        m.leash_target = match (leashed, held) {
            (true, _) => None,
            (false, Some(t)) => Some(t),
            (false, None) => pick(game, monster, &candidates),
        };
        if m.leash_target.is_none() {
            // Hits it cannot answer now are forgotten, so an idle monster's first pick
            // only ever sees hits since its previous pass.
            m.attackers.clear();
            if leashed || pos != m.home || hurt {
                m.resetting = true;
                let now = game.tick;
                let u = &mut game.units[i];
                u.attack.cancel(now);
                u.statuses.clear();
            }
        }
    }
    if m.resetting {
        walk_home(game, i, &mut m);
    } else if let Some(target) = m.leash_target {
        controller::engage(game, i, target);
    }
    if let UnitKind::Monster(s) = &mut game.units[i].kind {
        *s = m;
    }
}

/// One of `ids`: none if empty, else the one `ties::pick` chooses for `monster`.
fn pick(game: &Game, monster: UnitId, ids: &[UnitId]) -> Option<UnitId> {
    (!ids.is_empty()).then(|| ties::pick(game, Site::MonsterTarget, monster, ids))
}

/// Walks a resetting monster home (straight when the way is clear, otherwise along
/// one planned path) and, once it is there, restores it to full HP.
fn walk_home(game: &mut Game, i: usize, m: &mut MonsterState) {
    let home = m.home;
    let u = &mut game.units[i];
    if u.pos == home {
        m.resetting = false;
        u.hp = u.stats.max_hp;
        controller::stop(game, i);
    } else if game.map.grid.line_of_sight(u.pos, home) {
        u.path.clear();
        u.path.push(home);
        u.path_goal = None;
    } else if (u.path_goal != Some(home) || u.path.is_empty())
        && game.tick >= u.repath_at
        && !controller::plan_path(game, i, home)
    {
        // No route: head straight home rather than stay put.
        game.units[i].path = vec![home];
    }
}

/// Settles a monster's death: gold and experience (see `economy::monster_died`),
/// the camp buff for the credited champion, an Ember stack or the Titan blessing for
/// its team, and the respawn timer. Returns the announcement of an epic objective's
/// death; there is none when no champion is credited.
pub(crate) fn monster_died(game: &mut Game, id: UnitId, credited: Option<UnitId>) -> Option<Event> {
    let balance = Arc::clone(&game.config.balance);
    let b = &balance.jungle;
    let m = game.unit(id)?.monster()?.clone();
    let killer: Option<Seat> = credited.and_then(|k| game.unit(k)).and_then(Unit::seat);
    economy::monster_died(game, m.kind, killer);
    schedule_respawn(game, &m);
    let killer = killer?;
    let (team, killer_id) = (killer.team(), game.champion_id(killer));
    // Statuses given in the death phase count from the next tick.
    let now = game.tick;
    let until = |s: f32| now + 1 + secs(s);
    match m.kind {
        MonsterKind::HasteGuardian => {
            let haste = StatMods {
                flat: Stats {
                    ability_haste: b.haste_ability_haste,
                    ..Stats::default()
                },
                mana_regen_pct: b.haste_mana_regen_pct,
                ..StatMods::default()
            };
            let kind = StatusKind::HasteBuff(haste);
            push_status(game, killer_id, kind, until(b.camp_buff_secs), None);
        }
        MonsterKind::FuryGuardian => {
            let kind = StatusKind::FuryBuff {
                burn_dps: b.fury_burn_dps,
                slow: b.fury_slow,
                secs: b.fury_effect_secs,
            };
            push_status(game, killer_id, kind, until(b.camp_buff_secs), None);
        }
        MonsterKind::Ember => {
            let stacks = &mut game.teams[team.index()].ember_stacks;
            *stacks = stacks.saturating_add(1).min(b.ember_max_stacks);
        }
        MonsterKind::Titan => {
            let blessing = StatusKind::TitanBlessing(StatMods {
                flat: Stats {
                    ad: b.titan_ad,
                    ap: b.titan_ap,
                    ..Stats::default()
                },
                ..StatMods::default()
            });
            let expires_at = until(b.titan_blessing_secs);
            // `push_status` skips the dead: only living members are blessed.
            for seat in Seat::ALL.into_iter().filter(|s| s.team() == team) {
                let id = game.champion_id(seat);
                push_status(game, id, blessing, expires_at, None);
            }
        }
        MonsterKind::Bat | MonsterKind::Golem | MonsterKind::Boar | MonsterKind::Lizard => {}
    }
    Some(Event::ObjectiveKilled {
        objective: m.kind.objective()?,
        team,
        by: Some(killer),
    })
}

/// Starts the respawn timer of a dead monster's camp once its last monster is dead,
/// or of the epic objective it was, when the config spawns them at all.
fn schedule_respawn(game: &mut Game, m: &MonsterState) {
    let b = &game.config.balance.jungle;
    let config = &game.config;
    let at = |s: f32| game.tick + 1 + secs(s);
    match (m.camp, m.kind.objective()) {
        (Some(camp), _) if config.spawn_jungle && camp_monsters(game, camp).is_empty() => {
            let respawn = match m.kind {
                MonsterKind::HasteGuardian | MonsterKind::FuryGuardian => b.buff_camp_respawn_secs,
                _ => b.small_camp_respawn_secs,
            };
            game.jungle.camp_spawn_at[camp.0 as usize] = Some(at(respawn));
        }
        (_, Some(o)) if config.spawn_objectives => {
            let respawn = match o {
                Objective::Ember => b.ember_respawn_secs,
                Objective::Titan => b.titan_respawn_secs,
            };
            game.jungle.objective_spawn_at[o as usize] = Some(at(respawn));
        }
        _ => {}
    }
}

/// Damage modifiers the epic objectives give `u`: Ember stacks on every champion of
/// the team holding them, and the Titan blessing's boost to allied minions in range
/// (edge to edge) of a living blessed champion. With `seen_by`, the modifiers as that
/// team can tell them: a blessed champion counts only while the team sees it, so a
/// standing-order estimate never reads where a hidden champion stands.
pub(crate) fn objective_mods(game: &Game, u: &Unit, seen_by: Option<Team>) -> StatMods {
    let b = &game.balance().jungle;
    let Some(team) = u.team else {
        return StatMods::default();
    };
    match u.kind {
        UnitKind::Champion(_) => StatMods {
            damage_dealt_pct: f32::from(game.teams[team.index()].ember_stacks)
                * b.ember_damage_per_stack,
            ..StatMods::default()
        },
        UnitKind::Minion(_)
            if blessed_champion_near(game, team, u, b.titan_aura_range, seen_by) =>
        {
            StatMods {
                damage_dealt_pct: b.titan_minion_damage_dealt_pct,
                damage_taken_pct: b.titan_minion_damage_taken_pct,
                ..StatMods::default()
            }
        }
        _ => StatMods::default(),
    }
}

fn blessed_champion_near(
    game: &Game,
    team: Team,
    u: &Unit,
    range: f32,
    seen_by: Option<Team>,
) -> bool {
    Seat::ALL
        .into_iter()
        .filter(|s| s.team() == team)
        .map(|s| game.champion(s))
        .filter(|c| seen_by.is_none_or(|t| c.visible_to[t.index()]))
        .any(|c| c.can_act() && is_blessed(c) && c.in_range(u, range))
}

fn is_blessed(u: &Unit) -> bool {
    u.statuses
        .iter()
        .any(|s| matches!(s.kind, StatusKind::TitanBlessing(_)))
}

/// Whether `kind` is a reward of the jungle, a camp buff or the Titan blessing, which
/// ends when its holder dies (the death phase drops it; a dead champion's other
/// statuses no longer act, and respawning clears them).
pub(crate) fn ends_at_death(kind: StatusKind) -> bool {
    matches!(
        kind,
        StatusKind::HasteBuff(_) | StatusKind::FuryBuff { .. } | StatusKind::TitanBlessing(_)
    )
}

/// What `u`'s recall time is multiplied by: halved under the Titan blessing.
pub fn recall_time_factor(b: &JungleBalance, u: &Unit) -> f32 {
    if is_blessed(u) {
        b.titan_recall_factor
    } else {
        1.0
    }
}

/// Removes dead monsters.
pub(crate) fn cleanup_phase(game: &mut Game) {
    game.units
        .retain(|u| u.alive || !matches!(u.kind, UnitKind::Monster(_)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abilities::smite_damage;
    use crate::economy::xp_to_next;
    use crate::map::CampKind;
    use crate::math::Vec2;
    use crate::orders::{Action, Command, StandingOrder};
    use crate::stats::DamageType;
    use crate::testkit::*;
    use crate::types::{Seat, Team};
    use crate::unit::{MonsterKind, MonsterState, Status, StatusKind};

    const THORN: Seat = Seat(1);
    const RED_THORN: Seat = Seat(6);

    fn jungle_only() -> Game {
        Game::new(GameConfig {
            spawn_waves: false,
            spawn_objectives: false,
            ..GameConfig::default()
        })
    }

    fn objectives_only() -> Game {
        Game::new(GameConfig {
            spawn_waves: false,
            spawn_jungle: false,
            ..GameConfig::default()
        })
    }

    fn camp(g: &Game, side: Team, kind: CampKind) -> CampId {
        let c = g
            .map
            .camps
            .iter()
            .find(|c| c.side == side && c.kind == kind);
        c.unwrap().id
    }

    fn state(g: &Game, id: UnitId) -> &MonsterState {
        g.unit(id).unwrap().monster().unwrap()
    }

    fn monster_count(g: &Game) -> usize {
        g.units.iter().filter(|u| u.monster().is_some()).count()
    }

    /// Lethal true damage from `seat`'s champion.
    fn kill(g: &mut Game, id: UnitId, seat: Seat) {
        let source = g.champion_id(seat);
        g.apply_damage(id, 1.0e6, DamageType::True, Some(source));
    }

    fn attack(g: &mut Game, seat: Seat, target: UnitId) {
        let order = StandingOrder::AttackUnit {
            target,
            cast: vec![],
        };
        g.issue(seat, Command::Order(order)).unwrap();
    }

    /// When `seat`'s first status matching `f` expires, if it has one.
    fn status_until(g: &Game, seat: Seat, f: impl Fn(StatusKind) -> bool) -> Option<Tick> {
        let statuses = &g.champion(seat).statuses;
        statuses.iter().find(|s| f(s.kind)).map(|s| s.expires_at)
    }

    fn haste_buff(k: StatusKind) -> bool {
        matches!(k, StatusKind::HasteBuff(_))
    }

    fn blessing(k: StatusKind) -> bool {
        matches!(k, StatusKind::TitanBlessing(_))
    }

    /// Experience `seat`'s champion has earned in all.
    fn total_xp(g: &Game, seat: Seat) -> f32 {
        let c = g.champion_state(seat);
        let b = &g.balance().economy;
        (1..c.level).map(|l| xp_to_next(b, l)).sum::<f32>() + c.xp
    }

    /// A walkable point `d` from `p`, in the first of eight directions with a clear line.
    fn beside(g: &Game, p: Vec2, d: f32) -> Vec2 {
        let dirs = [
            (1.0, 0.0),
            (0.0, 1.0),
            (-1.0, 0.0),
            (0.0, -1.0),
            (1.0, 1.0),
            (-1.0, 1.0),
            (-1.0, -1.0),
            (1.0, -1.0),
        ];
        dirs.into_iter()
            .map(|(x, y)| p + Vec2::new(x, y).normalized() * d)
            .find(|&q| g.map.grid.is_walkable(q) && g.map.grid.line_of_sight(p, q))
            .expect("open ground beside the point")
    }

    fn run_until(g: &mut Game, limit_secs: f32, done: impl Fn(&Game) -> bool) {
        let limit = g.tick + secs(limit_secs);
        while !done(g) {
            assert!(g.tick < limit, "timed out");
            g.tick();
        }
    }

    #[test]
    fn camps_spawn_at_75s() {
        let mut g = jungle_only();
        assert_eq!(g.balance().jungle.camp_first_spawn_secs, 75.0);
        g.advance(secs(75.0) - 1);
        assert_eq!(monster_count(&g), 0);
        g.advance(1);
        assert_eq!(monster_count(&g), 24);
        for c in g.map.camps.iter() {
            let ids = camp_monsters(&g, c.id);
            assert_eq!(ids.len(), c.monster_offsets.len(), "{:?}", c.kind);
            for (&id, &offset) in ids.iter().zip(&c.monster_offsets) {
                let (u, m) = (g.unit(id).unwrap(), state(&g, id));
                assert_eq!(m.kind, MonsterKind::for_camp(c.kind));
                assert_eq!((m.camp, m.home), (Some(c.id), c.pos + offset));
                assert_eq!((u.team, u.pos, m.leash_target), (None, m.home, None));
                assert!(g.map.grid.is_walkable(m.home));
                let def = g.balance().jungle.monster(m.kind);
                assert_eq!(u.hp, def.stats.max_hp);
            }
        }
        assert_eq!(objective_unit(&g, Objective::Ember), None);
    }

    #[test]
    fn small_camp_respawns_135s_after_clear() {
        let mut g = jungle_only();
        assert_eq!(g.balance().jungle.small_camp_respawn_secs, 135.0);
        g.advance(secs(75.0));
        let bats = camp(&g, Team::Blue, CampKind::Bats);
        let first = camp_monsters(&g, bats);
        for &id in &first[..3] {
            kill(&mut g, id, THORN);
        }
        g.tick();
        assert_eq!(camp_monsters(&g, bats), vec![first[3]]);
        // The timer starts when the last one dies.
        run_secs(&mut g, 10.0);
        kill(&mut g, first[3], THORN);
        g.tick();
        assert!(camp_monsters(&g, bats).is_empty());
        g.advance(secs(135.0) - 1);
        assert!(camp_monsters(&g, bats).is_empty());
        g.advance(1);
        let second = camp_monsters(&g, bats);
        assert_eq!(second.len(), 4);
        assert!(second.iter().all(|id| !first.contains(id)));
    }

    #[test]
    fn buff_camp_respawns_300s_after_clear() {
        let mut g = jungle_only();
        assert_eq!(g.balance().jungle.buff_camp_respawn_secs, 300.0);
        g.advance(secs(75.0));
        let haste = camp(&g, Team::Red, CampKind::Haste);
        let guardian = camp_monsters(&g, haste)[0];
        kill(&mut g, guardian, RED_THORN);
        g.tick();
        assert!(camp_monsters(&g, haste).is_empty());
        g.advance(secs(300.0) - 1);
        assert!(camp_monsters(&g, haste).is_empty());
        g.advance(1);
        assert_eq!(camp_monsters(&g, haste).len(), 1);
    }

    #[test]
    fn monster_fights_back() {
        let mut g = jungle_only();
        g.advance(secs(75.0));
        let bats = camp_monsters(&g, camp(&g, Team::Blue, CampKind::Bats));
        let golem = camp_monsters(&g, camp(&g, Team::Blue, CampKind::Golem))[0];
        let home = state(&g, bats[0]).home;
        let at = beside(&g, home, 150.0);
        place(&mut g, THORN, at);
        let thorn = g.champion_id(THORN);
        g.apply_damage(bats[0], 10.0, DamageType::True, Some(thorn));
        g.tick();
        // The whole camp turns on Thorn; other camps stay idle.
        for &bat in &bats {
            assert_eq!(state(&g, bat).leash_target, Some(thorn));
        }
        assert_eq!(state(&g, golem).leash_target, None);
        let full = g.champion(THORN).stats.max_hp;
        run_secs(&mut g, 3.0);
        assert!(g.champion(THORN).hp < full - 10.0);
        let golem = g.unit(golem).unwrap();
        assert_eq!(golem.pos, state(&g, golem.id).home);
    }

    #[test]
    fn monster_leashes_and_resets() {
        let mut g = jungle_only();
        assert_eq!(g.balance().jungle.leash_range, 700.0);
        g.advance(secs(75.0));
        let golem = camp_monsters(&g, camp(&g, Team::Blue, CampKind::Golem))[0];
        let home = state(&g, golem).home;
        let full = g.unit(golem).unwrap().stats.max_hp;
        let at = beside(&g, home, 150.0);
        place(&mut g, THORN, at);
        let thorn = g.champion_id(THORN);
        g.apply_damage(golem, 100.0, DamageType::True, Some(thorn));
        let fountain = g.map.fountains[0];
        g.issue(THORN, Command::Order(StandingOrder::MoveTo(fountain)))
            .unwrap();
        g.tick();
        assert_eq!(state(&g, golem).leash_target, Some(thorn));
        // It chases Thorn until he is beyond the leash, then gives up.
        let mut farthest: f32 = 0.0;
        let limit = g.tick + secs(20.0);
        while !state(&g, golem).resetting {
            assert!(g.tick < limit, "never leashed");
            g.tick();
            farthest = farthest.max(g.unit(golem).unwrap().pos.distance(home));
        }
        assert!(farthest > 100.0, "chased {farthest}");
        assert_eq!(state(&g, golem).leash_target, None);
        // On the way home it takes no damage and no statuses.
        g.tick();
        assert!(state(&g, golem).resetting);
        assert_eq!(
            g.apply_damage(golem, 100.0, DamageType::True, Some(thorn)),
            0.0
        );
        let until = g.tick + secs(5.0);
        crate::effects::push_status(&mut g, golem, StatusKind::Stun, until, None);
        assert!(g.unit(golem).unwrap().statuses.is_empty());
        assert_eq!(hp(&g, golem), full - 100.0);
        run_until(&mut g, 10.0, |g| !state(g, golem).resetting);
        let u = g.unit(golem).unwrap();
        assert_eq!((u.pos, u.hp), (home, full));
        assert!(state(&g, golem).attackers.is_empty());
    }

    #[test]
    fn idle_campmates_forget_old_hits() {
        let mut g = sandbox();
        let bats = {
            let c = camp(&g, Team::Blue, CampKind::Bats);
            spawn_camp(&mut g, c)
        };
        let leash = g.balance().jungle.leash_range;
        // Thorn kills one bat from a spot inside its leash radius but outside those
        // of the other three.
        let (a, b) = (state(&g, bats[0]).home, state(&g, bats[3]).home);
        let spot = b + (b - a).normalized() * (leash - 50.0);
        for &bat in &bats[..3] {
            assert!(state(&g, bat).home.distance(spot) > leash);
        }
        place(&mut g, THORN, spot);
        kill(&mut g, bats[3], THORN);
        g.tick();
        run_secs(&mut g, 30.0);
        // Long afterwards Thorn walks up to the camp without touching it.
        place(&mut g, THORN, a);
        g.tick();
        for &bat in &bats[..3] {
            assert_eq!(state(&g, bat).leash_target, None, "unprovoked");
        }
    }

    /// With no route home, a resetting monster heads straight home rather than stay
    /// put, and resets there.
    #[test]
    fn walled_in_monster_walks_straight_home() {
        let mut g = sandbox();
        let home = open_point(0);
        let m = spawn_monster(&mut g, home, 1000.0);
        let p = home + east(400.0);
        let u = g.unit_mut(m).unwrap();
        u.base.move_speed = 300.0;
        u.pos = p;
        u.hp = 500.0;
        wall_in(&mut g, p);
        assert!(crate::map::find_path(&g.map.grid, p, home).is_none());
        g.tick();
        assert!(state(&g, m).resetting);
        assert_eq!(g.unit(m).unwrap().path, vec![home]);
        run_secs(&mut g, 2.0);
        assert!(!state(&g, m).resetting);
        assert_eq!(g.unit(m).unwrap().pos, home);
        assert_eq!(hp(&g, m), 1000.0);
    }

    /// A monster whose target leaves its leash radius turns on another champion that
    /// hit it or a campmate during the fight, however long ago, rather than reset.
    #[test]
    fn monster_that_loses_its_target_turns_on_another_from_the_fight() {
        let mut g = sandbox();
        let bats = {
            let c = camp(&g, Team::Blue, CampKind::Bats);
            spawn_camp(&mut g, c)
        };
        let home = state(&g, bats[0]).home;
        for (seat, d) in [(THORN, 150.0), (RED_THORN, 250.0)] {
            let at = beside(&g, home, d);
            place(&mut g, seat, at);
            hold_fire(&mut g, seat);
        }
        let (thorn, red) = (g.champion_id(THORN), g.champion_id(RED_THORN));
        g.apply_damage(bats[0], 10.0, DamageType::True, Some(thorn));
        g.tick();
        assert_eq!(state(&g, bats[0]).leash_target, Some(thorn));
        // Red's Thorn hits a campmate once, early in the fight.
        g.apply_damage(bats[1], 10.0, DamageType::True, Some(red));
        run_secs(&mut g, 3.0);
        assert_eq!(state(&g, bats[0]).leash_target, Some(thorn));
        let fountain = g.map.fountains[Team::Blue.index()];
        place(&mut g, THORN, fountain);
        g.tick();
        assert_eq!(state(&g, bats[0]).leash_target, Some(red));
        assert!(!state(&g, bats[0]).resetting);
    }

    #[test]
    fn monster_picks_among_same_tick_attackers_at_random() {
        let trials = 40;
        let mut blue = 0;
        for seed in 0..trials {
            let mut g = Game::new(GameConfig::sandbox(seed));
            let golem = {
                let c = camp(&g, Team::Blue, CampKind::Golem);
                spawn_camp(&mut g, c)
            }[0];
            let home = state(&g, golem).home;
            let at = beside(&g, home, 200.0);
            place(&mut g, THORN, at);
            let at = beside(&g, home, 300.0);
            place(&mut g, RED_THORN, at);
            let (a, b) = (g.champion_id(THORN), g.champion_id(RED_THORN));
            for source in [a, b] {
                g.apply_damage(golem, 10.0, DamageType::True, Some(source));
            }
            g.tick();
            let target = state(&g, golem).leash_target.unwrap();
            assert!(target == a || target == b);
            blue += u32::from(target == a);
            // It keeps that target while the other keeps hitting.
            let other = if target == a { b } else { a };
            g.apply_damage(golem, 10.0, DamageType::True, Some(other));
            g.tick();
            assert_eq!(state(&g, golem).leash_target, Some(target));
        }
        assert!((8..=32).contains(&blue), "Blue picked {blue} of {trials}");
    }

    #[test]
    fn haste_buff_to_killer() {
        let mut g = jungle_only();
        g.advance(secs(75.0));
        let b = g.balance().jungle.clone();
        assert_eq!(
            (
                b.camp_buff_secs,
                b.haste_ability_haste,
                b.haste_mana_regen_pct
            ),
            (120.0, 20.0, 0.5)
        );
        let guardian = camp_monsters(&g, camp(&g, Team::Blue, CampKind::Haste))[0];
        let vesper = g.champion_id(Seat(2));
        g.apply_damage(guardian, 500.0, DamageType::True, Some(vesper));
        kill(&mut g, guardian, THORN);
        g.tick();
        assert_eq!(
            status_until(&g, THORN, haste_buff),
            Some(g.tick + secs(120.0))
        );
        assert_eq!(status_until(&g, Seat(2), haste_buff), None);
        g.tick();
        let c = g.champion(THORN);
        assert_close(c.stats.ability_haste, c.base.ability_haste + 20.0);
        assert_close(c.stats.mana_regen, c.base.mana_regen * 1.5);
        // Lost when Thorn dies, and not passed to his killer.
        let thorn = g.champion_id(THORN);
        kill(&mut g, thorn, RED_THORN);
        g.tick();
        assert_eq!(status_until(&g, RED_THORN, haste_buff), None);
        run_until(&mut g, 60.0, |g| g.champion(THORN).alive);
        assert_eq!(status_until(&g, THORN, haste_buff), None);
    }

    /// Thorn takes both buff camps and Titan, then dies: its camp buffs and blessing
    /// end in the death tick, not at its respawn.
    #[test]
    fn camp_buffs_and_blessing_end_when_their_holder_dies() {
        let mut g = jungle_only();
        g.advance(secs(75.0));
        for kind in [CampKind::Haste, CampKind::Fury] {
            let guardian = camp_monsters(&g, camp(&g, Team::Blue, kind))[0];
            kill(&mut g, guardian, THORN);
        }
        let titan = spawn_objective(&mut g, Objective::Titan);
        kill(&mut g, titan, THORN);
        g.tick();
        let rewards: [fn(StatusKind) -> bool; 3] = [
            haste_buff,
            |k| matches!(k, StatusKind::FuryBuff { .. }),
            blessing,
        ];
        for (k, held) in rewards.iter().enumerate() {
            assert!(status_until(&g, THORN, held).is_some(), "reward {k} held");
        }
        let thorn = g.champion_id(THORN);
        kill(&mut g, thorn, RED_THORN);
        g.tick();
        assert!(!g.champion(THORN).alive);
        for (k, held) in rewards.iter().enumerate() {
            assert_eq!(status_until(&g, THORN, held), None, "reward {k} ended");
        }
    }

    #[test]
    fn fury_buff_attacks_burn_and_slow() {
        let mut g = jungle_only();
        g.advance(secs(75.0));
        let b = g.balance().jungle.clone();
        assert_eq!((b.fury_effect_secs, b.fury_slow), (3.0, 0.1));
        let guardian = camp_monsters(&g, camp(&g, Team::Blue, CampKind::Fury))[0];
        kill(&mut g, guardian, THORN);
        g.tick();
        let fury = |k| matches!(k, StatusKind::FuryBuff { .. });
        assert_eq!(status_until(&g, THORN, fury), Some(g.tick + secs(120.0)));

        let p = open_point(0);
        place(&mut g, THORN, p);
        let d = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(100.0, 0.0), 1000.0);
        attack(&mut g, THORN, d);
        let thorn = g.champion(THORN);
        let (id, ad) = (thorn.id, thorn.stats.ad);
        let windup_frac = g
            .balance()
            .champion(thorn.champion().unwrap().champ)
            .windup_frac;
        let windup = secs(windup_frac / thorn.stats.attack_speed);
        g.advance(windup);
        let landed = g.tick - 1;
        assert_close(hp(&g, d), 1000.0 - ad);
        let expires_at = landed + 1 + secs(3.0);
        let statuses = &g.unit(d).unwrap().statuses;
        for kind in [
            StatusKind::Burn {
                dps: b.fury_burn_dps,
            },
            StatusKind::Slow(0.1),
        ] {
            let s = Status {
                kind,
                expires_at,
                source: Some(id),
            };
            assert!(statuses.contains(&s), "{kind:?} in {statuses:?}");
        }
        assert_eq!(g.unit(d).unwrap().strongest_slow(), 0.1);
        // Thorn stops attacking; the burn deals its true damage over the 3 s.
        hold_fire(&mut g, THORN);
        run_secs(&mut g, 4.0);
        assert_close(hp(&g, d), 1000.0 - ad - 3.0 * b.fury_burn_dps);
    }

    /// A Fury buff on a ranged champion rides the attack's projectile: its burn and
    /// slow land with the projectile, not at launch.
    #[test]
    fn fury_buff_rides_ranged_attacks() {
        let mut g = sandbox();
        let quill = Seat(3);
        let p = open_point(0);
        place(&mut g, quill, p - east(250.0));
        let d = spawn_dummy(&mut g, Some(Team::Red), p + east(250.0), 1000.0);
        let b = g.balance().jungle.clone();
        let id = g.champion_id(quill);
        let fury = StatusKind::FuryBuff {
            burn_dps: b.fury_burn_dps,
            slow: b.fury_slow,
            secs: b.fury_effect_secs,
        };
        let until = g.tick + secs(60.0);
        push_status(&mut g, id, fury, until, None);
        attack(&mut g, quill, d);
        run_until(&mut g, 2.0, |g| !g.projectiles.is_empty());
        assert!(g.unit(d).unwrap().statuses.is_empty(), "nothing at launch");
        run_until(&mut g, 2.0, |g| g.projectiles.is_empty());
        let landed = g.tick - 1;
        let statuses = &g.unit(d).unwrap().statuses;
        for kind in [
            StatusKind::Burn {
                dps: b.fury_burn_dps,
            },
            StatusKind::Slow(b.fury_slow),
        ] {
            let s = Status {
                kind,
                expires_at: landed + 1 + secs(b.fury_effect_secs),
                source: Some(id),
            };
            assert!(statuses.contains(&s), "{kind:?} in {statuses:?}");
        }
    }

    #[test]
    fn ember_spawn_and_respawn_timing() {
        let mut g = objectives_only();
        let b = g.balance().jungle.clone();
        assert_eq!(
            (b.ember_first_spawn_secs, b.ember_respawn_secs),
            (300.0, 300.0)
        );
        g.advance(secs(300.0) - 1);
        assert_eq!(objective_unit(&g, Objective::Ember), None);
        g.advance(1);
        let ember = objective_unit(&g, Objective::Ember).expect("Ember is up");
        assert_eq!(g.unit(ember).unwrap().pos, g.map.pit(Objective::Ember));
        let spawned = (g.tick - 1, Event::ObjectiveSpawned(Objective::Ember));
        assert_eq!(g.events.last(), Some(&spawned));
        assert_eq!(objective_unit(&g, Objective::Titan), None);
        kill(&mut g, ember, THORN);
        g.tick();
        assert_eq!(objective_unit(&g, Objective::Ember), None);
        g.advance(secs(300.0) - 1);
        assert_eq!(objective_unit(&g, Objective::Ember), None);
        g.advance(1);
        assert!(objective_unit(&g, Objective::Ember).is_some());
    }

    /// Spawns Ember and has Thorn kill it.
    fn take_ember(g: &mut Game) {
        let ember = spawn_objective(g, Objective::Ember);
        kill(g, ember, THORN);
        g.tick();
    }

    #[test]
    fn ember_stacks_cap_at_4_and_raise_damage_5pct_each() {
        let mut g = sandbox();
        let b = g.balance().jungle.clone();
        assert_eq!((b.ember_max_stacks, b.ember_damage_per_stack), (4, 0.05));
        let dummy = spawn_dummy(&mut g, None, open_point(0), 1.0e6);
        let blue_minion = spawn_dummy(&mut g, Some(Team::Blue), open_point(1), 1000.0);
        let ratio = |g: &mut Game, source: UnitId| {
            g.apply_damage(dummy, 100.0, DamageType::True, Some(source)) / 100.0
        };
        let quill = g.champion_id(Seat(3));
        let red_quill = g.champion_id(Seat(8));
        assert_close(ratio(&mut g, quill), 1.00);
        take_ember(&mut g);
        assert_eq!(g.teams[0].ember_stacks, 1);
        assert_close(ratio(&mut g, quill), 1.05);
        for _ in 0..4 {
            take_ember(&mut g);
        }
        assert_eq!((g.teams[0].ember_stacks, g.teams[1].ember_stacks), (4, 0));
        assert_close(ratio(&mut g, quill), 1.20);
        assert_close(ratio(&mut g, red_quill), 1.00);
        assert_close(ratio(&mut g, blue_minion), 1.00);
        // For the rest of the game: through death and respawn.
        kill(&mut g, quill, Seat(8));
        g.tick();
        assert!(!g.champion(Seat(3)).alive);
        run_until(&mut g, 60.0, |g| g.champion(Seat(3)).alive);
        assert_close(ratio(&mut g, quill), 1.20);
    }

    /// Every respawn of an epic objective is announced on its spawn tick, as its
    /// first spawn is.
    #[test]
    fn objectives_are_announced_on_every_respawn() {
        let mut g = objectives_only();
        let b = g.balance().jungle.clone();
        for (o, respawn) in [
            (Objective::Ember, b.ember_respawn_secs),
            (Objective::Titan, b.titan_respawn_secs),
        ] {
            let id = spawn_objective(&mut g, o);
            kill(&mut g, id, THORN);
            g.tick();
            let died = g.tick - 1;
            g.advance(secs(respawn));
            let spawned = (died + secs(respawn), Event::ObjectiveSpawned(o));
            assert_eq!(g.events.last(), Some(&spawned), "{o:?}");
            assert!(objective_unit(&g, o).is_some(), "{o:?}");
        }
    }

    /// Ember kills beyond the fourth add no stack but still give every member of the
    /// team its gold and experience.
    #[test]
    fn ember_kills_beyond_four_still_reward() {
        let mut g = sandbox();
        for _ in 0..4 {
            take_ember(&mut g);
        }
        assert_eq!(g.teams[0].ember_stacks, 4);
        let def = g.balance().jungle.monster(MonsterKind::Ember);
        let (gold, xp) = (def.gold, def.xp);
        let before = Seat::ALL.map(|s| (g.champion_state(s).gold, total_xp(&g, s)));
        take_ember(&mut g);
        assert_eq!(g.teams[0].ember_stacks, 4);
        for (s, (gold_before, xp_before)) in Seat::ALL.into_iter().zip(before) {
            let blue = s.team() == Team::Blue;
            let (want_gold, want_xp) = if blue { (gold, xp) } else { (0.0, 0.0) };
            assert_close(g.champion_state(s).gold - gold_before, want_gold);
            assert_close(total_xp(&g, s) - xp_before, want_xp);
        }
    }

    #[test]
    fn titan_spawns_at_20min() {
        let mut g = objectives_only();
        let b = g.balance().jungle.clone();
        assert_eq!(
            (b.titan_first_spawn_secs, b.titan_respawn_secs),
            (1200.0, 360.0)
        );
        g.advance(secs(1200.0) - 1);
        assert_eq!(objective_unit(&g, Objective::Titan), None);
        g.advance(1);
        let titan = objective_unit(&g, Objective::Titan).expect("Titan is up");
        assert_eq!(g.unit(titan).unwrap().pos, g.map.pit(Objective::Titan));
        let spawned = (g.tick - 1, Event::ObjectiveSpawned(Objective::Titan));
        assert_eq!(g.events.last(), Some(&spawned));
        kill(&mut g, titan, RED_THORN);
        g.tick();
        g.advance(secs(360.0) - 1);
        assert_eq!(objective_unit(&g, Objective::Titan), None);
        g.advance(1);
        assert!(objective_unit(&g, Objective::Titan).is_some());
    }

    #[test]
    fn titan_blessing_living_members_only() {
        let mut g = sandbox();
        let b = g.balance().jungle.clone();
        assert_eq!(
            (b.titan_blessing_secs, b.titan_ad, b.titan_ap),
            (180.0, 30.0, 45.0)
        );
        let vesper = g.champion_id(Seat(2));
        kill(&mut g, vesper, Seat(7));
        g.tick();
        assert!(!g.champion(Seat(2)).alive);
        let titan = spawn_objective(&mut g, Objective::Titan);
        kill(&mut g, titan, THORN);
        g.tick();
        for s in Seat::ALL {
            let blessed = s.team() == Team::Blue && s != Seat(2);
            let expected = blessed.then_some(g.tick + secs(180.0));
            assert_eq!(status_until(&g, s, blessing), expected, "{s:?}");
        }
        g.tick();
        let c = g.champion(Seat(0));
        assert_close(c.stats.ad, c.base.ad + 30.0);
        assert_close(c.stats.ap, c.base.ap + 45.0);
        run_until(&mut g, 60.0, |g| g.champion(Seat(2)).alive);
        assert_eq!(status_until(&g, Seat(2), blessing), None);
    }

    #[test]
    fn titan_blessing_halves_recall_and_buffs_minions() {
        let mut g = sandbox();
        let b = g.balance().jungle.clone();
        assert_eq!(
            (
                b.titan_recall_factor,
                b.titan_aura_range,
                b.titan_minion_damage_dealt_pct,
                b.titan_minion_damage_taken_pct
            ),
            (0.5, 900.0, 0.5, -0.4)
        );
        // Red takes it; Red's other champions stay in their fountain, far away.
        let p = open_point(0);
        place(&mut g, RED_THORN, p);
        let titan = spawn_objective(&mut g, Objective::Titan);
        kill(&mut g, titan, RED_THORN);
        g.tick();
        assert_eq!(recall_time_factor(&b, g.champion(RED_THORN)), 0.5);
        assert_eq!(recall_time_factor(&b, g.champion(THORN)), 1.0);
        let c = &g.balance().combat;
        let edge = b.titan_aura_range + c.champion_radius + c.minion_radius;
        let near = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(edge, 0.0), 1.0e6);
        let far = spawn_dummy(
            &mut g,
            Some(Team::Red),
            p - Vec2::new(edge + 1.0, 0.0),
            1.0e6,
        );
        let enemy = spawn_dummy(&mut g, Some(Team::Blue), p + Vec2::new(0.0, 300.0), 1.0e6);
        let hit = |g: &mut Game, from: UnitId, to: UnitId| {
            g.apply_damage(to, 100.0, DamageType::True, Some(from))
        };
        assert_close(hit(&mut g, near, enemy), 150.0);
        assert_close(hit(&mut g, enemy, near), 60.0);
        assert_close(hit(&mut g, far, enemy), 100.0);
        assert_close(hit(&mut g, enemy, far), 100.0);
        // Only while a blessed champion is alive nearby.
        let red_thorn = g.champion_id(RED_THORN);
        kill(&mut g, red_thorn, THORN);
        g.tick();
        assert_close(hit(&mut g, near, enemy), 100.0);
    }

    /// The aura as a team can tell it (for standing-order estimates) counts a blessed
    /// champion only while that team sees it; the damage itself always counts it.
    #[test]
    fn titan_aura_as_seen_counts_only_seen_champions() {
        let mut g = sandbox();
        let p = open_point(0);
        let blessing = Status {
            kind: StatusKind::TitanBlessing(StatMods::default()),
            expires_at: secs(60.0),
            source: None,
        };
        let id = g.champion_id(RED_THORN);
        g.unit_mut(id).unwrap().statuses.push(blessing);
        place(&mut g, RED_THORN, p);
        let m = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(300.0, 0.0), 100.0);
        let taken =
            |g: &Game, seen_by| objective_mods(g, g.unit(m).unwrap(), seen_by).damage_taken_pct;
        let full = g.balance().jungle.titan_minion_damage_taken_pct;
        assert!(!crate::vision::is_visible(&g, Team::Blue, id));
        assert_eq!(taken(&g, None), full);
        assert_eq!(taken(&g, Some(Team::Red)), full);
        assert_eq!(taken(&g, Some(Team::Blue)), 0.0, "hidden from Blue");
        place(&mut g, THORN, p + Vec2::new(0.0, 300.0));
        assert!(crate::vision::is_visible(&g, Team::Blue, id));
        assert_eq!(taken(&g, Some(Team::Blue)), full, "seen by Blue");
    }

    #[test]
    fn objective_rewards_each_member() {
        let mut g = sandbox();
        let vesper = g.champion_id(Seat(2));
        kill(&mut g, vesper, Seat(7));
        g.tick();
        assert!(!g.champion(Seat(2)).alive);
        for (o, gold, xp) in [
            (Objective::Ember, 50.0, 200.0),
            (Objective::Titan, 300.0, 400.0),
        ] {
            let def = g.balance().jungle.monster(MonsterKind::for_objective(o));
            assert_eq!((def.gold, def.xp), (gold, xp));
            let before = Seat::ALL.map(|s| (g.champion_state(s).gold, total_xp(&g, s)));
            let id = spawn_objective(&mut g, o);
            kill(&mut g, id, THORN);
            g.tick();
            for (s, (gold_before, xp_before)) in Seat::ALL.into_iter().zip(before) {
                // Every member of the killing team, the dead one included.
                let (want_gold, want_xp) = if s.team() == Team::Blue {
                    (gold, xp)
                } else {
                    (0.0, 0.0)
                };
                let c = g.champion_state(s);
                assert_close(c.gold - gold_before, want_gold);
                assert_close(total_xp(&g, s) - xp_before, want_xp);
            }
        }
        assert_eq!(g.champion_state(THORN).log.monster_kills, 2);
    }

    #[test]
    fn camp_monsters_reward_their_killer() {
        let mut g = sandbox();
        for kind in [
            CampKind::Haste,
            CampKind::Fury,
            CampKind::Bats,
            CampKind::Golem,
            CampKind::Boars,
            CampKind::Lizards,
        ] {
            let def = g
                .balance()
                .jungle
                .monster(MonsterKind::for_camp(kind))
                .clone();
            if matches!(kind, CampKind::Haste | CampKind::Fury) {
                assert_eq!((def.gold, def.xp), (90.0, 150.0));
            } else {
                assert!((15.0..=25.0).contains(&def.gold), "{kind:?}");
                assert!((20.0..=40.0).contains(&def.xp), "{kind:?}");
            }
            let before = [THORN, Seat(2)].map(|s| (g.champion_state(s).gold, total_xp(&g, s)));
            let ids = {
                let c = camp(&g, Team::Blue, kind);
                spawn_camp(&mut g, c)
            };
            for &id in &ids {
                kill(&mut g, id, THORN);
            }
            g.tick();
            let n = ids.len() as f32;
            let gained = |g: &Game, i: usize, s: Seat| {
                (
                    g.champion_state(s).gold - before[i].0,
                    total_xp(g, s) - before[i].1,
                )
            };
            let (gold, xp) = gained(&g, 0, THORN);
            assert_close(gold, n * def.gold);
            assert_close(xp, n * def.xp);
            assert_eq!(gained(&g, 1, Seat(2)), (0.0, 0.0));
        }
        assert_eq!(g.champion_state(THORN).log.monster_kills, 12);
    }

    #[test]
    fn objective_events_emitted() {
        let mut g = sandbox();
        for (o, seat) in [(Objective::Ember, RED_THORN), (Objective::Titan, THORN)] {
            let id = spawn_objective(&mut g, o);
            assert_eq!(g.events.last(), Some(&(g.tick, Event::ObjectiveSpawned(o))));
            kill(&mut g, id, seat);
            g.tick();
            let killed = Event::ObjectiveKilled {
                objective: o,
                team: seat.team(),
                by: Some(seat),
            };
            assert_eq!(g.events.last(), Some(&(g.tick - 1, killed)));
        }
        assert_eq!(g.events.len(), 4);
        assert!(g.events.iter().all(|(_, e)| e.is_announcement()));
    }

    #[test]
    fn same_tick_objective_kill_is_credited_at_random() {
        let trials = 40;
        let mut blue = 0;
        for seed in 0..trials {
            let mut g = Game::new(GameConfig::sandbox(seed));
            let ember = spawn_objective(&mut g, Objective::Ember);
            kill(&mut g, ember, THORN);
            kill(&mut g, ember, RED_THORN);
            g.tick();
            let team = g.events.iter().find_map(|(_, e)| match e {
                Event::ObjectiveKilled { team, .. } => Some(*team),
                _ => None,
            });
            blue += u32::from(team.expect("announced") == Team::Blue);
        }
        assert!((8..=32).contains(&blue), "Blue credited {blue} of {trials}");
    }

    #[test]
    fn smite_damages_camp_monster() {
        let mut g = jungle_only();
        g.advance(secs(75.0));
        let golem = camp_monsters(&g, camp(&g, Team::Blue, CampKind::Golem))[0];
        let home = state(&g, golem).home;
        let at = beside(&g, home, 300.0);
        place(&mut g, THORN, at);
        let before = hp(&g, golem);
        g.issue(THORN, Command::Act(Action::Smite(golem))).unwrap();
        g.tick();
        let damage = smite_damage(&g.balance().summoners, 1);
        assert_close(hp(&g, golem), before - damage);
    }

    /// Thorn at level 1 next to `kind`'s blue camp attacks its monsters one by one,
    /// nearest first, smiting when Smite would finish the one he is on. Returns
    /// whether he cleared it alive, and his HP fraction at the end.
    fn thorn_clears(kind: CampKind, smite: bool) -> (bool, f32) {
        let mut g = jungle_only();
        g.advance(secs(75.0));
        let c = camp(&g, Team::Blue, kind);
        assert!(!camp_monsters(&g, c).is_empty(), "{kind:?} is up");
        let pos = g.map.camps[c.0 as usize].pos;
        let at = beside(&g, pos, 250.0);
        place(&mut g, THORN, at);
        let limit = g.tick + secs(120.0);
        loop {
            let me = g.champion(THORN);
            let left = camp_monsters(&g, c);
            if !me.alive || left.is_empty() || g.tick >= limit {
                return (me.alive && left.is_empty(), me.hp / me.stats.max_hp);
            }
            assert_eq!(g.champion_state(THORN).level, 1);
            let nearest = *left
                .iter()
                .min_by(|&&a, &&b| {
                    let d = |id| g.unit(id).unwrap().pos.distance_sq(me.pos);
                    d(a).total_cmp(&d(b))
                })
                .unwrap();
            let smite_hp = smite_damage(&g.balance().summoners, 1);
            if smite
                && hp(&g, nearest) <= smite_hp
                && g.tick >= me.champion().unwrap().spell_ready_at
            {
                g.issue(THORN, Command::Act(Action::Smite(nearest)))
                    .unwrap();
            }
            if g.champion_state(THORN).order == StandingOrder::Hold {
                attack(&mut g, THORN, nearest);
            }
            g.tick();
        }
    }

    #[test]
    fn thorn_solos_small_camp_at_level_1() {
        for kind in [
            CampKind::Bats,
            CampKind::Golem,
            CampKind::Boars,
            CampKind::Lizards,
        ] {
            let (cleared, hp_left) = thorn_clears(kind, false);
            assert!(cleared, "{kind:?}: Thorn did not clear it alive");
            assert!(hp_left > 0.25, "{kind:?}: {hp_left}");
        }
    }

    #[test]
    fn thorn_solos_buff_camps_with_smite() {
        for kind in [CampKind::Haste, CampKind::Fury] {
            let (cleared, hp_left) = thorn_clears(kind, true);
            assert!(cleared, "{kind:?}: Thorn did not clear it alive");
            assert!(hp_left > 0.25, "{kind:?}: {hp_left}");
        }
    }
}
