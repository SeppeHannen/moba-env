//! Summoner spells (spec section 6.7): validation and payment, and what each does as
//! it resolves.

use super::{move_pending, pull_in, rooted_during, stunned_during, unit_in_range};
use crate::balance::SummonerBalance;
use crate::combat::{Hit, OnHit};
use crate::effects::Effect;
use crate::game::Game;
use crate::orders::{CastTarget, Reject};
use crate::stats::DamageType;
use crate::types::{Role, Seat, UnitId, secs};
use crate::unit::{Unit, UnitKind};
use std::sync::Arc;

/// A summoner spell (spec section 6.7): Flash for every seat, Smite for the jungle
/// seat, Heal for the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Summoner {
    Flash,
    Smite,
    Heal,
}

impl Summoner {
    /// The spell a champion in `role` holds beside Flash: Smite for the jungle seat,
    /// Heal for the others.
    pub fn for_role(role: Role) -> Summoner {
        if role == Role::Jungle {
            Summoner::Smite
        } else {
            Summoner::Heal
        }
    }

    /// Seconds until the spell can be cast again once cast; ability haste does not
    /// shorten it.
    pub fn cooldown_secs(self, b: &SummonerBalance) -> f32 {
        match self {
            Summoner::Flash => b.flash_cooldown_secs,
            Summoner::Smite => b.smite_cooldown_secs,
            Summoner::Heal => b.heal_cooldown_secs,
        }
    }
}

/// A validated, paid-for summoner spell waiting to resolve with the next tick's casts.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PendingSummoner {
    pub caster: UnitId,
    pub spell: Summoner,
    /// A point already pulled into range and into the map for Flash, the unit for
    /// Smite, nothing for Heal.
    pub target: CastTarget,
}

/// Smite's true damage at `level`.
pub fn smite_damage(b: &SummonerBalance, level: u8) -> f32 {
    b.smite_damage + b.smite_damage_per_level * f32::from(level.saturating_sub(1))
}

/// HP Heal restores to each champion it heals at `level`.
pub fn heal_amount(b: &SummonerBalance, level: u8) -> f32 {
    b.heal_amount + b.heal_per_level * f32::from(level.saturating_sub(1))
}

/// Validates a summoner spell for `seat` and pays for it: its cooldown starts now
/// (ability haste does not shorten it). It resolves with the next tick's casts (see
/// `champions::resolve_casts`). Checks in order: `NotAvailable` (Smite outside the
/// jungle seat, Heal in it); `Dead`; `Disabled` (stunned or dashing, or for Flash
/// rooted); `OnCooldown`; `Disabled` again for a Flash when the caster already has a
/// move pending this tick; then the target: a finite point for Flash (else
/// `InvalidPoint`), pulled to within range and into the map; for Smite a unit in
/// sight (else `NotVisible`, whether it is hidden, dead, removed or never existed)
/// that is a living enemy or neutral minion or monster (else `InvalidTarget`) within
/// range (else `OutOfRange`); nothing for Heal. A rejected spell costs nothing.
pub(crate) fn cast_summoner(
    game: &mut Game,
    seat: Seat,
    spell: Summoner,
    target: CastTarget,
) -> Result<(), Reject> {
    let balance = Arc::clone(&game.config.balance);
    let b = &balance.summoners;
    if spell != Summoner::Flash && spell != Summoner::for_role(seat.role()) {
        return Err(Reject::NotAvailable);
    }
    let me = game.champion(seat);
    let c = me.champion().expect("champion units hold champion state");
    let moves = spell == Summoner::Flash;
    if !me.can_act() {
        return Err(Reject::Dead);
    }
    if stunned_during(me, game.tick) || me.dash.is_some() || (moves && rooted_during(me, game.tick))
    {
        return Err(Reject::Disabled);
    }
    let ready_at = match spell {
        Summoner::Flash => c.flash_ready_at,
        Summoner::Smite | Summoner::Heal => c.spell_ready_at,
    };
    if game.tick < ready_at {
        return Err(Reject::OnCooldown);
    }
    if moves && (move_pending(game, me) || game.casting(me.id).is_some()) {
        return Err(Reject::Disabled);
    }
    let target = match (spell, target) {
        (Summoner::Flash, CastTarget::Point(p)) => {
            if !(p.x.is_finite() && p.y.is_finite()) {
                return Err(Reject::InvalidPoint);
            }
            CastTarget::Point(pull_in(me.pos, p, b.flash_range))
        }
        (Summoner::Smite, CastTarget::Unit(id)) => {
            unit_in_range(game, me, b.smite_range, id, |t| {
                t.team != me.team && matches!(t.kind, UnitKind::Minion(_) | UnitKind::Monster(_))
            })?
        }
        (Summoner::Heal, CastTarget::None) => CastTarget::None,
        _ => return Err(Reject::InvalidTarget),
    };
    let cooldown = spell.cooldown_secs(b);
    let (caster, now) = (me.id, game.tick);
    let c = game
        .unit_mut(caster)
        .and_then(Unit::champion_mut)
        .expect("champion state");
    let ready_at = now + secs(cooldown);
    match spell {
        Summoner::Flash => c.flash_ready_at = ready_at,
        Summoner::Smite | Summoner::Heal => c.spell_ready_at = ready_at,
    }
    game.summoners.push(PendingSummoner {
        caster,
        spell,
        target,
    });
    Ok(())
}

/// Works out the effects of a resolving summoner spell, reading the game and
/// changing nothing. Flash teleports (see `effects::teleport`); Smite hits its
/// target in this tick's combat phase; Heal heals the caster and the allied
/// champion within range with the lowest HP fraction, an exact tie going to
/// `ties::pick`.
pub(crate) fn plan_summoner(game: &Game, s: &PendingSummoner, out: &mut Vec<Effect>) {
    let b = &game.balance().summoners;
    let Some(me) = game.unit(s.caster) else {
        return;
    };
    let level = me.champion().map_or(1, |c| c.level);
    match (s.spell, s.target) {
        (Summoner::Flash, CastTarget::Point(to)) => out.push(Effect::Teleport { unit: me.id, to }),
        (Summoner::Smite, CastTarget::Unit(target)) => out.push(Effect::Hit(Hit {
            cast: None,
            source: me.id,
            target,
            damage: smite_damage(b, level),
            dtype: DamageType::True,
            on_hit: OnHit::None,
        })),
        (Summoner::Heal, _) => {
            let amount = heal_amount(b, level);
            out.push(Effect::Heal {
                target: me.id,
                amount,
            });
            let among = lowest_allies(game, me, b.heal_range);
            if !among.is_empty() {
                out.push(Effect::HealOneOf {
                    healer: me.id,
                    among,
                    amount,
                });
            }
        }
        _ => {}
    }
}

/// The allied champions other than `me` within `range` (edge to edge) with the
/// lowest HP fraction: one, or several on an exact tie.
fn lowest_allies(game: &Game, me: &Unit, range: f32) -> Vec<UnitId> {
    let mut lowest = Vec::new();
    let mut lowest_frac = f32::INFINITY;
    let allies = game.units.iter().filter(|u| {
        u.id != me.id
            && u.team == me.team
            && u.champion().is_some()
            && u.can_act()
            && me.in_range(u, range)
    });
    for u in allies {
        let frac = u.hp / u.stats.max_hp;
        if frac < lowest_frac {
            lowest_frac = frac;
            lowest = vec![u.id];
        } else if frac == lowest_frac {
            lowest.push(u.id);
        }
    }
    lowest
}
