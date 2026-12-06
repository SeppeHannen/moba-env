//! The support (spec section 9): follows its bot laner, wards the river bushes, and
//! heals and shields its allies. Once the team groups (see `Ctx::grouped`) its bot
//! laner is in mid lane, and it pushes mid instead of farming bot while the laner is
//! away.

use super::{Ctx, ENGAGE_RADIUS, HEAL_HP, Plan, RANGE_MARGIN, SAFE_RADIUS, ScriptedBot};
use crate::map::MAP_SIZE;
use crate::math::Vec2;
use crate::observe::AllyView;
use crate::orders::{Action, CastTarget, StandingOrder};
use crate::types::{Lane, Role, Seat, Slot, UnitId};

/// Bushes this close to the river's centre line are the support's to ward.
const RIVER_BAND: f32 = 1500.0;
/// Walks over to ward one of its bushes this close and in straight sight, above
/// `WARD_TRIP_HP` and with no enemy champion near.
const WARD_TRIP_RADIUS: f32 = 1600.0;
const WARD_TRIP_HP: f32 = 0.5;
/// Leaves the choice of fights to the bot laner while it is this close.
const CARRY_LEASH: f32 = 1500.0;
/// Mends the most hurt champion in range below this HP fraction, shields an ally in a
/// fight below `BULWARK_HP`, and raises Sanctuary over its fighting bot laner below
/// `SANCTUARY_HP`.
const MEND_HP: f32 = 0.65;
const BULWARK_HP: f32 = 0.8;
const SANCTUARY_HP: f32 = 0.5;
/// Binds the nearest enemy champion in range that is this close to the support or an
/// ally.
const BIND_REACH: f32 = 700.0;

/// Whether `p` lies in the river band along the anti-diagonal.
pub(super) fn by_river(p: Vec2) -> bool {
    (p.x + p.y - MAP_SIZE).abs() / std::f32::consts::SQRT_2 <= RIVER_BAND
}

/// The bot laner, while it is alive and out of the fountain.
fn carry<'c>(cx: &'c Ctx<'_>) -> Option<&'c AllyView> {
    let seat = Seat::of(cx.team, Role::Bot);
    cx.living_allies()
        .find(|a| a.seat == seat && !cx.in_fountain_at(a.pos))
}

/// The bot laner, while it is alive, out of the fountain, and near.
pub(super) fn carry_near<'c>(cx: &'c Ctx<'_>) -> Option<&'c AllyView> {
    carry(cx).filter(|a| a.pos.distance(cx.obs.me.pos) <= CARRY_LEASH)
}

/// Wards a river bush in reach, or walks to one close by; otherwise follows the bot
/// laner, or while it is dead or home farms bot lane, or pushes mid lane once the team
/// groups.
pub(super) fn routine(bot: &mut ScriptedBot, cx: &Ctx, plan: &mut Plan) {
    if let Some(ward) = bot.ward_in_reach(cx) {
        plan.acts.push(ward);
    } else if let Some(spot) = ward_trip(bot, cx) {
        plan.order = Some(StandingOrder::MoveTo(spot));
        return;
    }
    plan.order = Some(match carry(cx) {
        Some(a) => StandingOrder::Follow(a.seat),
        None if cx.grouped() => StandingOrder::Push(Lane::Mid),
        None => StandingOrder::Farm(Lane::Bot),
    });
}

/// The nearest unwarded river bush close by, when the support is free to walk there.
/// Only a bush in straight sight counts: the walk there then only brings it closer,
/// while one behind a wall can lie out of range a few steps along the way round,
/// which would turn the support back toward its bot laner every other decision.
fn ward_trip(bot: &ScriptedBot, cx: &Ctx) -> Option<Vec2> {
    let me = &cx.obs.me;
    if me.ward_charges == 0 || cx.hp_frac() < WARD_TRIP_HP || cx.enemy_within(me.pos, SAFE_RADIUS) {
        return None;
    }
    let spots = bot.ward_spots.as_deref()?;
    let (_, spot) = spots
        .iter()
        .filter(|&&(bush, p)| p.distance(me.pos) <= WARD_TRIP_RADIUS && !cx.warded(bush))
        .filter(|&&(_, p)| cx.map.grid.line_of_sight(me.pos, p))
        .min_by(|a, b| {
            (a.1.distance(me.pos))
                .total_cmp(&b.1.distance(me.pos))
                .then(a.0.cmp(&b.0))
        })?;
    Some(*spot)
}

/// Mend on the most hurt champion in range, Bulwark on an ally in a fight, Bind on an
/// enemy champion near the team, Sanctuary over the fighting bot laner, and Heal for
/// an ally about to die; each when ready and affordable.
pub(super) fn spells(bot: &ScriptedBot, cx: &Ctx, plan: &mut Plan) {
    if !bot.settled(cx) {
        return;
    }
    let me = &cx.obs.me;
    let radius = cx.b.combat.champion_radius;
    let mut mana = me.mana;
    let mut afford = |slot: Slot| match cx.cost(slot) {
        Some(cost) if cost <= mana => {
            mana -= cost;
            true
        }
        _ => false,
    };
    // The team's champions this support can see to: itself first.
    let team: Vec<(UnitId, f32, Vec2)> = std::iter::once((me.id, cx.hp_frac(), me.pos))
        .chain(
            cx.living_allies()
                .map(|a| (a.id, a.hp / a.max_hp.max(1.0), a.pos)),
        )
        .collect();
    let most_hurt = |slot: Slot, below: f32, allies: &[(UnitId, f32, Vec2)]| {
        allies
            .iter()
            .filter(|t| t.1 < below && cx.reaches(t.2, radius, cx.range(slot)))
            .filter(|t| slot != Slot::E || cx.enemy_within(t.2, ENGAGE_RADIUS))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|t| t.0)
    };
    if let Some(id) = most_hurt(Slot::W, MEND_HP, &team)
        && afford(Slot::W)
    {
        let target = CastTarget::Unit(id);
        plan.acts.push(Action::Cast {
            slot: Slot::W,
            target,
        });
    }
    if let Some(id) = most_hurt(Slot::E, BULWARK_HP, &team[1..])
        && afford(Slot::E)
    {
        let target = CastTarget::Unit(id);
        plan.acts.push(Action::Cast {
            slot: Slot::E,
            target,
        });
    }
    let bind = cx
        .enemies()
        .filter(|e| {
            let d = e.pos.distance(me.pos);
            d > 1.0
                && d <= cx.range(Slot::Q) - RANGE_MARGIN
                && team.iter().any(|t| t.2.distance(e.pos) <= BIND_REACH)
        })
        .min_by(|a, b| {
            (a.pos.distance(me.pos))
                .total_cmp(&b.pos.distance(me.pos))
                .then(a.seat.cmp(&b.seat))
        });
    if let Some(e) = bind
        && afford(Slot::Q)
    {
        let target = CastTarget::Point(e.pos);
        plan.acts.push(Action::Cast {
            slot: Slot::Q,
            target,
        });
    }
    if let Some(c) = carry(cx)
        && c.hp < SANCTUARY_HP * c.max_hp
        && cx.enemy_within(c.pos, ENGAGE_RADIUS)
        && c.pos.distance(me.pos) <= cx.range(Slot::R) - RANGE_MARGIN
        && afford(Slot::R)
    {
        let target = CastTarget::Point(c.pos);
        plan.acts.push(Action::Cast {
            slot: Slot::R,
            target,
        });
    }
    let heal_range = cx.b.summoners.heal_range;
    let dying = team[1..].iter().any(|t| {
        t.1 < HEAL_HP && cx.enemy_within(t.2, ENGAGE_RADIUS) && cx.reaches(t.2, radius, heal_range)
    });
    if dying && me.spell_cd_secs <= 0.0 && !cx.stunned() && !plan.acts.contains(&Action::Heal) {
        plan.acts.push(Action::Heal);
    }
}
