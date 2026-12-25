//! Per-tick execution of champions' standing orders (spec section 7.2), and recall
//! (spec section 6.11).
//!
//! Controllers act only on what their team sees: every enemy they fight, last-hit,
//! or avoid is one in the team's vision (`Unit::visible_to`). Casts and Smite they
//! decide on go through the same validate-and-pay functions as `Game::issue` and
//! resolve with the next tick's casts. A controller changes only its own champion
//! (path, attack, order) and the queue of paid casts, and decides from positions,
//! HP, minion and tower state, and other champions' attack targets as the AI phase
//! began, none of which anything earlier in the phase changes, so no champion reacts
//! to another's decisions of the same tick.

mod farm;

use crate::abilities::{self, Summoner, Targeting, smite_damage};
use crate::combat::begin_attack;
use crate::game::{Game, spawn_point};
use crate::jungle;
use crate::map::{CampId, CampSpec, Objective, StructureKind, find_path};
use crate::math::Vec2;
use crate::orders::{CastTarget, Reject, StandingOrder};
use crate::structures;
use crate::ties;
use crate::types::{Role, Seat, Slot, Team, Tick, UnitId, secs};
use crate::unit::{Unit, UnitKind};
use std::sync::Arc;

/// Path-finding is expensive, so automatic re-paths (a chase target moving) happen at
/// most once per this many ticks per unit. A new order plans its path at once, and so
/// does a chase with no planned path to follow (see `chase`).
pub(crate) const REPATH_TICKS: Tick = 10;
/// A chaser re-plans once its target is this far from where the last path was aimed.
const CHASE_REPATH_DIST: f32 = 100.0;

/// Runs one tick of a champion's standing order. `targets` holds every seat's attack
/// target as the AI phase began. Champions that cannot act (dead or at zero HP),
/// stunned champions, and dashing champions do nothing beyond tracking their attack
/// target's sighting (see `note_sighting`); a champion channelling a recall holds
/// still.
pub(crate) fn run_champion(game: &mut Game, id: UnitId, targets: &[Option<UnitId>; 10]) {
    let Some(i) = game.index_of(id) else {
        return;
    };
    note_sighting(game, i);
    let u = &game.units[i];
    if !u.can_act() || u.is_stunned() || u.dash.is_some() {
        return;
    }
    let Some(c) = u.champion() else {
        return;
    };
    if c.recall_done_at.is_some() || game.casting(id).is_some() {
        stop(game, i);
        return;
    }
    match c.order.clone() {
        StandingOrder::Hold if game.config.player_controls => stop(game, i),
        StandingOrder::Hold => hold(game, i),
        StandingOrder::MoveTo(dest) => move_to(game, i, dest),
        StandingOrder::AttackUnit { target, cast } => attack_unit(game, i, target, &cast),
        StandingOrder::AttackMove(dest) => attack_move(game, i, dest),
        StandingOrder::Farm(lane) => farm::farm(game, i, lane, false),
        StandingOrder::Push(lane) => farm::farm(game, i, lane, true),
        StandingOrder::ClearCamp(camp) => clear_camp(game, i, camp),
        StandingOrder::TakeObjective(o) => take_objective(game, i, o),
        StandingOrder::Follow(ally) => follow(game, i, ally, targets[usize::from(ally.0)]),
        StandingOrder::Retreat => retreat(game, i),
    }
}

pub(crate) fn stop(game: &mut Game, i: usize) {
    let u = &mut game.units[i];
    u.path.clear();
    u.path_goal = None;
}

/// Stops the unit at `units[i]` (see `stop`), drops its attack (see
/// `AttackState::cancel`), and for a champion makes the order `Hold`.
fn stop_and_hold(game: &mut Game, i: usize) {
    stop(game, i);
    let now = game.tick;
    let u = &mut game.units[i];
    u.attack.cancel(now);
    if let Some(c) = u.champion_mut() {
        c.order = StandingOrder::Hold;
        c.attack_seen = None;
    }
}

/// Ends the current order: the champion stops and holds.
fn finish(game: &mut Game, i: usize) {
    stop_and_hold(game, i);
}

/// Starts `seat`'s recall: the champion drops its attack and path, holds, and
/// channels for `recall_secs` times its `jungle::recall_time_factor`. A champion
/// already recalling keeps its channel. A recall cannot start while stunned or
/// dashing (`Disabled`). The caller has checked that the champion is alive.
pub(crate) fn start_recall(game: &mut Game, seat: Seat) -> Result<(), Reject> {
    let now = game.tick;
    let b = Arc::clone(&game.config.balance);
    let u = game.champion(seat);
    let c = u.champion().expect("champion units hold champion state");
    if c.recall_done_at.is_some() {
        return Ok(());
    }
    if abilities::stunned_during(u, now) || u.dash.is_some() || game.casting(u.id).is_some() {
        return Err(Reject::Disabled);
    }
    let channel = secs(b.controller.recall_secs * jungle::recall_time_factor(&b.jungle, u));
    let i = game.index_of(u.id).expect("champions are never removed");
    stop_and_hold(game, i);
    let c = game.units[i].champion_mut().expect("champion state");
    c.recall_done_at = Some(now + channel);
    Ok(())
}

/// Completes every recall whose channel ends with this tick: the champion appears
/// at its spot in its fountain and holds. Runs after the tick's damage (any of which
/// would have cancelled the recall) and before vision, and recalls only move their
/// own champion, so all complete together and neither team's lands first. A champion
/// that died drops its recall.
pub(crate) fn recall_phase(game: &mut Game) {
    let now = game.tick;
    for seat in Seat::ALL {
        let home = spawn_point(&game.map, seat);
        let Some(i) = game.index_of(game.champion_id(seat)) else {
            continue;
        };
        let u = &mut game.units[i];
        let alive = u.can_act();
        let Some(c) = u.champion_mut() else {
            continue;
        };
        // Due on the tick that completes the channel.
        let due = c.recall_done_at.is_some_and(|at| now + 1 >= at);
        if !alive {
            c.recall_done_at = None;
        }
        if !(alive && due) {
            continue;
        }
        c.recall_done_at = None;
        u.pos = home;
        stop_and_hold(game, i);
    }
}

/// Plans a path to `dest` on the first tick of the order (a new order clears
/// `path_goal`); holds on arrival or when no route exists.
fn move_to(game: &mut Game, i: usize, dest: Vec2) {
    let u = &game.units[i];
    match u.path_goal {
        Some(_) if u.path.is_empty() => finish(game, i),
        Some(_) => {}
        None => {
            if !plan_path(game, i, dest) {
                finish(game, i);
            }
        }
    }
}

/// Heads for the walkable point nearest the fixed point `dest`: straight when the line
/// to it is clear, otherwise along a planned path, planned again (throttled) only
/// after something else, such as a fight, took the champion off it. Stays put on
/// arrival.
fn go_to(game: &mut Game, i: usize, dest: Vec2) {
    let dest = game.map.grid.nearest_walkable(dest);
    let u = &game.units[i];
    if u.path_goal == Some(dest) {
        return;
    }
    if game.map.grid.line_of_sight(u.pos, dest) {
        let u = &mut game.units[i];
        u.path.clear();
        u.path.push(dest);
        u.path_goal = Some(dest);
    } else if game.tick >= u.repath_at {
        plan_path(game, i, dest);
    }
}

/// Records the tick and position at which an `AttackUnit` holder's team sees its
/// target, whether or not the holder can act, so the out-of-sight clock in
/// `attack_unit` counts only the time the target has really been hidden. Once the
/// target has been out of sight for `lose_target_secs` the order ends, even while
/// the holder is stunned or dashing.
fn note_sighting(game: &mut Game, i: usize) {
    let u = &game.units[i];
    let Some(StandingOrder::AttackUnit { target, .. }) = u.champion().map(|c| &c.order) else {
        return;
    };
    let now = game.tick;
    let seen = game
        .unit(*target)
        .filter(|t| u.team.is_some_and(|team| t.visible_to[team.index()]))
        .map(|t| (now, t.pos));
    let last = u.champion().and_then(|c| c.attack_seen);
    let lose_after = secs(game.balance().vision.lose_target_secs);
    match (seen, last) {
        (Some(seen), _) => {
            if let Some(c) = game.units[i].champion_mut() {
                c.attack_seen = Some(seen);
            }
        }
        (None, Some((at, _))) if now - at >= lose_after => finish(game, i),
        _ => {}
    }
}

/// Attacks the target while the team sees it (see `engage`), casting the listed
/// abilities on it (see `cast_listed`). Out of sight, the champion starts no attack
/// and heads for where it last saw the target; once that has lasted
/// `lose_target_secs`, the order ends (see `note_sighting`). Whether a target out of
/// sight lives makes no difference, so the order reveals nothing hidden. It ends at
/// once when the team saw the target go: a structure seen destroyed, or a unit that
/// died (or expired or was replaced, for a ward) in the team's sight
/// (`Game::seen_going`). A unit that left sight in the tick it went counts as out of
/// sight.
fn attack_unit(game: &mut Game, i: usize, target: UnitId, cast: &[Slot]) {
    let now = game.tick;
    let u = &game.units[i];
    let seen = |t: &&Unit| u.team.is_some_and(|team| t.visible_to[team.index()]);
    match game.unit(target).filter(seen) {
        Some(t) if t.alive => {
            cast_listed(game, i, target, cast);
            engage(game, i, target);
            return;
        }
        Some(_) => {
            finish(game, i);
            return;
        }
        None => {}
    }
    let saw_go = u
        .team
        .is_some_and(|team| game.seen_going[team.index()].contains(&target));
    let lose_after = secs(game.balance().vision.lose_target_secs);
    match u.champion().and_then(|c| c.attack_seen) {
        Some(_) if saw_go => finish(game, i),
        Some((at, pos)) if now - at < lose_after => {
            // A windup already under way still lands; no new attack starts.
            if u.attack.windup_done_at.is_none() {
                chase(game, i, pos);
            }
        }
        _ => finish(game, i),
    }
}

/// Casts each ability of an `AttackUnit` cast list on the visible `target` once it is
/// in range: an enemy-targeted ability on the target within the ability's range, a
/// point ability (skillshots included) at the target's current position once that
/// is within the ability's range of the caster's centre, and a self-cast ability once
/// the target is in attack range. Each goes through `abilities::cast`, which refuses
/// one that is not ready at no cost; it is tried again on later ticks.
fn cast_listed(game: &mut Game, i: usize, target: UnitId, cast: &[Slot]) {
    let balance = Arc::clone(&game.config.balance);
    for &slot in cast {
        let (me, Some(t)) = (&game.units[i], game.unit(target)) else {
            return;
        };
        let Some(c) = me.champion() else {
            return;
        };
        let def = &balance.champion(c.champ).abilities[slot.index()];
        let aim = match def.targeting {
            Targeting::SelfCast => me
                .in_range(t, me.stats.attack_range)
                .then_some(CastTarget::None),
            Targeting::EnemyUnit | Targeting::EnemyChampion => me
                .in_range(t, def.range)
                .then_some(CastTarget::Unit(target)),
            Targeting::Point => {
                (me.pos.distance(t.pos) <= def.range).then_some(CastTarget::Point(t.pos))
            }
            Targeting::AllyChampion | Targeting::OtherAllyChampion => None,
        };
        if let Some(aim) = aim {
            let seat = c.seat;
            // A refused cast costs nothing.
            let _ = abilities::cast(game, seat, slot, aim);
        }
    }
}

/// Whether `me` may fight `e`: a living unit of the other team that `me`'s team
/// sees, and a champion, a minion, or a structure that can be damaged. Wards and
/// neutral monsters are left to explicit orders.
fn hostile(game: &Game, me: &Unit, e: &Unit) -> bool {
    let Some(team) = me.team else {
        return false;
    };
    e.team == Some(team.other())
        && e.can_act()
        && e.visible_to[team.index()]
        && match e.kind {
            UnitKind::Champion(_) | UnitKind::Minion(_) => true,
            UnitKind::Structure(_) => structures::is_vulnerable(game, e.id),
            UnitKind::Monster(_) | UnitKind::Ward(_) => false,
        }
}

/// The closest of `units` to `from`, with ties broken as `side` sees the map (see
/// `ties::side_key`).
fn nearest<'a>(side: Team, from: Vec2, units: impl Iterator<Item = &'a Unit>) -> Option<&'a Unit> {
    units.min_by(|a, b| {
        let (da, db) = (a.pos.distance_sq(from), b.pos.distance_sq(from));
        let tie = || ties::side_key(side, a).cmp(&ties::side_key(side, b));
        da.total_cmp(&db).then_with(tie)
    })
}

/// `me`'s current attack target while it passes `ok`, else the nearest unit that does
/// (see `nearest`).
fn target_or_nearest(game: &Game, me: &Unit, ok: impl Fn(&Unit) -> bool) -> Option<UnitId> {
    let current = me.attack.target.and_then(|id| game.unit(id));
    if let Some(u) = current.filter(|u| ok(u)) {
        return Some(u.id);
    }
    nearest(me.team?, me.pos, game.units.iter().filter(|u| ok(u))).map(|u| u.id)
}

/// The enemy the champion at `units[i]` fights among those `hostile` to it within
/// `reach` (edge to edge): its current attack target while that qualifies, else the
/// nearest.
fn fight_target(game: &Game, i: usize, reach: f32) -> Option<UnitId> {
    let me = &game.units[i];
    target_or_nearest(game, me, |e| hostile(game, me, e) && me.in_range(e, reach))
}

/// `Hold`: stays put and attacks an enemy in attack range (see `fight_target`).
fn hold(game: &mut Game, i: usize) {
    stop(game, i);
    let range = game.units[i].stats.attack_range;
    if let Some(t) = fight_target(game, i, range) {
        engage(game, i, t);
    }
}

/// `AttackMove`: fights enemies within `attack_move_radius` (see `fight_target`) and
/// otherwise heads for `dest`, where it stays, still fighting what comes near.
fn attack_move(game: &mut Game, i: usize, dest: Vec2) {
    let radius = game.balance().controller.attack_move_radius;
    match fight_target(game, i, radius) {
        Some(t) => engage(game, i, t),
        None => go_to(game, i, dest),
    }
}

/// `Follow`: attacks the ally's attack target (`ally_target`, as the AI phase began)
/// when the team sees it; otherwise moves toward the ally once beyond `follow_max` of
/// it (edge to edge) and keeps closing in until within `follow_min`. The order ends
/// if the ally dies.
fn follow(game: &mut Game, i: usize, ally: Seat, ally_target: Option<UnitId>) {
    let a = game.champion(ally);
    if !a.can_act() {
        finish(game, i);
        return;
    }
    let me = &game.units[i];
    let target = ally_target.and_then(|id| game.unit(id)).filter(|t| {
        t.can_act() && t.team != me.team && me.team.is_some_and(|tm| t.visible_to[tm.index()])
    });
    if let Some(t) = target {
        let t = t.id;
        engage(game, i, t);
        return;
    }
    let b = &game.balance().controller;
    let closing_in = !me.path.is_empty() && !me.in_range(a, b.follow_min);
    if !me.in_range(a, b.follow_max) || closing_in {
        let to = a.pos;
        chase(game, i, to);
    } else {
        stop(game, i);
    }
}

fn is_tower(u: &Unit) -> bool {
    matches!(
        &u.kind,
        UnitKind::Structure(s)
            if matches!(s.kind, StructureKind::Tower { .. } | StructureKind::CoreTower { .. })
    )
}

/// `Retreat`: plans once a path to the nearest standing allied tower closer to the
/// fountain than the champion is (none that lies ahead) and on from there to the
/// fountain, or straight to the fountain when there is none, then walks it. The order
/// stays in force in the fountain.
fn retreat(game: &mut Game, i: usize) {
    let u = &game.units[i];
    let Some(team) = u.team.filter(|_| u.path_goal.is_none()) else {
        return;
    };
    let grid = &game.map.grid;
    let fountain = game.map.fountains[team.index()];
    let home = u.pos.distance(fountain);
    let behind = |t: &&Unit| t.pos.distance(fountain) < home;
    let towers = game
        .units
        .iter()
        .filter(|t| t.team == u.team && t.alive && is_tower(t))
        .filter(behind);
    let mut path = Vec::new();
    let mut from = u.pos;
    if let Some(leg) = nearest(team, u.pos, towers).and_then(|t| find_path(grid, from, t.pos)) {
        from = leg.last().copied().unwrap_or(from);
        path = leg;
    }
    if let Some(leg) = find_path(grid, from, fountain) {
        path.extend(leg);
    }
    let now = game.tick;
    let u = &mut game.units[i];
    u.path = path;
    u.path_goal = Some(fountain);
    u.repath_at = now + REPATH_TICKS;
}

/// `ClearCamp`: fights the camp's monsters its team sees (its current target while it
/// lives, else the nearest), and otherwise heads for the camp. The order ends once
/// the team sees the camp empty: none of its monsters in sight, and every spot where
/// one spawns in the team's vision. A camp out of sight is walked to whether it is
/// up or not.
fn clear_camp(game: &mut Game, i: usize, camp: CampId) {
    let map = Arc::clone(&game.map);
    let Some(spec) = map.camps.get(usize::from(camp.0)) else {
        finish(game, i);
        return;
    };
    let me = &game.units[i];
    let Some(team) = me.team else {
        return;
    };
    let of_camp = |u: &Unit| {
        u.can_act()
            && u.visible_to[team.index()]
            && u.monster().is_some_and(|m| m.camp == Some(camp))
    };
    let target = target_or_nearest(game, me, of_camp);
    match target {
        Some(t) => engage(game, i, t),
        None if sees_camp_spots(game, team, spec) => finish(game, i),
        None => go_to(game, i, spec.pos),
    }
}

/// Whether `team` sees every spot where a monster of the camp `spec` stands when it
/// spawns; with none of the camp's monsters in sight, the team sees it empty (see
/// `clear_camp`).
fn sees_camp_spots(game: &Game, team: Team, spec: &CampSpec) -> bool {
    (spec.monster_offsets.iter()).all(|&o| crate::vision::sees_point(game, team, spec.pos + o))
}

/// `TakeObjective`: fights the epic monster once the team sees it, smiting it when it
/// is within Smite's damage (see `smite_if_lethal`), and otherwise heads for its
/// pit. Whether it is alive is public: the order is refused for an objective that is
/// not (`Game::issue`), and ends as soon as the objective dies.
fn take_objective(game: &mut Game, i: usize, o: Objective) {
    let Some(obj) = jungle::objective_unit(game, o) else {
        finish(game, i);
        return;
    };
    let me = &game.units[i];
    let seen = me
        .team
        .is_some_and(|team| crate::vision::is_visible(game, team, obj));
    if !seen {
        let pit = game.map.pit(o);
        go_to(game, i, pit);
        return;
    }
    smite_if_lethal(game, i, obj);
    engage(game, i, obj);
}

/// Smites `target` when the champion has Smite ready and the target's HP is within
/// its damage. `abilities::cast_summoner` checks sight and range and pays.
fn smite_if_lethal(game: &mut Game, i: usize, target: UnitId) {
    let (me, Some(t)) = (&game.units[i], game.unit(target)) else {
        return;
    };
    let Some(c) = me.champion() else {
        return;
    };
    let lethal = t.hp <= smite_damage(&game.balance().summoners, c.level);
    if c.seat.role() == Role::Jungle && game.tick >= c.spell_ready_at && lethal {
        let seat = c.seat;
        // Out of range or otherwise refused, it costs nothing.
        let _ = abilities::cast_summoner(game, seat, Summoner::Smite, CastTarget::Unit(target));
    }
}

/// One tick of fighting a living `target`: wait out a windup, attack when in range,
/// otherwise chase it (see `chase`).
pub(crate) fn engage(game: &mut Game, i: usize, target: UnitId) {
    let Some(t) = game.unit(target) else {
        return;
    };
    let u = &game.units[i];
    if u.attack.windup_done_at.is_some() {
        return;
    }
    let target_pos = t.pos;
    if u.in_range(t, u.stats.attack_range) {
        let id = u.id;
        stop(game, i);
        begin_attack(game, id, target);
        return;
    }
    chase(game, i, target_pos);
}

/// Heads for `target_pos`: straight when the line to it is clear, otherwise along a
/// planned path. With no planned path to follow (the chase went straight, or the
/// champion stopped) it plans one at once; a planned path is re-planned (throttled)
/// when `target_pos` is more than `CHASE_REPATH_DIST` from where it was aimed.
fn chase(game: &mut Game, i: usize, target_pos: Vec2) {
    let u = &game.units[i];
    if game.map.grid.line_of_sight(u.pos, target_pos) {
        let u = &mut game.units[i];
        u.path.clear();
        u.path.push(target_pos);
        u.path_goal = None;
        return;
    }
    let plan = u.path_goal.is_none_or(|goal| {
        goal.distance(target_pos) > CHASE_REPATH_DIST && game.tick >= u.repath_at
    });
    if plan {
        plan_path(game, i, target_pos);
    }
}

/// Plans a new path to the walkable point nearest `dest`; false if there is no route.
pub(crate) fn plan_path(game: &mut Game, i: usize, dest: Vec2) -> bool {
    let grid = &game.map.grid;
    let u = &mut game.units[i];
    let path = find_path(grid, u.pos, grid.nearest_walkable(dest));
    u.path_goal = Some(dest);
    u.repath_at = game.tick + REPATH_TICKS;
    let found = path.is_some();
    u.path = path.unwrap_or_default();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abilities::smite_damage;
    use crate::champions::ChampionKind;
    use crate::combat::basic_attack_damage;
    use crate::effects::{Dash, DashDest, start_dash};
    use crate::events::Event;
    use crate::game::GameConfig;
    use crate::jungle::{camp_monsters, spawn_camp, spawn_objective};
    use crate::map::{CampId, CampKind, Objective, StructureKind, TowerTier};
    use crate::math::Vec2;
    use crate::orders::{Action, CastTarget, Command, StandingOrder, WardKind};
    use crate::stats::{DamageType, StatMods};
    use crate::structures::structure_id;
    use crate::testkit::*;
    use crate::types::{Lane, Role, Seat, Slot, Team, secs};
    use crate::unit::{AttackState, Status, StatusKind, UnitKind};
    use crate::vision;

    fn order(g: &mut Game, seat: Seat, o: StandingOrder) {
        g.issue(seat, Command::Order(o)).unwrap();
    }

    fn with_status(g: &mut Game, seat: Seat, kind: StatusKind) {
        let id = g.champion_id(seat);
        let expires_at = g.tick + secs(10.0);
        g.unit_mut(id).unwrap().statuses.push(Status {
            kind,
            expires_at,
            source: None,
        });
    }

    #[test]
    fn move_to_reaches_point_at_move_speed() {
        let mut g = sandbox();
        let s = Seat(0);
        let p = open_point(0);
        place(&mut g, s, p);
        let dest = p + Vec2::new(0.0, 345.0);
        order(&mut g, s, StandingOrder::MoveTo(dest));
        run_secs(&mut g, 0.5);
        let y = g.champion(s).pos.y;
        assert!((y - (p.y + 172.5)).abs() < 10.0, "{y}");
        run_secs(&mut g, 1.0);
        assert!(g.champion(s).pos.distance(dest) < 1.0);
        assert_eq!(g.champion_state(s).order, StandingOrder::Hold);
    }

    #[test]
    fn crowd_control_rules() {
        let p = open_point(0);
        let north = p + Vec2::new(0.0, 400.0);
        for (kind, can_attack) in [(StatusKind::Stun, false), (StatusKind::Root, true)] {
            let mut g = sandbox();
            place(&mut g, Seat(0), p);
            with_status(&mut g, Seat(0), kind);
            order(&mut g, Seat(0), StandingOrder::MoveTo(north));
            run_secs(&mut g, 1.0);
            assert_eq!(g.champion(Seat(0)).pos, p, "{kind:?} stops movement");
            let d = spawn_dummy(&mut g, None, p + Vec2::new(100.0, 0.0), 1000.0);
            let target = StandingOrder::AttackUnit {
                target: d,
                cast: vec![],
            };
            order(&mut g, Seat(0), target);
            run_secs(&mut g, 1.0);
            let attacked = g.unit(d).unwrap().hp < 1000.0;
            assert_eq!(attacked, can_attack, "{kind:?} attack");
            if !can_attack {
                assert_eq!(g.champion(Seat(0)).attack, AttackState::default());
            }
        }
        let mut g = sandbox();
        place(&mut g, Seat(0), p);
        with_status(&mut g, Seat(0), StatusKind::Slow(0.5));
        order(&mut g, Seat(0), StandingOrder::MoveTo(north));
        run_secs(&mut g, 1.0);
        let moved = g.champion(Seat(0)).pos.distance(p);
        assert!((moved - 345.0 * 0.5).abs() < 1.0, "{moved}");
    }

    /// West of the central wall block in Blue's west jungle; `hidden(dy)` points east
    /// of the block are walkable and out of its line of sight. Paths to points with
    /// `dy >= 0` go around the block's north side, to `dy <= -300` around its south side.
    fn west_of_block() -> Vec2 {
        Vec2::new(2150.0, 5800.0)
    }

    fn hidden(dy: f32) -> Vec2 {
        let p = Vec2::new(3450.0, 5800.0 + dy);
        let map = crate::map::MapData::standard();
        assert!(map.grid.is_walkable(p) && !map.grid.line_of_sight(west_of_block(), p));
        p
    }

    /// An allied ward east of the block, so that Blue sees the `hidden` points the
    /// chaser cannot.
    fn ward_east_of_block(g: &mut Game) -> UnitId {
        spawn_ward(g, Seat(4), WardKind::Sentry, Vec2::new(3600.0, 5650.0))
    }

    fn attack(target: UnitId) -> StandingOrder {
        StandingOrder::AttackUnit {
            target,
            cast: vec![],
        }
    }

    #[test]
    fn new_move_order_plans_at_once() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        order(
            &mut g,
            Seat(0),
            StandingOrder::MoveTo(p + Vec2::new(0.0, 400.0)),
        );
        g.advance(3);
        let before = g.champion(Seat(0)).pos;
        order(
            &mut g,
            Seat(0),
            StandingOrder::MoveTo(p - Vec2::new(0.0, 400.0)),
        );
        g.tick();
        assert!(g.champion(Seat(0)).pos.y < before.y);
    }

    #[test]
    fn new_attack_target_plans_at_once() {
        let mut g = sandbox();
        place(&mut g, Seat(0), west_of_block());
        ward_east_of_block(&mut g);
        let north = spawn_dummy(&mut g, None, hidden(0.0), 1000.0);
        let south_pos = hidden(-300.0);
        let south = spawn_dummy(&mut g, None, south_pos, 1000.0);
        order(&mut g, Seat(0), attack(north));
        g.advance(3);
        let before = g.champion(Seat(0)).pos;
        assert!(
            before.y > west_of_block().y,
            "heading around the north side"
        );
        assert!(!g.map.grid.line_of_sight(before, south_pos));
        order(&mut g, Seat(0), attack(south));
        g.tick();
        let c = g.champion(Seat(0));
        assert_eq!(c.path_goal, Some(south_pos));
        assert!(c.pos.y < before.y, "turned toward the south side");
    }

    #[test]
    fn chase_behind_walls_repaths_only_when_target_moved_far_and_throttled() {
        let mut g = sandbox();
        place(&mut g, Seat(0), west_of_block());
        // Rooted, so the chaser plans paths but never moves and the wall stays between them.
        with_status(&mut g, Seat(0), StatusKind::Root);
        ward_east_of_block(&mut g);
        let d0 = hidden(0.0);
        let d = spawn_dummy(&mut g, None, d0, 1000.0);
        order(&mut g, Seat(0), attack(d));
        g.tick();
        let c = g.champion(Seat(0));
        assert_eq!((c.path_goal, c.repath_at), (Some(d0), REPATH_TICKS));

        // Moved 150, but the last path is under 10 ticks old.
        let d1 = hidden(150.0);
        g.unit_mut(d).unwrap().pos = d1;
        g.advance(REPATH_TICKS - 1);
        assert_eq!(g.champion(Seat(0)).path_goal, Some(d0));
        g.advance(1);
        assert_eq!(g.champion(Seat(0)).path_goal, Some(d1));

        // Moved 50 since the last path: keep it.
        g.unit_mut(d).unwrap().pos = hidden(200.0);
        g.advance(REPATH_TICKS);
        assert_eq!(g.champion(Seat(0)).path_goal, Some(d1));
    }

    #[test]
    fn chase_with_clear_line_ignores_repath_throttle() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        let d = spawn_dummy(&mut g, None, p + Vec2::new(100.0, 0.0), 1000.0);
        order(&mut g, Seat(0), attack(d));
        let def = g.balance().champion(crate::champions::ChampionKind::Gravel);
        g.advance(secs(def.windup_frac / def.base.attack_speed));
        assert!(g.unit(d).unwrap().hp < 1000.0);
        // As if the chaser had planned a path 2 ticks ago.
        let me = g.champion_id(Seat(0));
        let throttled_until = g.tick + REPATH_TICKS - 2;
        g.unit_mut(me).unwrap().repath_at = throttled_until;
        g.unit_mut(d).unwrap().pos = p + Vec2::new(400.0, 0.0);
        g.tick();
        let c = g.champion(Seat(0));
        assert!(c.pos.x > p.x, "chaser moved toward the target");
        assert_eq!(c.repath_at, throttled_until, "no path was planned");
    }

    #[test]
    fn chase_that_loses_its_clear_line_plans_at_once() {
        let mut g = sandbox();
        place(&mut g, Seat(0), west_of_block());
        // Rooted, so the chaser plans paths but never moves.
        with_status(&mut g, Seat(0), StatusKind::Root);
        ward_east_of_block(&mut g);
        let d = spawn_dummy(&mut g, None, hidden(0.0), 1000.0);
        order(&mut g, Seat(0), attack(d));
        g.tick();
        assert_eq!(g.champion(Seat(0)).path_goal, Some(hidden(0.0)));
        // The target steps into the clear: the chaser goes straight at it.
        let clear = west_of_block() + Vec2::new(0.0, 400.0);
        assert!(g.map.grid.line_of_sight(west_of_block(), clear));
        g.unit_mut(d).unwrap().pos = clear;
        g.tick();
        assert_eq!(g.champion(Seat(0)).path, vec![clear]);
        // Back behind the wall within the re-path throttle, it is not lost.
        let back = hidden(-200.0);
        g.unit_mut(d).unwrap().pos = back;
        g.tick();
        assert!(g.tick < REPATH_TICKS);
        assert_eq!(g.champion(Seat(0)).path_goal, Some(back), "planned at once");
    }

    #[test]
    fn out_of_sight_clock_runs_while_chaser_is_dashing() {
        let mut g = sandbox();
        place(&mut g, Seat(0), west_of_block());
        let ward = ward_east_of_block(&mut g);
        let target = hidden(0.0);
        let d = spawn_dummy(&mut g, None, target, 1000.0);
        order(&mut g, Seat(0), attack(d));
        // A slow two-second dash west, away from the target.
        let me = g.champion_id(Seat(0));
        let dash = Dash {
            dest: DashDest::Point {
                to: west_of_block() - Vec2::new(150.0, 0.0),
                stop_at: None,
            },
            speed: 75.0,
            strike: None,
        };
        start_dash(&mut g, me, dash);
        g.advance(secs(1.5));
        assert!(crate::vision::is_visible(&g, Team::Blue, d));
        // The ward goes, and with it Blue's sight of the target, near the dash's end.
        g.units.retain(|u| u.id != ward);
        crate::vision::vision_phase(&mut g);
        assert!(!crate::vision::is_visible(&g, Team::Blue, d));
        let hidden_at = g.tick;
        while g.champion(Seat(0)).dash.is_some() {
            g.tick();
        }
        // Out of sight for well under `lose_target_secs`: the order stands.
        assert!(g.tick - hidden_at < secs(1.0));
        g.tick();
        assert_eq!(g.champion_state(Seat(0)).order, attack(d));
        assert_eq!(
            g.champion_state(Seat(0)).attack_seen,
            Some((hidden_at - 1, target))
        );
    }

    #[test]
    fn attack_order_ends_when_target_dies() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        let d = spawn_dummy(&mut g, None, p + Vec2::new(100.0, 0.0), 50.0);
        let target = StandingOrder::AttackUnit {
            target: d,
            cast: vec![],
        };
        order(&mut g, Seat(0), target);
        run_secs(&mut g, 1.0);
        assert!(g.unit(d).is_none(), "dead minions are removed");
        assert_eq!(g.champion_state(Seat(0)).order, StandingOrder::Hold);
    }

    #[test]
    fn attack_order_ends_at_once_when_target_dies_in_sight() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        hold_fire(&mut g, Seat(0));
        let d = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(600.0, 0.0), 1000.0);
        let target = StandingOrder::AttackUnit {
            target: d,
            cast: vec![],
        };
        order(&mut g, Seat(0), target.clone());
        g.tick();
        // It dies in the next tick, in Blue's sight; the order ends on the tick after.
        g.apply_damage(d, 1e6, DamageType::True, None);
        g.tick();
        assert_eq!(g.champion_state(Seat(0)).order, target);
        g.tick();
        assert_eq!(g.champion_state(Seat(0)).order, StandingOrder::Hold);
    }

    /// Waves on, no camps or epic objectives.
    fn waves_only() -> Game {
        Game::new(GameConfig {
            spawn_jungle: false,
            spawn_objectives: false,
            ..GameConfig::default()
        })
    }

    fn run_until(g: &mut Game, limit_secs: f32, done: impl Fn(&Game) -> bool) {
        let limit = g.tick + secs(limit_secs);
        while !done(g) {
            assert!(g.tick < limit, "timed out");
            g.tick();
        }
    }

    /// A stretch of Blue's bot lane with a clear line along y = 800 between `lane(0)`
    /// and `lane(1250)`, where no Red structure reaches.
    fn lane(dx: f32) -> Vec2 {
        Vec2::new(6200.0 + dx, 800.0)
    }

    fn blue_camp(g: &Game, kind: CampKind) -> CampId {
        let c = g
            .map
            .camps
            .iter()
            .find(|c| c.side == Team::Blue && c.kind == kind);
        c.unwrap().id
    }

    /// Whether a tower shot is flying at `target`.
    fn tower_shot_at(g: &Game, target: UnitId) -> bool {
        g.projectiles.iter().any(|p| {
            matches!(p.kind, crate::combat::ProjectileKind::Homing { target: t, .. } if t == target)
                && g.unit(p.owner)
                    .is_some_and(|u| matches!(u.kind, UnitKind::Structure(_)))
        })
    }

    #[test]
    fn move_to_wall_or_offmap_goes_to_nearest_walkable() {
        let wall = Vec2::new(2800.0, 5800.0);
        let offmap = Vec2::new(-3000.0, 6500.0);
        for (start, dest) in [(west_of_block(), wall), (Vec2::new(800.0, 6500.0), offmap)] {
            let mut g = sandbox();
            assert!(!g.map.grid.is_walkable(dest));
            place(&mut g, Seat(0), start);
            order(&mut g, Seat(0), StandingOrder::MoveTo(dest));
            let s = Seat(0);
            run_until(&mut g, 20.0, |g| {
                g.champion_state(s).order == StandingOrder::Hold
            });
            let at = g.champion(s).pos;
            let nearest = g.map.grid.nearest_walkable(dest);
            assert!(
                at.distance(nearest) < 1.0,
                "{dest:?}: {at:?} vs {nearest:?}"
            );
        }
    }

    #[test]
    fn hold_attacks_in_range_without_moving() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        let near = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(150.0, 0.0), 1000.0);
        let far = spawn_dummy(&mut g, Some(Team::Red), p - Vec2::new(400.0, 0.0), 1000.0);
        let neutral = spawn_monster(&mut g, p + Vec2::new(0.0, 150.0), 1000.0);
        run_secs(&mut g, 3.0);
        assert_eq!(g.champion(Seat(0)).pos, p);
        assert!(
            g.unit(near).unwrap().hp < 1000.0,
            "attacks the enemy in range"
        );
        assert_eq!(g.unit(far).unwrap().hp, 1000.0, "does not chase");
        assert_eq!(g.unit(neutral).unwrap().hp, 1000.0, "leaves monsters alone");
        assert_eq!(g.champion_state(Seat(0)).order, StandingOrder::Hold);
    }

    /// Inside the bush at the west jungle's lane entrance, and a point outside it with
    /// a clear line into it, 400 apart.
    const IN_BUSH: Vec2 = Vec2 {
        x: 2150.0,
        y: 6500.0,
    };
    const OUTSIDE_BUSH: Vec2 = Vec2 {
        x: 2200.0,
        y: 6100.0,
    };

    /// Blue's Gravel at `p`, or Red's at `mirror(p)`, with two enemy dummies of `hp`
    /// at the same distance, spawned in either order, under `order`. Where the attack
    /// target stands after `ticks` ticks, mapped back to Blue's side of the map.
    fn tied_target(team: Team, spawn_reversed: bool, hp: f32, order: StandingOrder) -> Vec2 {
        let side = |p: Vec2| match team {
            Team::Blue => p,
            Team::Red => crate::map::mirror(p),
        };
        let mut g = sandbox();
        let seat = Seat::of(team, Role::Top);
        let p = open_point(0);
        place(&mut g, seat, side(p));
        let mut spots = [p + Vec2::new(120.0, 0.0), p + Vec2::new(0.0, 120.0)];
        if spawn_reversed {
            spots.reverse();
        }
        for at in spots {
            spawn_dummy(&mut g, Some(team.other()), side(at), hp);
        }
        g.issue(seat, Command::Order(order)).unwrap();
        g.tick();
        let target = g.champion(seat).attack.target.expect("attacks one");
        side(g.unit(target).unwrap().pos)
    }

    /// Exact distance ties among enemies go the same way whatever the units' internal
    /// ids, and the mirror-image way for the other team: `Hold` (nearest enemy) and
    /// `Farm` (last hit: same timing, same HP).
    #[test]
    fn tied_targets_ignore_ids_and_mirror_across_teams() {
        // Gravel's first basic attack deals 64 to a dummy.
        let one_hit = 30.0;
        for (hp, order) in [
            (1000.0, StandingOrder::Hold),
            (one_hit, StandingOrder::Farm(Lane::Mid)),
        ] {
            let chosen = tied_target(Team::Blue, false, hp, order.clone());
            for (team, reversed) in [(Team::Blue, true), (Team::Red, false), (Team::Red, true)] {
                let got = tied_target(team, reversed, hp, order.clone());
                assert_eq!(got, chosen, "{order:?} {team:?} reversed {reversed}");
            }
        }
    }

    #[test]
    fn hold_and_attack_move_ignore_fogged_enemies() {
        let quill = Seat(3);
        let hidden_enemy = |g: &mut Game| {
            place(g, quill, OUTSIDE_BUSH);
            let d = spawn_dummy(g, Some(Team::Red), IN_BUSH, 1000.0);
            let me = g.champion(quill);
            assert!(me.in_range(g.unit(d).unwrap(), me.stats.attack_range));
            assert!(!crate::vision::is_visible(g, Team::Blue, d));
            d
        };
        let mut g = sandbox();
        let d = hidden_enemy(&mut g);
        run_secs(&mut g, 2.0);
        assert_eq!(g.unit(d).unwrap().hp, 1000.0, "Hold ignores it");
        let dest = OUTSIDE_BUSH + Vec2::new(0.0, -200.0);
        order(&mut g, quill, StandingOrder::AttackMove(dest));
        run_secs(&mut g, 2.0);
        assert_eq!(g.unit(d).unwrap().hp, 1000.0, "AttackMove walks past it");
        assert!(g.champion(quill).pos.distance(dest) < 1.0);
        // A ward in the bush shows it, and the same orders fight it.
        spawn_ward(
            &mut g,
            Seat(4),
            WardKind::Stealth,
            IN_BUSH + Vec2::new(50.0, 0.0),
        );
        run_secs(&mut g, 2.0);
        assert!(
            g.unit(d).unwrap().hp < 1000.0,
            "AttackMove fights it once seen"
        );
        let mut g = sandbox();
        let d = hidden_enemy(&mut g);
        spawn_ward(
            &mut g,
            Seat(4),
            WardKind::Stealth,
            IN_BUSH + Vec2::new(50.0, 0.0),
        );
        run_secs(&mut g, 2.0);
        assert!(g.unit(d).unwrap().hp < 1000.0, "Hold fights it once seen");
    }

    #[test]
    fn attack_move_engages_enemy_on_route() {
        let mut g = sandbox();
        let p = open_point(0);
        let (start, dest) = (p - Vec2::new(400.0, 0.0), p + Vec2::new(400.0, 0.0));
        place(&mut g, Seat(0), start);
        let d = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(0.0, 350.0), 150.0);
        order(&mut g, Seat(0), StandingOrder::AttackMove(dest));
        run_secs(&mut g, 1.0);
        assert!(
            g.champion(Seat(0)).pos.y > p.y,
            "turned off the route to fight"
        );
        run_until(&mut g, 10.0, |g| g.unit(d).is_none());
        run_until(&mut g, 5.0, |g| g.champion(Seat(0)).pos == dest);
        // AttackMove stays in force at its point.
        run_secs(&mut g, 1.0);
        assert_eq!(
            g.champion_state(Seat(0)).order,
            StandingOrder::AttackMove(dest)
        );
        assert_eq!(g.champion(Seat(0)).pos, dest);
    }

    #[test]
    fn attack_move_off_the_map_heads_for_the_nearest_walkable_point() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        let far = Vec2::new(1e12, -1e12);
        order(&mut g, Seat(0), StandingOrder::AttackMove(far));
        let goal = g.map.grid.nearest_walkable(far);
        let before = p.distance(goal);
        run_secs(&mut g, 1.0);
        let c = g.champion(Seat(0));
        assert!(g.map.grid.is_walkable(c.pos), "{:?}", c.pos);
        assert!(
            c.path.iter().all(|&w| g.map.grid.is_walkable(w)),
            "{:?}",
            c.path
        );
        assert!(c.pos.distance(goal) < before - 300.0);
    }

    #[test]
    fn attack_unit_casts_listed_abilities() {
        let mut g = sandbox();
        let p = open_point(0);
        let vesper = Seat(2);
        place(&mut g, vesper, p);
        place(&mut g, Seat(5), p + Vec2::new(400.0, 0.0));
        learn_all(&mut g, vesper);
        let enemy = g.champion_id(Seat(5));
        let mana = g.champion(vesper).mana;
        let cast = vec![Slot::Q, Slot::W];
        order(
            &mut g,
            vesper,
            StandingOrder::AttackUnit {
                target: enemy,
                cast,
            },
        );
        g.tick();
        let c = g.champion_state(vesper);
        assert!(
            c.ready_at[0] > g.tick && c.ready_at[1] > g.tick,
            "both cast at once"
        );
        assert_eq!(c.ready_at[2..], [0, 0], "unlisted abilities stay unused");
        // Both are queued in list order and paid for, the point abilities aimed at
        // where the enemy stands, and they resolve on the next tick.
        let abilities = &g.balance().champion(ChampionKind::Vesper).abilities;
        let cost = abilities[0].mana[0] + abilities[1].mana[0];
        assert_eq!(g.champion(vesper).mana, mana - cost);
        let (me, at) = (
            g.champion_id(vesper),
            CastTarget::Point(g.champion(Seat(5)).pos),
        );
        let queued = |g: &Game| -> Vec<_> {
            g.casts
                .iter()
                .map(|c| (c.caster, c.slot, c.target))
                .collect()
        };
        assert_eq!(queued(&g), [(me, Slot::Q, at), (me, Slot::W, at)]);
        g.tick();
        assert!(g.casts.is_empty());
        assert_eq!((g.projectiles.len(), g.zones.len()), (1, 1));
        // Thorn's Hamstring (range 300) waits until he has closed in, then goes on
        // the target itself.
        let mut g = sandbox();
        let thorn = Seat(1);
        place(&mut g, thorn, p);
        learn_all(&mut g, thorn);
        let d = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(450.0, 0.0), 5000.0);
        let cast = vec![Slot::E];
        order(&mut g, thorn, StandingOrder::AttackUnit { target: d, cast });
        g.tick();
        assert_eq!(g.champion_state(thorn).ready_at[2], 0);
        assert!(g.casts.is_empty());
        let start = g.tick;
        while g.champion_state(thorn).ready_at[2] == 0 {
            assert!(g.tick < start + secs(1.0), "Hamstring never cast");
            g.tick();
        }
        let me = g.champion_id(thorn);
        assert_eq!(queued(&g), [(me, Slot::E, CastTarget::Unit(d))]);
        assert!(g.champion(thorn).in_range(g.unit(d).unwrap(), 300.0));
    }

    /// `Follow` joins in only on an ally's target its team sees: with the ally's
    /// target in a bush beside the follower, the follower leaves it alone until a
    /// ward shows it.
    #[test]
    fn follow_ignores_an_ally_target_in_fog() {
        let (ally, me) = (Seat(3), Seat(0));
        let follower_attacks = |warded: bool| {
            let mut g = sandbox();
            place(&mut g, ally, OUTSIDE_BUSH - Vec2::new(0.0, 300.0));
            // In melee reach of the bush, and within `follow_max` of the ally.
            place(&mut g, me, OUTSIDE_BUSH + Vec2::new(0.0, 200.0));
            let d = spawn_dummy(&mut g, Some(Team::Red), OUTSIDE_BUSH, 100_000.0);
            order(&mut g, ally, attack(d));
            order(&mut g, me, StandingOrder::Follow(ally));
            g.tick();
            assert_eq!(g.champion(ally).attack.target, Some(d));
            g.unit_mut(d).unwrap().pos = IN_BUSH;
            if warded {
                spawn_ward(
                    &mut g,
                    Seat(4),
                    WardKind::Stealth,
                    IN_BUSH + Vec2::new(50.0, 0.0),
                );
            }
            vision::vision_phase(&mut g);
            assert_eq!(vision::is_visible(&g, Team::Blue, d), warded);
            let (m, t) = (g.champion(me), g.unit(d).unwrap());
            assert!(m.in_range(t, m.stats.attack_range));
            let mut attacked = false;
            for _ in 0..10 {
                g.tick();
                attacked |= g.champion(me).attack.target == Some(d);
            }
            attacked
        };
        assert!(!follower_attacks(false), "hidden");
        assert!(follower_attacks(true), "seen");
    }

    /// `Farm` last-hits only minions its team sees: an enemy minion in a bush that one
    /// hit kills is left alone, unless a ward shows it.
    #[test]
    fn farm_ignores_fogged_minions() {
        let gravel = Seat(0);
        // In the bush beside Blue's bot outer tower, as in
        // `farm_ignores_auras_of_hidden_champions`.
        let in_bush = Vec2::new(7450.0, 1300.0);
        let last_hit = |warded: bool| {
            let mut g = sandbox();
            place(&mut g, gravel, Vec2::new(7300.0, 800.0));
            let hp = 0.8 * basic_attack_damage(g.champion(gravel));
            let m = spawn_dummy(&mut g, Some(Team::Red), in_bush, hp);
            if warded {
                spawn_ward(
                    &mut g,
                    Seat(4),
                    WardKind::Stealth,
                    in_bush + Vec2::new(50.0, 0.0),
                );
            }
            assert_eq!(vision::is_visible(&g, Team::Blue, m), warded);
            order(&mut g, gravel, StandingOrder::Farm(Lane::Bot));
            run_secs(&mut g, 3.0);
            (
                g.unit(m).map(|u| u.hp),
                g.champion_state(gravel).log.minion_kills,
            )
        };
        let hp = 0.8 * basic_attack_damage(sandbox().champion(gravel));
        assert_eq!(last_hit(false), (Some(hp), 0), "hidden");
        assert_eq!(last_hit(true), (None, 1), "seen");
    }

    #[test]
    fn attack_order_ends_while_holder_is_disabled_once_target_unseen_1s() {
        let mut g = sandbox();
        place(&mut g, Seat(0), west_of_block());
        let ward = ward_east_of_block(&mut g);
        let d = spawn_dummy(&mut g, None, hidden(0.0), 1000.0);
        order(&mut g, Seat(0), attack(d));
        with_status(&mut g, Seat(0), StatusKind::Stun);
        g.tick();
        g.units.retain(|u| u.id != ward);
        crate::vision::vision_phase(&mut g);
        let lose = secs(g.balance().vision.lose_target_secs);
        g.advance(lose - 1);
        assert_eq!(g.champion_state(Seat(0)).order, attack(d));
        g.advance(1);
        assert!(g.champion(Seat(0)).is_stunned());
        assert_eq!(g.champion_state(Seat(0)).order, StandingOrder::Hold);
    }

    #[test]
    fn farm_last_hits_most_minions() {
        let mut g = waves_only();
        let quill = Seat(3);
        order(&mut g, quill, StandingOrder::Farm(Lane::Bot));
        let (mut died_near, mut last_hits) = (0, 0);
        for _ in 0..secs(180.0) {
            let red: Vec<(UnitId, Vec2)> = g
                .units
                .iter()
                .filter(|u| u.team == Some(Team::Red) && matches!(u.kind, UnitKind::Minion(_)))
                .map(|u| (u.id, u.pos))
                .collect();
            let at = g.champion(quill).pos;
            let kills = g.champion_state(quill).log.minion_kills;
            g.tick();
            let near = red
                .iter()
                .filter(|(id, pos)| g.unit(*id).is_none() && pos.distance(at) <= 1000.0)
                .count();
            died_near += near;
            last_hits += usize::from(g.champion_state(quill).log.minion_kills - kills).min(near);
        }
        assert!(died_near >= 10, "{died_near}");
        assert!(
            last_hits as f32 >= 0.7 * died_near as f32,
            "{last_hits} of {died_near}"
        );
    }

    /// A Titan-blessed Red champion hidden in a bush beside a Red minion that Blue's
    /// Farm can last-hit, or in Red's fountain: Blue's farming plays out alike. The
    /// blessing's aura really does cut the damage the minion takes, so the hidden
    /// champion goes home before Blue's hit lands; what may not differ is how Blue's
    /// controller plans the hit while it cannot see the champion.
    #[test]
    fn farm_ignores_auras_of_hidden_champions() {
        let (gravel, red) = (Seat(0), Seat(6));
        let blue_at = Vec2::new(7300.0, 800.0);
        let minion_at = Vec2::new(6900.0, 800.0);
        // In the bush beside Blue's bot outer tower.
        let in_bush = Vec2::new(7450.0, 1300.0);
        let world = |near: bool| {
            let mut g = sandbox();
            assert!(g.map.grid.bush_at(in_bush).is_some());
            place(&mut g, gravel, blue_at);
            if near {
                place(&mut g, red, in_bush);
            }
            hold_fire(&mut g, red);
            let blessing = StatusKind::TitanBlessing(StatMods::default());
            with_status(&mut g, red, blessing);
            // One basic attack kills the minion, unless the aura is on it.
            let hp = 0.8 * basic_attack_damage(g.champion(gravel));
            let m = spawn_dummy(&mut g, Some(Team::Red), minion_at, hp);
            order(&mut g, gravel, StandingOrder::Farm(Lane::Bot));
            assert!(vision::is_visible(&g, Team::Blue, m));
            assert!(!vision::is_visible(&g, Team::Blue, g.champion_id(red)));
            let aura = crate::jungle::objective_mods(&g, g.unit(m).unwrap(), None);
            assert_eq!(
                aura.damage_taken_pct < 0.0,
                near,
                "the aura reaches the minion"
            );
            (g, m)
        };
        let ((mut a, m), (mut b, _)) = (world(true), world(false));
        assert_team_sees_alike(&mut a, &mut b, Team::Blue, 5);
        let fountain = a.map.fountains[Team::Red.index()];
        place(&mut a, red, fountain);
        for g in [&a, &b] {
            assert_eq!(g.unit(m).unwrap().hp, g.unit(m).unwrap().stats.max_hp);
        }
        assert_team_sees_alike(&mut a, &mut b, Team::Blue, secs(5.0));
        for g in [&a, &b] {
            assert!(g.unit(m).is_none(), "last-hit");
            assert_eq!(g.champion_state(gravel).log.minion_kills, 1);
        }
    }

    /// A Balance whose projectiles never arrive is degenerate, but last-hit planning
    /// must not overflow on it (shots that never land are simply never expected).
    #[test]
    fn farm_survives_zero_projectile_speeds() {
        let mut b = crate::balance::Balance::default();
        b.champions[crate::champions::ChampionKind::Quill.index()].projectile_speed = 0.0;
        b.combat.minion_projectile_speed = 0.0;
        b.structures.tower_projectile_speed = 0.0;
        let mut g = Game::new(GameConfig {
            balance: Arc::new(b),
            ..GameConfig::default()
        });
        let quill = Seat(3);
        order(&mut g, quill, StandingOrder::Farm(Lane::Bot));
        let seen_red = |g: &Game| {
            g.observe(quill, 0)
                .units
                .iter()
                .any(|u| u.team == Some(Team::Red))
        };
        run_until(&mut g, 120.0, seen_red);
        run_secs(&mut g, 30.0);
    }

    #[test]
    fn farm_avoids_enemy_tower_without_minion_cover() {
        // Red's bot waves are taken away as they spawn, so Blue's waves walk into Red's
        // bot outer tower and die there, again and again; the tower is made too sturdy
        // for them to bring down.
        let mut b = crate::balance::Balance::default();
        b.structures.tower.max_hp = 1e6;
        let mut g = Game::new(GameConfig {
            spawn_jungle: false,
            spawn_objectives: false,
            balance: Arc::new(b),
            ..GameConfig::default()
        });
        let quill = Seat(3);
        let me = g.champion_id(quill);
        let tower = structure_id(
            &g,
            Team::Red,
            StructureKind::Tower {
                lane: Lane::Bot,
                tier: TowerTier::Outer,
            },
        )
        .unwrap();
        order(&mut g, quill, StandingOrder::Farm(Lane::Bot));
        let mut entered_range = false;
        for _ in 0..secs(180.0) {
            g.units.retain(|u| {
                !(u.team == Some(Team::Red)
                    && matches!(&u.kind, UnitKind::Minion(m) if m.lane == Lane::Bot))
            });
            g.tick();
            assert!(!tower_shot_at(&g, me), "tower shot at {}", g.tick);
            let t = g.unit(tower).unwrap();
            entered_range |= t.in_range(g.champion(quill), t.stats.attack_range);
        }
        assert!(
            entered_range,
            "farmed under the tower while minions tanked it"
        );
        assert!(g.unit(tower).unwrap().alive);
    }

    #[test]
    fn push_takes_outer_tower_unopposed() {
        let mut g = waves_only();
        order(&mut g, Seat(0), StandingOrder::Push(Lane::Top));
        let kind = StructureKind::Tower {
            lane: Lane::Top,
            tier: TowerTier::Outer,
        };
        let tower = structure_id(&g, Team::Red, kind).unwrap();
        // The brief asks for 6:00, but waves only reach the tower in force with each
        // siege minion, at about 3:00, 4:30, 6:00 and 7:30. It fell at 6:05 on balance
        // version 1; on version 3, with slower early levels, it falls at about 7:25.
        run_until(&mut g, 480.0, |g| !g.unit(tower).unwrap().alive);
        assert!(g.events.iter().any(|(_, e)| matches!(
            e,
            Event::StructureDestroyed { team: Team::Red, kind: k, .. } if *k == kind
        )));
        let died = |(_, e): &(_, Event)| {
            matches!(
                e,
                Event::ChampionKilled {
                    victim: Seat(0),
                    ..
                }
            )
        };
        assert!(!g.events.iter().any(died));
    }

    #[test]
    fn clear_camp_clears_and_holds() {
        let mut g = sandbox();
        let thorn = Seat(1);
        let camp = blue_camp(&g, CampKind::Boars);
        let monsters = spawn_camp(&mut g, camp);
        assert!(monsters.len() > 1);
        let pos = g.map.camps[camp.0 as usize].pos;
        let at = g.map.grid.nearest_walkable(pos + Vec2::new(-900.0, 0.0));
        place(&mut g, thorn, at);
        order(&mut g, thorn, StandingOrder::ClearCamp(camp));
        run_until(&mut g, 120.0, |g| {
            g.champion_state(thorn).order == StandingOrder::Hold
        });
        assert!(camp_monsters(&g, camp).is_empty());
        assert!(g.champion(thorn).alive);
        let kills = g.champion_state(thorn).log.monster_kills;
        assert_eq!(usize::from(kills), monsters.len());
        // An empty camp holds at once.
        order(&mut g, thorn, StandingOrder::ClearCamp(camp));
        g.tick();
        assert_eq!(g.champion_state(thorn).order, StandingOrder::Hold);
    }

    /// Whether `team` sees every spot where a monster of `camp` stands when it spawns.
    fn sees_camp(g: &Game, team: Team, camp: CampId) -> bool {
        sees_camp_spots(g, team, &g.map.camps[camp.0 as usize])
    }

    #[test]
    fn every_camp_is_seen_whole_from_its_centre() {
        let mut g = sandbox();
        for camp in g.map.camps.clone() {
            let team = camp.side;
            let seat = Seat::of(team, Role::Jungle);
            place(&mut g, seat, camp.pos);
            assert!(sees_camp(&g, team, camp.id), "{:?}", camp.kind);
            let home = g.map.fountains[team.index()];
            place(&mut g, seat, home);
        }
    }

    #[test]
    fn clear_camp_ends_only_once_the_camp_is_seen_empty() {
        // The camp never spawned (sandbox), and at first Blue cannot see it, so it may
        // as well be alive: the order walks there until the camp is seen empty.
        let mut g = sandbox();
        let thorn = Seat(1);
        let camp = blue_camp(&g, CampKind::Boars);
        let pos = g.map.camps[camp.0 as usize].pos;
        let start = g.map.grid.nearest_walkable(pos + Vec2::new(-2500.0, 0.0));
        place(&mut g, thorn, start);
        assert!(!sees_camp(&g, Team::Blue, camp));
        order(&mut g, thorn, StandingOrder::ClearCamp(camp));
        let limit = g.tick + secs(30.0);
        while !sees_camp(&g, Team::Blue, camp) {
            assert!(g.tick < limit, "never came into sight of the camp");
            assert_eq!(
                g.champion_state(thorn).order,
                StandingOrder::ClearCamp(camp)
            );
            g.tick();
        }
        let gap = g.champion(thorn).pos.distance(pos);
        assert!(gap < start.distance(pos) - 500.0, "it walked to the camp");
        g.tick();
        assert_eq!(g.champion_state(thorn).order, StandingOrder::Hold);
        assert!(
            gap > 500.0,
            "it ends on seeing the camp, not on reaching it"
        );
    }

    #[test]
    fn clear_camp_does_not_end_on_flashing_into_sight_of_a_live_camp() {
        // Where the walk to the camp first brings it into sight, and a point a Flash
        // short of there.
        let mut g = sandbox();
        let thorn = Seat(1);
        let camp = blue_camp(&g, CampKind::Boars);
        let pos = g.map.camps[camp.0 as usize].pos;
        let start = g.map.grid.nearest_walkable(pos + Vec2::new(-2500.0, 0.0));
        place(&mut g, thorn, start);
        order(&mut g, thorn, StandingOrder::ClearCamp(camp));
        let mut walked = vec![g.champion(thorn).pos];
        while !sees_camp(&g, Team::Blue, camp) {
            g.tick();
            walked.push(g.champion(thorn).pos);
        }
        let to = *walked.last().unwrap();
        let from = *walked.iter().rfind(|p| p.distance(to) >= 300.0).unwrap();
        // The camp is up: the Flash shows it only at the vision phase that follows.
        let mut g = sandbox();
        let monsters = spawn_camp(&mut g, camp);
        place(&mut g, thorn, from);
        assert!(!sees_camp(&g, Team::Blue, camp));
        order(&mut g, thorn, StandingOrder::ClearCamp(camp));
        g.issue(thorn, Command::Act(Action::Flash(to))).unwrap();
        g.tick();
        assert!(g.champion(thorn).pos.distance(to) < 50.0, "flashed");
        assert!(monsters.iter().all(|&m| g.unit(m).unwrap().visible_to[0]));
        assert_eq!(
            g.champion_state(thorn).order,
            StandingOrder::ClearCamp(camp)
        );
    }

    #[test]
    fn take_objective_smites_at_threshold() {
        let mut g = sandbox();
        let ember = spawn_objective(&mut g, Objective::Ember);
        let pit = g.map.pit(Objective::Ember);
        let thorn = Seat(1);
        let team = [thorn, Seat(0), Seat(3)];
        for (k, seat) in team.into_iter().enumerate() {
            reach_level(&mut g, seat, 9);
            let at = pit + Vec2::new(-400.0 - 60.0 * k as f32, 0.0);
            let at = g.map.grid.nearest_walkable(at);
            place(&mut g, seat, at);
            order(&mut g, seat, StandingOrder::TakeObjective(Objective::Ember));
        }
        let smite = smite_damage(&g.balance().summoners, 9);
        let mut smite_at_hp = None;
        while g.unit(ember).is_some_and(|u| u.alive) {
            assert!(g.tick < secs(120.0), "Ember still up");
            let hp = g.unit(ember).unwrap().hp;
            g.tick();
            if smite_at_hp.is_none() && g.champion_state(thorn).spell_ready_at > 0 {
                smite_at_hp = Some(hp);
            }
        }
        let hp = smite_at_hp.expect("Thorn smote");
        assert!(hp <= smite, "smote at {hp} HP, Smite deals {smite}");
        let killed = g.events.iter().find_map(|(_, e)| match e {
            Event::ObjectiveKilled { by, .. } => Some(*by),
            _ => None,
        });
        assert_eq!(killed, Some(Some(thorn)));
        g.tick();
        for seat in team {
            assert_eq!(g.champion_state(seat).order, StandingOrder::Hold);
        }
    }

    #[test]
    fn follow_stays_near_ally() {
        let mut g = sandbox();
        let (ally, me) = (Seat(3), Seat(0));
        place(&mut g, me, lane(0.0));
        place(&mut g, ally, lane(300.0));
        order(&mut g, ally, StandingOrder::MoveTo(lane(1250.0)));
        order(&mut g, me, StandingOrder::Follow(ally));
        let b = g.balance().controller.clone();
        let edge = |g: &Game| {
            let (a, m) = (g.champion(ally), g.champion(me));
            a.pos.distance(m.pos) - a.radius - m.radius
        };
        for _ in 0..secs(6.0) {
            g.tick();
            assert!(edge(&g) <= b.follow_max + 20.0, "{}", edge(&g));
        }
        assert_eq!(g.champion(ally).pos, lane(1250.0));
        let d = edge(&g);
        assert!(d >= b.follow_min - 20.0 && d <= b.follow_max, "{d}");
        // It joins in on what the ally attacks.
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, ally, p);
        place(&mut g, me, p - Vec2::new(350.0, 0.0));
        let target = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(0.0, 300.0), 5000.0);
        order(&mut g, me, StandingOrder::Follow(ally));
        order(&mut g, ally, attack(target));
        run_secs(&mut g, 2.0);
        assert_eq!(g.champion(me).attack.target, Some(target));
    }

    #[test]
    fn follow_reacts_one_tick_later_whatever_the_seat_order() {
        for (leader, follower) in [(Seat(0), Seat(1)), (Seat(1), Seat(0))] {
            let mut g = sandbox();
            let p = open_point(0);
            place(&mut g, leader, p);
            place(&mut g, follower, p + Vec2::new(0.0, 100.0));
            // Neutral, so `Hold` leaves it alone; in melee range of both.
            let d = spawn_dummy(&mut g, None, p + Vec2::new(100.0, 50.0), 1000.0);
            order(&mut g, follower, StandingOrder::Follow(leader));
            order(&mut g, leader, attack(d));
            g.tick();
            assert_eq!(g.champion(leader).attack.target, Some(d));
            assert_eq!(g.champion(follower).attack.target, None, "{leader:?} leads");
            g.tick();
            assert_eq!(
                g.champion(follower).attack.target,
                Some(d),
                "{leader:?} leads"
            );
        }
    }

    #[test]
    fn retreat_reaches_fountain() {
        let mut g = sandbox();
        let s = Seat(0);
        // In Blue's west jungle, where Blue's nearest tower is the top inner tower.
        place(&mut g, s, west_of_block());
        let kind = StructureKind::Tower {
            lane: Lane::Top,
            tier: TowerTier::Inner,
        };
        let tower = g
            .unit(structure_id(&g, Team::Blue, kind).unwrap())
            .unwrap()
            .pos;
        order(&mut g, s, StandingOrder::Retreat);
        let fountain = g.map.fountains[0];
        let mut closest = f32::INFINITY;
        while g.champion(s).pos.distance(fountain) > g.map.fountain_radius {
            assert!(g.tick < secs(60.0), "timed out");
            g.tick();
            closest = closest.min(g.champion(s).pos.distance(tower));
        }
        assert!(closest < 100.0, "went by the tower first: {closest}");
        // Retreat stays in force; the champion stays in the fountain.
        run_secs(&mut g, 5.0);
        assert_eq!(g.champion_state(s).order, StandingOrder::Retreat);
        assert!(g.champion(s).pos.distance(fountain) <= g.map.fountain_radius);
    }

    /// Just behind Blue's mid outer tower, toward the base, the nearest tower lies
    /// ahead: Retreat heads for the inner tower instead, never back to the outer one.
    #[test]
    fn retreat_passes_over_a_tower_ahead() {
        let mut g = sandbox();
        let s = Seat(0);
        let mid = |tier| {
            let kind = StructureKind::Tower {
                lane: Lane::Mid,
                tier,
            };
            g.unit(structure_id(&g, Team::Blue, kind).unwrap())
                .unwrap()
                .pos
        };
        let (outer, inner) = (mid(TowerTier::Outer), mid(TowerTier::Inner));
        let start = outer.move_towards(inner, 300.0);
        assert!(g.map.grid.is_walkable(start));
        place(&mut g, s, start);
        order(&mut g, s, StandingOrder::Retreat);
        let (mut to_outer, mut to_inner) = (f32::INFINITY, f32::INFINITY);
        for _ in 0..secs(4.0) {
            g.tick();
            let p = g.champion(s).pos;
            to_outer = to_outer.min(p.distance(outer));
            to_inner = to_inner.min(p.distance(inner));
        }
        assert!(to_outer >= start.distance(outer), "turned back: {to_outer}");
        assert!(to_inner < 100.0, "went by the inner tower: {to_inner}");
    }

    #[test]
    fn recall_completes_in_8s() {
        let mut g = sandbox();
        let s = Seat(0);
        let p = open_point(0);
        place(&mut g, s, p);
        g.issue(s, Command::Act(Action::Recall)).unwrap();
        // A second recall changes nothing.
        g.advance(5);
        g.issue(s, Command::Act(Action::Recall)).unwrap();
        g.advance(secs(8.0) - 6);
        assert_eq!(g.champion(s).pos, p);
        g.advance(1);
        let c = g.champion(s);
        assert_eq!(c.pos, crate::game::spawn_point(&g.map, s));
        assert_eq!(g.champion_state(s).recall_done_at, None);
        assert_eq!(g.champion_state(s).order, StandingOrder::Hold);
    }

    #[test]
    fn recall_halved_by_titan_blessing() {
        let mut g = sandbox();
        let s = Seat(0);
        let p = open_point(0);
        place(&mut g, s, p);
        with_status(&mut g, s, StatusKind::TitanBlessing(StatMods::default()));
        g.issue(s, Command::Act(Action::Recall)).unwrap();
        g.advance(secs(4.0) - 1);
        assert_eq!(g.champion(s).pos, p);
        g.advance(1);
        assert_eq!(g.champion(s).pos, crate::game::spawn_point(&g.map, s));
    }

    #[test]
    fn recall_cancelled_by_damage() {
        let mut g = sandbox();
        let s = Seat(0);
        let p = open_point(0);
        place(&mut g, s, p);
        g.issue(s, Command::Act(Action::Recall)).unwrap();
        run_secs(&mut g, 4.0);
        let (me, enemy) = (g.champion_id(s), g.champion_id(Seat(5)));
        g.apply_damage(me, 10.0, DamageType::Physical, Some(enemy));
        assert_eq!(g.champion_state(s).recall_done_at, None);
        run_secs(&mut g, 6.0);
        assert_eq!(g.champion(s).pos, p);
    }

    #[test]
    fn recall_cancelled_by_new_order_or_cast_but_not_hold() {
        let p = open_point(0);
        let recalling = |g: &Game| g.champion_state(Seat(0)).recall_done_at.is_some();
        // Gravel recalling on open ground beside an enemy, all abilities learned.
        let start = || {
            let mut g = sandbox();
            place(&mut g, Seat(0), p);
            learn_all(&mut g, Seat(0));
            let d = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(150.0, 0.0), 1000.0);
            g.issue(Seat(0), Command::Act(Action::Recall)).unwrap();
            g.tick();
            (g, d)
        };
        // It holds still and does not fight while channelling; Hold changes nothing.
        let (mut g, d) = start();
        order(&mut g, Seat(0), StandingOrder::Hold);
        run_secs(&mut g, 2.0);
        assert!(recalling(&g));
        assert_eq!(g.unit(d).unwrap().hp, 1000.0);
        assert_eq!(g.champion(Seat(0)).pos, p);
        order(
            &mut g,
            Seat(0),
            StandingOrder::MoveTo(p + Vec2::new(0.0, 300.0)),
        );
        assert!(!recalling(&g), "moving cancels it");
        let (mut g, d) = start();
        order(&mut g, Seat(0), attack(d));
        assert!(!recalling(&g), "attacking cancels it");
        // A cast or summoner spell ends it as it resolves.
        let (mut g, _) = start();
        issue_cast(&mut g, Seat(0), Slot::W, CastTarget::None).unwrap();
        g.tick();
        assert!(!recalling(&g), "casting cancels it");
        let (mut g, _) = start();
        g.issue(
            Seat(0),
            Command::Act(Action::Flash(p + Vec2::new(0.0, 300.0))),
        )
        .unwrap();
        g.tick();
        assert!(!recalling(&g), "Flash cancels it");
        // A recall cannot start while stunned.
        let mut g = sandbox();
        place(&mut g, Seat(0), p);
        with_status(&mut g, Seat(0), StatusKind::Stun);
        let got = g.issue(Seat(0), Command::Act(Action::Recall));
        assert_eq!(got, Err(crate::orders::Reject::Disabled));
    }

    /// Wall-clock benchmark, kept out of CI. Run locally with `cargo test --release -p moba-core -- --ignored bench_ --test-threads 1 --nocapture`.
    #[test]
    #[ignore]
    fn bench_tick_with_every_champion_farming() {
        // Every champion farms a lane (junglers mid, supports bot) through 3:30, when
        // waves have met in every lane; then the same state ticks on, farming or holding.
        let farm = |seat: Seat| match seat.role() {
            Role::Top => StandingOrder::Farm(Lane::Top),
            Role::Jungle | Role::Mid => StandingOrder::Farm(Lane::Mid),
            Role::Bot | Role::Support => StandingOrder::Farm(Lane::Bot),
        };
        let mut g = Game::new(GameConfig::default());
        for seat in Seat::ALL {
            order(&mut g, seat, farm(seat));
        }
        let warmup = secs(210.0);
        let start = std::time::Instant::now();
        g.advance(warmup);
        let warmup_us = start.elapsed().as_secs_f64() * 1e6 / f64::from(warmup);
        println!("first 3:30 with every champion farming: {warmup_us:.1} us per tick");
        let ticks = 400;
        let mut holding = g.clone();
        for seat in Seat::ALL {
            order(&mut holding, seat, StandingOrder::Hold);
        }
        for (what, g) in [("farming", &mut g), ("holding", &mut holding)] {
            let start = std::time::Instant::now();
            g.advance(ticks);
            let us = start.elapsed().as_secs_f64() * 1e6 / f64::from(ticks);
            println!("whole tick from 3:30, every champion {what}: {us:.1} us");
        }
    }
}
