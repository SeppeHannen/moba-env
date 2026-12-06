//! Laners (spec section 9): farm and push their lane and ward the bushes beside it,
//! and push mid lane with the team while it holds the Titan blessing (see
//! `Ctx::grouped`). Falling back, recalling, shopping, fighting, and joining
//! objectives are shared by every role (see `ScriptedBot::play`).

use super::{Ctx, Plan, ScriptedBot};
use crate::orders::StandingOrder;
use crate::types::{Lane, Role};

/// Bushes this close to the bot's lane are its to ward.
pub(super) const LANE_BUSH_DIST: f32 = 900.0;

/// The lane a role plays, if it is a laner.
pub(super) fn lane(role: Role) -> Option<Lane> {
    match role {
        Role::Top => Some(Lane::Top),
        Role::Mid => Some(Lane::Mid),
        Role::Bot => Some(Lane::Bot),
        Role::Jungle | Role::Support => None,
    }
}

/// Pushes its lane, or mid lane once the team groups (farming it, and hitting
/// structures while allied minions tank), warding its bushes in passing.
pub(super) fn routine(bot: &mut ScriptedBot, cx: &Ctx, plan: &mut Plan) {
    let Some(lane) = lane(bot.seat.role()) else {
        return;
    };
    if let Some(ward) = bot.ward_in_reach(cx) {
        plan.acts.push(ward);
    }
    let lane = if cx.grouped() { Lane::Mid } else { lane };
    plan.order = Some(StandingOrder::Push(lane));
}
