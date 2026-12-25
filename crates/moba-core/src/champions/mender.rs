//! Mender, the support enchanter (spec section 6.7).

use super::{caster_and_direction, caster_and_point};
use crate::abilities::{AbilityDef, AmountKind, PendingCast, SpellAmount};
use crate::combat::{OnHit, Projectile, ProjectileKind};
use crate::effects::{Area, Effect, LineHits, Zone, ZoneEffect};
use crate::game::Game;
use crate::orders::CastTarget;
use crate::stats::{DamageType, StatMods, Stats};
use crate::types::secs;
use crate::unit::StatusKind;

/// Q: a line skillshot flying the ability's range; the first enemy hit takes magic
/// damage and is rooted.
#[derive(Clone, Debug, PartialEq)]
pub struct Bind {
    /// By rank.
    pub damage: [f32; 5],
    pub ap_ratio: f32,
    pub speed: f32,
    pub width: f32,
    pub root_secs: f32,
}

impl Bind {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount::powered(AmountKind::Magic, self.damage[index], self.ap_ratio, stats)
    }
}

/// W: heals an allied champion or Mender.
#[derive(Clone, Debug, PartialEq)]
pub struct Mend {
    /// By rank.
    pub heal: [f32; 5],
    pub ap_ratio: f32,
}

impl Mend {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount::powered(AmountKind::Healing, self.heal[index], self.ap_ratio, stats)
    }
}

/// E: a shield and bonus move speed for another allied champion, both lasting
/// `duration_secs`.
#[derive(Clone, Debug, PartialEq)]
pub struct Bulwark {
    /// By rank.
    pub shield: [f32; 5],
    pub ap_ratio: f32,
    pub duration_secs: f32,
    /// A fraction: `0.2` is +20%.
    pub move_speed_pct: f32,
}

impl Bulwark {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount::powered(AmountKind::Shield, self.shield[index], self.ap_ratio, stats)
    }
}

/// R: a circle at a point that heals allied champions inside in equal pulses, the
/// first at once; until the next pulse they take `damage_reduction` less damage.
#[derive(Clone, Debug, PartialEq)]
pub struct Sanctuary {
    /// Total over all pulses, by rank.
    pub heal: [f32; 3],
    pub ap_ratio: f32,
    pub radius: f32,
    pub duration_secs: f32,
    pub pulses: u32,
    /// A fraction: `0.25` is 25% less damage taken.
    pub damage_reduction: f32,
}

impl Sanctuary {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount {
            pulses: self.pulses.max(1),
            ..SpellAmount::powered(AmountKind::Healing, self.heal[index], self.ap_ratio, stats)
        }
    }
}

/// Fires the bind from Mender toward the target point.
pub(crate) fn bind(
    game: &Game,
    cast: &PendingCast,
    def: &AbilityDef,
    p: &Bind,
    out: &mut Vec<Effect>,
) {
    let Some((u, team, dir)) = caster_and_direction(game, cast) else {
        return;
    };
    out.push(Effect::Projectile(Projectile {
        owner: u.id,
        team,
        pos: u.pos,
        speed: p.speed,
        kind: ProjectileKind::Line {
            cast: Some(cast.origin()),
            dir,
            remaining: def.range,
            width: p.width,
            hits: LineHits::FirstEnemy,
            damage: p.amount(cast.rank_index(), &u.stats).total,
            dtype: DamageType::Magic,
            on_hit: OnHit::Status {
                kind: StatusKind::Root,
                secs: p.root_secs,
            },
        },
    }));
}

/// Heals the target, an allied champion or Mender herself.
pub(crate) fn mend(game: &Game, cast: &PendingCast, p: &Mend, out: &mut Vec<Effect>) {
    let (Some(u), CastTarget::Unit(target)) = (game.unit(cast.caster), cast.target) else {
        return;
    };
    out.push(Effect::Heal {
        target,
        amount: p.amount(cast.rank_index(), &u.stats).total,
    });
}

/// Shields the target and speeds it up.
pub(crate) fn bulwark(game: &Game, cast: &PendingCast, p: &Bulwark, out: &mut Vec<Effect>) {
    let (Some(u), CastTarget::Unit(target)) = (game.unit(cast.caster), cast.target) else {
        return;
    };
    out.push(Effect::Shield {
        target,
        amount: p.amount(cast.rank_index(), &u.stats).total,
        secs: p.duration_secs,
    });
    let faster = StatMods {
        move_speed_pct: p.move_speed_pct,
        ..StatMods::default()
    };
    out.push(Effect::Status {
        target,
        kind: StatusKind::Mods(faster),
        secs: p.duration_secs,
        source: Some(u.id),
    });
}

/// Places the sanctuary: `pulses` equal heals spread over `duration_secs`; see
/// `effects::ZoneEffect::Heal`.
pub(crate) fn sanctuary(game: &Game, cast: &PendingCast, p: &Sanctuary, out: &mut Vec<Effect>) {
    let Some((u, team, center)) = caster_and_point(game, cast) else {
        return;
    };
    let amount = p.amount(cast.rank_index(), &u.stats);
    let pulses = amount.pulses;
    let every = secs(p.duration_secs / pulses as f32).max(1);
    let now = game.tick;
    out.push(Effect::Zone(Zone {
        cast: Some(cast.origin()),
        team,
        area: Area::Circle {
            center,
            radius: p.radius,
        },
        starts_at: now,
        ends_at: now + pulses * every,
        pulse_every: every,
        next_pulse: now,
        effect: ZoneEffect::Heal {
            amount: amount.total / pulses as f32,
            damage_reduction: p.damage_reduction,
        },
        source: u.id,
        follows_source: false,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abilities::{AbilityEffect, Targeting};
    use crate::champions::ChampionKind;
    use crate::math::Vec2;
    use crate::orders::{CastTarget, Command, Reject, StandingOrder};
    use crate::stats::DamageType;
    use crate::testkit::*;
    use crate::types::{Seat, Slot, Team, Tick, UnitId, secs};
    use crate::unit::{Status, StatusKind};

    const MENDER: Seat = Seat(4);
    const RED_VESPER: Seat = Seat(7);

    /// Mender at rank 1 everywhere, standing at `open_point(0)`; the ground east of
    /// it is clear of structures for well over 1,000 units.
    fn mender_at_open_point() -> (Game, Vec2) {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, MENDER, p);
        learn_all(&mut g, MENDER);
        (g, p)
    }

    fn def(g: &Game, slot: Slot) -> AbilityDef {
        g.balance().champion(ChampionKind::Mender).abilities[slot.index()].clone()
    }

    /// Ticks until `id` has lost HP; returns the tick it was hit on.
    fn hit_tick(g: &mut Game, id: UnitId) -> Tick {
        let full = hp(g, id);
        for _ in 0..40 {
            g.tick();
            if hp(g, id) < full {
                return g.tick - 1;
            }
        }
        panic!("never hit");
    }

    #[test]
    fn bind_roots_first_enemy() {
        let (mut g, p) = mender_at_open_point();
        assert_eq!(def(&g, Slot::Q).range, 900.0);
        let AbilityEffect::Bind(q) = def(&g, Slot::Q).effect else {
            panic!("Mender's Q is Bind");
        };
        assert_eq!((q.width, q.speed, q.root_secs), (70.0, 1200.0, 1.5));
        let me = g.champion_id(MENDER);
        let damage = q.damage[0] + q.ap_ratio * g.champion(MENDER).stats.ap;
        let minion = spawn_dummy(&mut g, Some(Team::Red), p + east(400.0), 1000.0);
        place(&mut g, RED_VESPER, p + east(700.0));
        let full = g.champion(RED_VESPER).hp;
        issue_cast(&mut g, MENDER, Slot::Q, CastTarget::Point(p + east(900.0))).unwrap();
        let hit = hit_tick(&mut g, minion);
        let root = Status {
            kind: StatusKind::Root,
            expires_at: hit + 1 + secs(1.5),
            source: Some(me),
        };
        let m = g.unit(minion).unwrap();
        assert_close(m.hp, 1000.0 - damage);
        assert_eq!(m.statuses, vec![root]);
        run_secs(&mut g, 1.0);
        assert_eq!(g.champion(RED_VESPER).hp, full);
        assert!(g.champion(RED_VESPER).statuses.is_empty());

        // A rooted champion cannot move until the root is over.
        let (mut g, p) = mender_at_open_point();
        place(&mut g, RED_VESPER, p + east(400.0));
        let vesper = g.champion_id(RED_VESPER);
        issue_cast(&mut g, MENDER, Slot::Q, CastTarget::Point(p + east(900.0))).unwrap();
        let hit = hit_tick(&mut g, vesper);
        let ends = hit + 1 + secs(1.5);
        let root = Status {
            kind: StatusKind::Root,
            expires_at: ends,
            source: Some(me),
        };
        assert_eq!(g.champion(RED_VESPER).statuses, vec![root]);
        let at = g.champion(RED_VESPER).pos;
        let away = StandingOrder::MoveTo(at + Vec2::new(0.0, 300.0));
        g.issue(RED_VESPER, Command::Order(away)).unwrap();
        g.advance(ends - g.tick);
        assert_eq!(g.champion(RED_VESPER).pos, at);
        g.tick();
        assert!(g.champion(RED_VESPER).pos.y > at.y);
    }

    #[test]
    fn mend_heals_ally_or_self() {
        let (mut g, p) = mender_at_open_point();
        assert_eq!(def(&g, Slot::W).range, 700.0);
        let AbilityEffect::Mend(w) = def(&g, Slot::W).effect else {
            panic!("Mender's W is Mend");
        };
        let me = g.champion_id(MENDER);
        let heal = w.heal[0] + w.ap_ratio * g.champion(MENDER).stats.ap;
        let edge = 700.0 + 2.0 * g.balance().combat.champion_radius;
        place(&mut g, Seat(3), p + east(edge));
        place(&mut g, Seat(0), p - east(edge + 1.0));
        place(&mut g, RED_VESPER, p + Vec2::new(0.0, 300.0));
        let [quill, gravel, vesper] = [Seat(3), Seat(0), RED_VESPER].map(|s| g.champion_id(s));
        for id in [me, quill, gravel, vesper] {
            g.unit_mut(id).unwrap().hp = 200.0;
        }
        let mend = |g: &mut Game, id| issue_cast(g, MENDER, Slot::W, CastTarget::Unit(id));
        assert_eq!(mend(&mut g, gravel), Err(Reject::OutOfRange));
        assert_eq!(mend(&mut g, vesper), Err(Reject::InvalidTarget));
        mend(&mut g, quill).unwrap();
        g.tick();
        assert_close(hp(&g, quill), 200.0 + regen(&g, quill, 1) + heal);
        assert_close(hp(&g, me), 200.0 + regen(&g, me, 1));
        assert_close(hp(&g, vesper), 200.0 + regen(&g, vesper, 1));

        // And on Mender herself.
        g.unit_mut(me).unwrap().champion_mut().unwrap().ready_at = [0; 4];
        let before = hp(&g, me);
        mend(&mut g, me).unwrap();
        g.tick();
        assert_close(hp(&g, me), before + regen(&g, me, 1) + heal);
    }

    #[test]
    fn bulwark_shields_and_speeds_ally() {
        let (mut g, p) = mender_at_open_point();
        let e = def(&g, Slot::E);
        assert_eq!(
            (e.range, e.targeting),
            (700.0, Targeting::OtherAllyChampion)
        );
        let AbilityEffect::Bulwark(b) = e.effect else {
            panic!("Mender's E is Bulwark");
        };
        assert_eq!((b.duration_secs, b.move_speed_pct), (2.5, 0.2));
        let me = g.champion_id(MENDER);
        let shield = b.shield[0] + b.ap_ratio * g.champion(MENDER).stats.ap;
        place(&mut g, Seat(0), p + east(500.0));
        let gravel = g.champion_id(Seat(0));
        let speed = g.champion(Seat(0)).stats.move_speed;
        let on_self = issue_cast(&mut g, MENDER, Slot::E, CastTarget::Unit(me));
        assert_eq!(on_self, Err(Reject::InvalidTarget));
        issue_cast(&mut g, MENDER, Slot::E, CastTarget::Unit(gravel)).unwrap();
        let cast_at = g.tick;
        g.tick();
        let u = g.champion(Seat(0));
        let shielded = Status {
            kind: StatusKind::Shield(shield),
            expires_at: cast_at + secs(2.5),
            source: None,
        };
        assert!(u.statuses.contains(&shielded), "{:?}", u.statuses);
        assert_close(u.stats.move_speed, speed * 1.2);
        let full = u.hp;
        assert_eq!(
            g.apply_damage(gravel, shield - 1.0, DamageType::True, None),
            0.0
        );
        assert_eq!(g.champion(Seat(0)).hp, full);
        g.advance(secs(2.5));
        let u = g.champion(Seat(0));
        assert!(
            !u.statuses
                .iter()
                .any(|s| matches!(s.kind, StatusKind::Shield(_)))
        );
        assert_eq!(u.stats.move_speed, speed);
    }

    /// Bulwark refuses an ally just beyond its range, edge to edge, costing nothing,
    /// and takes one at the edge.
    #[test]
    fn bulwark_needs_an_ally_in_range() {
        let (mut g, p) = mender_at_open_point();
        let reach = def(&g, Slot::E).range + 2.0 * g.balance().combat.champion_radius;
        let gravel = g.champion_id(Seat(0));
        let bulwark = |g: &mut Game| issue_cast(g, MENDER, Slot::E, CastTarget::Unit(gravel));
        let mana = g.champion(MENDER).mana;
        place(&mut g, Seat(0), p + east(reach + 1.0));
        assert_eq!(bulwark(&mut g), Err(Reject::OutOfRange));
        assert_eq!(g.champion(MENDER).mana, mana);
        assert_eq!(g.champion_state(MENDER).ready_at, [0; 4]);
        place(&mut g, Seat(0), p + east(reach));
        assert_eq!(bulwark(&mut g), Ok(()));
    }

    #[test]
    fn sanctuary_heals_and_reduces_damage_taken_25pct() {
        let (mut g, p) = mender_at_open_point();
        assert_eq!(def(&g, Slot::R).range, 700.0);
        let AbilityEffect::Sanctuary(r) = def(&g, Slot::R).effect else {
            panic!("Mender's R is Sanctuary");
        };
        assert_eq!(
            (r.radius, r.duration_secs, r.damage_reduction),
            (400.0, 3.0, 0.25)
        );
        let heal = r.heal[0] + r.ap_ratio * g.champion(MENDER).stats.ap;
        let c = p + east(500.0);
        let reach = r.radius + g.balance().combat.champion_radius;
        place(&mut g, Seat(3), c + east(reach));
        place(&mut g, Seat(0), c - east(reach + 1.0));
        place(&mut g, RED_VESPER, c);
        for s in [MENDER, Seat(3), Seat(0), RED_VESPER] {
            hold_fire(&mut g, s);
        }
        let [inside, outside, enemy] = [Seat(3), Seat(0), RED_VESPER].map(|s| g.champion_id(s));
        for id in [inside, outside, enemy] {
            g.unit_mut(id).unwrap().hp = 200.0;
        }
        issue_cast(&mut g, MENDER, Slot::R, CastTarget::Point(c)).unwrap();
        g.tick();
        assert_close(g.apply_damage(inside, 100.0, DamageType::True, None), 75.0);
        assert_close(
            g.apply_damage(outside, 100.0, DamageType::True, None),
            100.0,
        );
        let ticks = secs(3.0);
        g.advance(ticks - 1);
        assert!(g.zones.is_empty());
        assert_close(hp(&g, inside), 125.0 + regen(&g, inside, ticks) + heal);
        assert_close(hp(&g, outside), 100.0 + regen(&g, outside, ticks));
        assert_close(hp(&g, enemy), 200.0 + regen(&g, enemy, ticks));
        g.tick();
        assert_close(g.apply_damage(inside, 100.0, DamageType::True, None), 100.0);
    }
}
