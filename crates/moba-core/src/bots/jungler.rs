//! The jungler (spec section 9): clears its camps on a route, calls the team to the
//! epic objectives and takes them with allies near, and ganks a lane when an enemy is
//! low or overextended (see `gankable`, which the shared fight logic consults). Once
//! the team groups (see `Ctx::grouped`) it pushes mid lane with the others instead of
//! clearing camps.

use super::{CALL_SECS, Ctx, FIGHT_RADIUS, LOW_MANA, Plan, ScriptedBot};
use crate::abilities::{AbilityEffect, Targeting, smite_damage};
use crate::map::{CampId, CampKind, Objective};
use crate::observe::{EnemyChampionView, UnitView, UnitViewKind};
use crate::orders::{Action, CastTarget, PingKind, StandingOrder};
use crate::ties;
use crate::types::{Lane, Slot, Team};
use crate::unit::MonsterKind;

/// Goes after enemy champions this close (centre to centre) when `gankable`.
pub(super) const GANK_RADIUS: f32 = 3000.0;
/// Gankable: below this HP fraction, or overextended (this much closer to our fountain
/// than to theirs), with an ally near, while the jungler is above `GANK_MIN_HP`.
const GANK_HP: f32 = 0.4;
const OVEREXTENDED: f32 = 1000.0;
const GANK_MIN_HP: f32 = 0.6;
/// Monsters this close to a camp's spot belong to it.
const CAMP_RADIUS: f32 = 700.0;
/// Waits on Hold this close to a camp that is not up yet.
const WAIT_RADIUS: f32 = 150.0;
/// Q and E keep this much mana in reserve for fights; W keeps `LOW_MANA`.
const CLEAR_MANA_RESERVE: f32 = 100.0;
/// Smites monsters with at least this much max HP when lethal, keeping Smite for the
/// epic objectives while one is up or spawns within `SMITE_RESERVE_SECS`.
const SMITE_MIN_HP: f32 = 500.0;
const SMITE_RESERVE_SECS: f32 = 60.0;
/// Calls an objective (Ember, Titan) at these levels and above `CALL_HP`, after a
/// delay drawn up to `CALL_DELAY_SECS`, and not again until `CALL_COOLDOWN_SECS`
/// after the call lapses. A team ahead on the public score calls Titan at any level
/// (see `ahead`).
const CALL_LEVEL: [u8; 2] = [5, 11];
const CALL_HP: f32 = 0.7;
pub(super) const CALL_DELAY_SECS: f32 = 15.0;
const CALL_COOLDOWN_SECS: f32 = 60.0;

/// What the jungler remembers of its camps and calls.
#[derive(Clone, Debug, Default)]
pub(super) struct Memory {
    /// Per camp, by `CampId`: the game second it is believed to be up from.
    ready_at: Vec<f32>,
    /// The camp it is heading for or clearing.
    target: Option<CampId>,
    /// The order it left its champion with at the previous decision, while alive.
    pub(super) prev_order: Option<StandingOrder>,
    /// The objective it is about to call, and when it will ping it.
    call_at: Option<(Objective, f32)>,
    /// The earliest it calls again.
    next_call_at: f32,
}

/// Updates what the jungler believes of its camps: one whose `ClearCamp` the
/// controller ended was seen empty, and one with monsters in sight is up.
pub(super) fn remember(bot: &mut ScriptedBot, cx: &Ctx) {
    let mem = &mut bot.jungle;
    if mem.ready_at.is_empty() {
        mem.ready_at = vec![cx.b.jungle.camp_first_spawn_secs; cx.map.camps.len()];
    }
    if let Some(StandingOrder::ClearCamp(camp)) = mem.prev_order
        && cx.obs.me.order == StandingOrder::Hold
    {
        let j = &cx.b.jungle;
        let respawn = match cx.map.camps[usize::from(camp.0)].kind {
            CampKind::Haste | CampKind::Fury => j.buff_camp_respawn_secs,
            _ => j.small_camp_respawn_secs,
        };
        mem.ready_at[usize::from(camp.0)] = cx.now + respawn;
        if mem.target == Some(camp) {
            mem.target = None;
        }
    }
    for (i, spec) in cx.map.camps.iter().enumerate() {
        let kind = UnitViewKind::Monster(MonsterKind::for_camp(spec.kind));
        let seen = |u: &UnitView| u.kind == kind && u.pos.distance(spec.pos) <= CAMP_RADIUS;
        if cx.obs.units.iter().any(seen) {
            mem.ready_at[i] = mem.ready_at[i].min(cx.now);
        }
    }
    if cx.in_fountain() {
        mem.target = None;
    }
}

/// Calls an objective when ready for it, then pushes mid lane with the grouped team,
/// or clears camps: the targeted camp once it is up, otherwise waiting at it.
pub(super) fn routine(bot: &mut ScriptedBot, cx: &Ctx, plan: &mut Plan) {
    call_objective(bot, cx, plan);
    if cx.grouped() {
        plan.order = Some(StandingOrder::Push(Lane::Mid));
        return;
    }
    let camp = target(bot, cx);
    let i = usize::from(camp.0);
    if bot.jungle.ready_at[i] <= cx.now {
        let clear = StandingOrder::ClearCamp(camp);
        if cx.obs.me.order == clear {
            clear_casts(bot, cx, camp, plan);
        }
        plan.order = Some(clear);
    } else {
        let at = cx.map.camps[i].pos;
        let waiting = cx.obs.me.pos.distance(at) <= WAIT_RADIUS;
        plan.order = Some(if waiting {
            StandingOrder::Hold
        } else {
            StandingOrder::MoveTo(at)
        });
    }
}

/// The camp to head for: kept until cleared. The first is a buff camp, Haste or Fury
/// by the bot's roam choice; after that, the camp of its jungle soonest both reached
/// and up.
fn target(bot: &mut ScriptedBot, cx: &Ctx) -> CampId {
    if let Some(camp) = bot.jungle.target {
        return camp;
    }
    let me = &cx.obs.me;
    let ready_at = &bot.jungle.ready_at;
    let own = || cx.map.camps.iter().filter(|c| c.side == cx.team);
    let pick = if cx.now < cx.b.jungle.camp_first_spawn_secs {
        let start = if bot.rng.next_f32() < 0.5 {
            CampKind::Haste
        } else {
            CampKind::Fury
        };
        own().find(|c| c.kind == start)
    } else {
        let speed = me.stats.move_speed.max(1.0);
        let eta = |c: &crate::map::CampSpec| {
            let walk = c.pos.distance(me.pos) / speed;
            walk.max(ready_at[usize::from(c.id.0)] - cx.now)
        };
        own().min_by(|a, b| eta(a).total_cmp(&eta(b)))
    };
    let camp = pick.map_or(CampId(0), |c| c.id);
    bot.jungle.target = Some(camp);
    camp
}

/// Abilities and Smite on the camp being cleared: each area self-cast with a monster
/// inside it, each enemy-targeted ability on the nearest monster in range (one that
/// moves the champion only when free to; exact ties go as the team sees the map, see
/// `ties::side_point_key`), and Smite to finish a big monster.
fn clear_casts(bot: &mut ScriptedBot, cx: &Ctx, camp: CampId, plan: &mut Plan) {
    if !bot.settled(cx) {
        return;
    }
    let me = &cx.obs.me;
    let spec = &cx.map.camps[usize::from(camp.0)];
    let monster = MonsterKind::for_camp(spec.kind);
    let radius = cx.b.combat.monster_radius(monster);
    let mut monsters: Vec<&UnitView> = cx
        .obs
        .units
        .iter()
        .filter(|u| {
            u.kind == UnitViewKind::Monster(monster) && u.pos.distance(spec.pos) <= CAMP_RADIUS
        })
        .collect();
    monsters.sort_by(|a, b| {
        let tie =
            || ties::side_point_key(cx.team, a.pos).cmp(&ties::side_point_key(cx.team, b.pos));
        (a.pos.distance(me.pos))
            .total_cmp(&b.pos.distance(me.pos))
            .then_with(tie)
    });
    let Some(nearest) = monsters.first() else {
        return;
    };
    let low_mana = LOW_MANA * me.stats.max_mana;
    let mut mana = me.mana;
    let mut moved = false;
    let abilities = &cx.b.champion(me.champion).abilities;
    for slot in [Slot::W, Slot::E, Slot::Q] {
        let def = &abilities[slot.index()];
        let target = match (def.targeting, &def.effect) {
            (Targeting::SelfCast, AbilityEffect::Bramble(p)) => monsters
                .iter()
                .any(|m| cx.reaches(m.pos, radius, p.radius))
                .then_some(CastTarget::None),
            (Targeting::EnemyUnit, _) => cx
                .reaches(nearest.pos, radius, def.range)
                .then_some(CastTarget::Unit(nearest.id)),
            _ => None,
        };
        let moves = def.effect.moves_caster();
        let reserve = if slot == Slot::W {
            low_mana
        } else {
            CLEAR_MANA_RESERVE
        };
        let affordable = cx.cost(slot).is_some_and(|c| mana - c >= reserve);
        if let Some(target) = target
            && affordable
            && !(moves && (moved || cx.rooted()))
        {
            mana -= cx.cost(slot).unwrap_or(0.0);
            moved |= moves;
            plan.acts.push(Action::Cast { slot, target });
        }
    }
    if moved {
        bot.moved(cx);
    }
    let reserved = cx
        .obs
        .objectives
        .iter()
        .any(|v| v.alive || v.respawn_secs.is_some_and(|s| s <= SMITE_RESERVE_SECS));
    let s = &cx.b.summoners;
    let lethal = smite_damage(s, me.level);
    let smite = monsters.iter().find(|m| {
        m.max_hp >= SMITE_MIN_HP && m.hp <= lethal && cx.reaches(m.pos, radius, s.smite_range)
    });
    if let Some(m) = smite
        && !reserved
        && me.spell_cd_secs <= 0.0
        && !cx.stunned()
    {
        plan.acts.push(Action::Smite(m.id));
    }
}

/// Pings an epic objective that is up once the jungler is ready for it, after a short
/// drawn delay, calling the team there (see `ScriptedBot::objective_order`). A call
/// whose objective dies before the ping is dropped.
fn call_objective(bot: &mut ScriptedBot, cx: &Ctx, plan: &mut Plan) {
    let ScriptedBot {
        jungle, rng, call, ..
    } = bot;
    if jungle.call_at.is_some_and(|(o, _)| !cx.objective_alive(o)) {
        jungle.call_at = None;
    }
    if call.is_some() || cx.now < jungle.next_call_at || cx.hp_frac() < CALL_HP {
        return;
    }
    let level = cx.obs.me.level;
    let Some(o) = [Objective::Ember, Objective::Titan].into_iter().find(|&o| {
        let ready = level >= CALL_LEVEL[o as usize] || (o == Objective::Titan && ahead(cx));
        cx.objective_alive(o) && ready
    }) else {
        return;
    };
    let (o, at) = *jungle
        .call_at
        .get_or_insert_with(|| (o, cx.now + CALL_DELAY_SECS * rng.next_f32()));
    if cx.now >= at {
        plan.acts.push(Action::Ping {
            pos: cx.map.pit(o),
            kind: PingKind::Objective,
        });
        jungle.call_at = None;
        jungle.next_call_at = cx.now + CALL_SECS + CALL_COOLDOWN_SECS;
    }
}

/// Whether the team leads the enemy on the public score, kills plus structures
/// destroyed. A team ahead forces Titan as soon as it is up, so the lead turns into the
/// blessing that breaks bases; a team behind waits for its jungler's level.
fn ahead(cx: &Ctx) -> bool {
    let score = |t: Team| {
        let s = cx.obs.score.teams[t.index()];
        s.kills + s.structures_destroyed
    };
    score(cx.team) > score(cx.team.other())
}

/// Whether the jungler may go after `e` from afar: low or overextended, with an ally
/// near it to fight alongside, while the jungler is healthy.
pub(super) fn gankable(cx: &Ctx, e: &EnemyChampionView) -> bool {
    let theirs = cx.map.fountains[cx.team.other().index()];
    let overextended = e.pos.distance(cx.fountain()) + OVEREXTENDED < e.pos.distance(theirs);
    let low = e.hp < GANK_HP * e.max_hp;
    let backed = cx
        .living_allies()
        .any(|a| a.pos.distance(e.pos) <= FIGHT_RADIUS);
    cx.hp_frac() >= GANK_MIN_HP && (low || overextended) && backed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::economy::{grant_xp, xp_to_next};
    use crate::types::{Role, Seat};
    use std::sync::Arc;

    /// A level 5 jungler draws the delay of its Ember call; Ember dies before the
    /// ping, and the call is dropped.
    #[test]
    fn a_call_for_an_objective_that_dies_is_dropped() {
        let mut g = crate::testkit::sandbox();
        let seat = Seat::of(Team::Blue, Role::Jungle);
        let b = g.balance().economy.clone();
        let xp = (1..CALL_LEVEL[0]).map(|l| xp_to_next(&b, l)).sum();
        grant_xp(&mut g, seat, xp);
        let ember = crate::jungle::spawn_objective(&mut g, Objective::Ember);
        let balance = Arc::clone(&g.config.balance);
        let mut bot = ScriptedBot::with_balance(seat, g.config.seed, balance);
        let mut decide = |g: &mut crate::game::Game| {
            let (obs, map) = (g.observe(seat, 0), Arc::clone(&g.map));
            for cmd in bot.decide(&obs, &map) {
                let _ = g.issue_observed(seat, cmd);
            }
            bot.jungle.call_at
        };
        assert!(decide(&mut g).is_some(), "waits on its drawn delay");
        g.apply_damage(ember, 1e6, crate::stats::DamageType::True, None);
        g.tick();
        assert_eq!(decide(&mut g), None);
    }
}
