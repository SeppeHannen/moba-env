//! Thorn, the jungle skirmisher (spec section 6.7).

use crate::abilities::{PendingCast, SpellAmount};
use crate::combat::{Hit, OnHit};
use crate::effects::{Area, Dash, DashDest, Effect, Strike, Zone, ZoneEffect};
use crate::game::Game;
use crate::orders::CastTarget;
use crate::stats::{DamageType, Stats};
use crate::types::UnitId;
use crate::unit::{StatusKind, Unit};

/// Q: a dash after an enemy unit that deals physical damage on contact.
#[derive(Clone, Debug, PartialEq)]
pub struct Lunge {
    /// By rank.
    pub damage: [f32; 5],
    pub ad_ratio: f32,
    pub speed: f32,
}

impl Lunge {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount::physical(self.damage[index], self.ad_ratio, stats)
    }
}

/// W: physical damage to enemies within `radius` of Thorn (edge to edge); Thorn
/// heals for each unit hit, more for champions and monsters.
#[derive(Clone, Debug, PartialEq)]
pub struct Bramble {
    /// By rank.
    pub damage: [f32; 5],
    pub ad_ratio: f32,
    pub radius: f32,
    /// Healed per minion hit, by rank.
    pub heal: [f32; 5],
    /// Healed per champion or monster hit, by rank.
    pub heal_champion_or_monster: [f32; 5],
}

impl Bramble {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount::physical(self.damage[index], self.ad_ratio, stats)
    }
}

/// E: physical damage and a slow to an enemy unit.
#[derive(Clone, Debug, PartialEq)]
pub struct Hamstring {
    /// By rank.
    pub damage: [f32; 5],
    pub ad_ratio: f32,
    /// Move speed reduction as a fraction.
    pub slow: f32,
    pub slow_secs: f32,
}

impl Hamstring {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount::physical(self.damage[index], self.ad_ratio, stats)
    }
}

/// R: a leap after an enemy champion; the damage on contact grows with the HP the
/// target is missing then.
#[derive(Clone, Debug, PartialEq)]
pub struct Hunt {
    /// By rank.
    pub damage: [f32; 3],
    pub ad_ratio: f32,
    /// Extra damage per point of missing HP, by rank.
    pub missing_hp_ratio: [f32; 3],
    pub speed: f32,
}

impl Hunt {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount {
            missing_health_ratio: self.missing_hp_ratio[index],
            ..SpellAmount::physical(self.damage[index], self.ad_ratio, stats)
        }
    }
}

/// The caster and the unit a resolving cast targets.
fn caster_and_target<'a>(game: &'a Game, cast: &PendingCast) -> Option<(&'a Unit, UnitId)> {
    match cast.target {
        CastTarget::Unit(target) => Some((game.unit(cast.caster)?, target)),
        CastTarget::None | CastTarget::Point(_) => None,
    }
}

/// Sends Thorn after the target; see `effects::DashDest::Unit`.
pub(crate) fn lunge(game: &Game, cast: &PendingCast, p: &Lunge, out: &mut Vec<Effect>) {
    let Some((u, target)) = caster_and_target(game, cast) else {
        return;
    };
    let strike = Strike {
        cast: Some(cast.origin()),
        damage: p.amount(cast.rank_index(), &u.stats).total,
        missing_hp_ratio: 0.0,
        dtype: DamageType::Physical,
        on_hit: OnHit::None,
    };
    out.push(Effect::Dash {
        unit: u.id,
        dash: Dash {
            dest: DashDest::Unit(target),
            speed: p.speed,
            strike: Some(strike),
        },
    });
}

/// A single pulse around Thorn; each unit it hits heals him (see
/// `combat::OnHit::HealSource`).
pub(crate) fn bramble(game: &Game, cast: &PendingCast, p: &Bramble, out: &mut Vec<Effect>) {
    let Some((u, Some(team))) = game.unit(cast.caster).map(|u| (u, u.team)) else {
        return;
    };
    let (r, now) = (cast.rank_index(), game.tick);
    out.push(Effect::Zone(Zone {
        cast: Some(cast.origin()),
        team,
        area: Area::Circle {
            center: u.pos,
            // Edge to edge: the zone adds only the target's radius.
            radius: p.radius + u.radius,
        },
        starts_at: now,
        ends_at: now + 1,
        pulse_every: 1,
        next_pulse: now,
        effect: ZoneEffect::Damage {
            amount: p.amount(r, &u.stats).total,
            dtype: DamageType::Physical,
            on_hit: OnHit::HealSource {
                base: p.heal[r],
                champion_or_monster: p.heal_champion_or_monster[r],
            },
        },
        source: u.id,
        follows_source: false,
    }));
}

/// Hits the target in this tick's combat phase.
pub(crate) fn hamstring(game: &Game, cast: &PendingCast, p: &Hamstring, out: &mut Vec<Effect>) {
    let Some((u, target)) = caster_and_target(game, cast) else {
        return;
    };
    out.push(Effect::Hit(Hit {
        cast: Some(cast.origin()),
        source: u.id,
        target,
        damage: p.amount(cast.rank_index(), &u.stats).total,
        dtype: DamageType::Physical,
        on_hit: OnHit::Status {
            kind: StatusKind::Slow(p.slow),
            secs: p.slow_secs,
        },
    }));
}

/// Sends Thorn after the target champion; the missing-HP part of the damage is
/// worked out on contact (see `effects::Strike`).
pub(crate) fn hunt(game: &Game, cast: &PendingCast, p: &Hunt, out: &mut Vec<Effect>) {
    let Some((u, target)) = caster_and_target(game, cast) else {
        return;
    };
    let amount = p.amount(cast.rank_index(), &u.stats);
    let strike = Strike {
        cast: Some(cast.origin()),
        damage: amount.total,
        missing_hp_ratio: amount.missing_health_ratio,
        dtype: DamageType::Physical,
        on_hit: OnHit::None,
    };
    out.push(Effect::Dash {
        unit: u.id,
        dash: Dash {
            dest: DashDest::Unit(target),
            speed: p.speed,
            strike: Some(strike),
        },
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abilities::{AbilityDef, AbilityEffect};
    use crate::champions::ChampionKind;
    use crate::economy::grant_xp;
    use crate::math::Vec2;
    use crate::orders::{CastTarget, Reject};
    use crate::stats::{DamageType, mitigate};
    use crate::testkit::*;
    use crate::types::{Seat, Slot, Team, secs};
    use crate::unit::{Status, StatusKind};

    const THORN: Seat = Seat(1);
    const RED_VESPER: Seat = Seat(7);

    /// Thorn at rank 1 everywhere, standing at `open_point(0)`; the ground east of it
    /// is clear of structures for well over 1,000 units.
    fn thorn_at_open_point() -> (Game, Vec2) {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, THORN, p);
        learn_all(&mut g, THORN);
        (g, p)
    }

    fn def(g: &Game, slot: Slot) -> AbilityDef {
        g.balance().champion(ChampionKind::Thorn).abilities[slot.index()].clone()
    }

    fn physical(g: &Game, seat: Seat, amount: f32) -> f32 {
        let s = g.champion(seat).stats;
        mitigate(amount, DamageType::Physical, s.armor, s.mr)
    }

    #[test]
    fn lunge_dashes_to_target_and_damages() {
        let (mut g, p) = thorn_at_open_point();
        assert_eq!(def(&g, Slot::Q).range, 500.0);
        let AbilityEffect::Lunge(q) = def(&g, Slot::Q).effect else {
            panic!("Thorn's Q is Lunge");
        };
        let me = g.champion_id(THORN);
        let ad = g.champion(THORN).stats.ad;
        let c = &g.balance().combat;
        let reach = 500.0 + c.champion_radius + c.minion_radius;
        let far = spawn_dummy(&mut g, Some(Team::Red), p + east(reach + 1.0), 1000.0);
        let target = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(0.0, reach), 1000.0);
        let out_of_range = issue_cast(&mut g, THORN, Slot::Q, CastTarget::Unit(far));
        assert_eq!(out_of_range, Err(Reject::OutOfRange));
        issue_cast(&mut g, THORN, Slot::Q, CastTarget::Unit(target)).unwrap();
        finish_dash(&mut g, me);
        let (u, t) = (g.champion(THORN), g.unit(target).unwrap());
        assert_close(u.pos.distance(t.pos), u.radius + t.radius);
        assert_close(t.hp, 1000.0 - (q.damage[0] + q.ad_ratio * ad));
        assert_eq!(hp(&g, far), 1000.0);
    }

    #[test]
    fn bramble_damages_and_heals_more_vs_champions() {
        let (mut g, p) = thorn_at_open_point();
        let AbilityEffect::Bramble(w) = def(&g, Slot::W).effect else {
            panic!("Thorn's W is Bramble");
        };
        assert_eq!(w.radius, 300.0);
        assert!(w.heal_champion_or_monster[0] > w.heal[0]);
        let me = g.champion_id(THORN);
        let ad = g.champion(THORN).stats.ad;
        // Edge to edge: a minion exactly at `reach` from Thorn's centre is hit.
        let combat = &g.balance().combat;
        let reach = w.radius + combat.champion_radius + combat.minion_radius;
        let red = |g: &mut Game, at: Vec2| spawn_dummy(g, Some(Team::Red), at, 1000.0);
        let minions = [p + east(200.0), p + Vec2::new(0.0, reach)].map(|at| red(&mut g, at));
        let outside = red(&mut g, p - Vec2::new(0.0, reach + 1.0));
        let ally = spawn_dummy(&mut g, Some(Team::Blue), p + east(100.0), 1000.0);
        let monster = spawn_monster(&mut g, p - east(200.0), 1000.0);
        place(&mut g, RED_VESPER, p + Vec2::new(150.0, 150.0));
        let vesper_full = g.champion(RED_VESPER).hp;
        g.unit_mut(me).unwrap().hp = 300.0;
        issue_cast(&mut g, THORN, Slot::W, CastTarget::None).unwrap();
        g.tick();
        let damage = w.damage[0] + w.ad_ratio * ad;
        for d in minions.into_iter().chain([monster]) {
            assert_close(hp(&g, d), 1000.0 - damage);
        }
        let hit = physical(&g, RED_VESPER, damage);
        assert_close(g.champion(RED_VESPER).hp, vesper_full - hit);
        assert_eq!((hp(&g, outside), hp(&g, ally)), (1000.0, 1000.0));
        // Two minions at the lower rate; the champion and the monster at the higher one.
        let healed = 2.0 * w.heal[0] + 2.0 * w.heal_champion_or_monster[0];
        assert_close(hp(&g, me), 300.0 + regen(&g, me, 1) + healed);
        assert!(g.zones.is_empty());
    }

    #[test]
    fn hamstring_damages_and_slows() {
        let (mut g, p) = thorn_at_open_point();
        assert_eq!(def(&g, Slot::E).range, 300.0);
        let AbilityEffect::Hamstring(e) = def(&g, Slot::E).effect else {
            panic!("Thorn's E is Hamstring");
        };
        assert_eq!((e.slow, e.slow_secs), (0.4, 2.0));
        let me = g.champion_id(THORN);
        let ad = g.champion(THORN).stats.ad;
        let vesper = g.champion_id(RED_VESPER);
        let edge = 300.0 + 2.0 * g.balance().combat.champion_radius;
        place(&mut g, RED_VESPER, p + east(edge + 1.0));
        let out_of_range = issue_cast(&mut g, THORN, Slot::E, CastTarget::Unit(vesper));
        assert_eq!(out_of_range, Err(Reject::OutOfRange));
        place(&mut g, RED_VESPER, p + east(edge));
        let (full, speed) = (
            g.champion(RED_VESPER).hp,
            g.champion(RED_VESPER).stats.move_speed,
        );
        let hit = physical(&g, RED_VESPER, e.damage[0] + e.ad_ratio * ad);
        issue_cast(&mut g, THORN, Slot::E, CastTarget::Unit(vesper)).unwrap();
        let landed = g.tick;
        g.tick();
        let v = g.champion(RED_VESPER);
        assert_close(v.hp, full - hit);
        let ends = landed + 1 + secs(2.0);
        let slow = Status {
            kind: StatusKind::Slow(0.4),
            expires_at: ends,
            source: Some(me),
        };
        assert_eq!(v.statuses, vec![slow]);
        g.tick();
        assert_close(g.champion(RED_VESPER).stats.move_speed, speed * 0.6);
        g.advance(ends - g.tick);
        assert_close(g.champion(RED_VESPER).stats.move_speed, speed * 0.6);
        g.tick();
        assert_eq!(g.champion(RED_VESPER).stats.move_speed, speed);
    }

    /// Hunt takes only an enemy champion within its range, edge to edge: a minion, or
    /// a champion in sight just beyond the range, is refused and costs nothing, and
    /// one at the edge is taken.
    #[test]
    fn hunt_needs_an_enemy_champion_in_range() {
        let (mut g, p) = thorn_at_open_point();
        let reach = def(&g, Slot::R).range + 2.0 * g.balance().combat.champion_radius;
        let minion = spawn_dummy(&mut g, Some(Team::Red), p + east(300.0), 1000.0);
        let vesper = g.champion_id(RED_VESPER);
        let hunt = |g: &mut Game, t| issue_cast(g, THORN, Slot::R, CastTarget::Unit(t));
        let mana = g.champion(THORN).mana;
        assert_eq!(hunt(&mut g, minion), Err(Reject::InvalidTarget));
        place(&mut g, RED_VESPER, p + east(reach + 1.0));
        assert!(crate::vision::is_visible(&g, Team::Blue, vesper));
        assert_eq!(hunt(&mut g, vesper), Err(Reject::OutOfRange));
        assert_eq!(g.champion(THORN).mana, mana);
        assert_eq!(g.champion_state(THORN).ready_at, [0; 4]);
        place(&mut g, RED_VESPER, p + east(reach));
        assert_eq!(hunt(&mut g, vesper), Ok(()));
    }

    #[test]
    fn hunt_damage_scales_with_missing_hp() {
        let g = sandbox();
        let AbilityEffect::Hunt(r) = def(&g, Slot::R).effect else {
            panic!("Thorn's R is Hunt");
        };
        assert_eq!(def(&g, Slot::R).range, 900.0);
        // Hunts Red Vesper, raised to level 18 so that the hit at 30% HP is not
        // lethal, starting at `hp_frac` of her HP. Returns the damage dealt, the
        // damage the HP she was missing on contact calls for, and that missing HP.
        let hunt = |hp_frac: f32| -> (f32, f32, f32) {
            let (mut g, p) = thorn_at_open_point();
            grant_xp(&mut g, RED_VESPER, 1.0e6);
            place(&mut g, RED_VESPER, p + east(600.0));
            let (me, vesper) = (g.champion_id(THORN), g.champion_id(RED_VESPER));
            let max = g.champion(RED_VESPER).stats.max_hp;
            g.unit_mut(vesper).unwrap().hp = max * hp_frac;
            issue_cast(&mut g, THORN, Slot::R, CastTarget::Unit(vesper)).unwrap();
            let start = g.tick;
            let contact = finish_dash(&mut g, me);
            assert!(hp(&g, vesper) > 0.0);
            // She regenerates on every tick up to and including the tick of contact.
            let before = (max * hp_frac + regen(&g, vesper, contact - start + 1)).min(max);
            let missing = max - before;
            let ad = g.champion(THORN).stats.ad;
            let raw = r.damage[0] + r.ad_ratio * ad + r.missing_hp_ratio[0] * missing;
            (
                before - hp(&g, vesper),
                physical(&g, RED_VESPER, raw),
                missing,
            )
        };
        let (full_hit, full_expected, none_missing) = hunt(1.0);
        let (low_hit, low_expected, _) = hunt(0.3);
        assert_eq!(none_missing, 0.0);
        assert_close(full_hit, full_expected);
        assert_close(low_hit, low_expected);
        assert!(low_hit > full_hit + 50.0, "{low_hit} vs {full_hit}");
    }
}
