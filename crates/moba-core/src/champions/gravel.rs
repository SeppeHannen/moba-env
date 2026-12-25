//! Gravel, the top lane bruiser (spec section 6.7).

use super::caster_and_point;
use crate::abilities::{AmountKind, PendingCast, SpellAmount};
use crate::combat::OnHit;
use crate::effects::{Area, Dash, DashDest, Effect, LineHits, Strike, Zone, ZoneEffect};
use crate::game::Game;
use crate::stats::{DamageType, StatMods, Stats};
use crate::types::secs;
use crate::unit::StatusKind;

/// Q: the next basic attack within `window_secs` deals bonus physical damage and
/// slows its target.
#[derive(Clone, Debug, PartialEq)]
pub struct ShatterStrike {
    /// By rank.
    pub bonus: [f32; 5],
    pub ad_ratio: f32,
    /// Move speed reduction as a fraction.
    pub slow: f32,
    pub slow_secs: f32,
    pub window_secs: f32,
}

impl ShatterStrike {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount {
            kind: AmountKind::BonusPhysical,
            ..SpellAmount::physical(self.bonus[index], self.ad_ratio, stats)
        }
    }
}

/// W: a shield and bonus armor, both lasting `duration_secs`.
#[derive(Clone, Debug, PartialEq)]
pub struct StoneSkin {
    /// By rank.
    pub shield: [f32; 5],
    /// Fraction of Gravel's max HP added to the shield.
    pub hp_ratio: f32,
    /// By rank.
    pub armor: [f32; 5],
    pub duration_secs: f32,
}

impl StoneSkin {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount::health_shield(self.shield[index], self.hp_ratio, stats)
    }
}

/// E: a dash toward a point, up to the ability's range. The first enemy champion
/// Gravel's body touches ends it, taking physical damage and a stun.
#[derive(Clone, Debug, PartialEq)]
pub struct Charge {
    /// By rank.
    pub damage: [f32; 5],
    pub ad_ratio: f32,
    pub speed: f32,
    pub stun_secs: f32,
}

impl Charge {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount::physical(self.damage[index], self.ad_ratio, stats)
    }
}

/// R: after a delay, physical damage and a stun to enemies within `radius` of
/// Gravel (edge to edge), wherever he stands by then.
#[derive(Clone, Debug, PartialEq)]
pub struct Landslide {
    /// By rank.
    pub damage: [f32; 3],
    pub ad_ratio: f32,
    pub radius: f32,
    pub delay_secs: f32,
    pub stun_secs: f32,
}

impl Landslide {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount::physical(self.damage[index], self.ad_ratio, stats)
    }
}

/// Empowers Gravel's next basic attack; the bonus is set by his attack damage now.
pub(crate) fn shatter_strike(
    game: &Game,
    cast: &PendingCast,
    p: &ShatterStrike,
    out: &mut Vec<Effect>,
) {
    let Some(u) = game.unit(cast.caster) else {
        return;
    };
    out.push(Effect::Status {
        target: u.id,
        kind: StatusKind::EmpoweredAttack {
            bonus: p.amount(cast.rank_index(), &u.stats).total,
            slow: p.slow,
            slow_secs: p.slow_secs,
        },
        secs: p.window_secs,
        source: Some(u.id),
    });
}

/// Shields Gravel and raises his armor.
pub(crate) fn stone_skin(game: &Game, cast: &PendingCast, p: &StoneSkin, out: &mut Vec<Effect>) {
    let Some(u) = game.unit(cast.caster) else {
        return;
    };
    let r = cast.rank_index();
    out.push(Effect::Shield {
        target: u.id,
        amount: p.amount(r, &u.stats).total,
        secs: p.duration_secs,
    });
    let armor = StatMods {
        flat: Stats {
            armor: p.armor[r],
            ..Stats::default()
        },
        ..StatMods::default()
    };
    out.push(Effect::Status {
        target: u.id,
        kind: StatusKind::Mods(armor),
        secs: p.duration_secs,
        source: Some(u.id),
    });
}

/// Dashes Gravel toward the target point (already within range); see
/// `effects::DashDest::Point`.
pub(crate) fn charge(game: &Game, cast: &PendingCast, p: &Charge, out: &mut Vec<Effect>) {
    let Some((u, _, to)) = caster_and_point(game, cast) else {
        return;
    };
    let strike = Strike {
        cast: Some(cast.origin()),
        damage: p.amount(cast.rank_index(), &u.stats).total,
        missing_hp_ratio: 0.0,
        dtype: DamageType::Physical,
        on_hit: OnHit::Status {
            kind: if game.config.player_controls {
                StatusKind::Airborne {
                    duration: secs(p.stun_secs),
                }
            } else {
                StatusKind::Stun
            },
            secs: p.stun_secs,
        },
    };
    out.push(Effect::Dash {
        unit: u.id,
        dash: Dash {
            dest: DashDest::Point {
                to,
                stop_at: Some(LineHits::FirstEnemyChampion),
            },
            speed: p.speed,
            strike: Some(strike),
        },
    });
}

/// Places a circle around Gravel that moves with him and lands once, `delay_secs`
/// later; it is lost if he dies first.
pub(crate) fn landslide(game: &Game, cast: &PendingCast, p: &Landslide, out: &mut Vec<Effect>) {
    let Some((u, Some(team))) = game.unit(cast.caster).map(|u| (u, u.team)) else {
        return;
    };
    let start = game.tick + secs(p.delay_secs);
    out.push(Effect::Zone(Zone {
        cast: Some(cast.origin()),
        team,
        area: Area::Circle {
            center: u.pos,
            // Edge to edge: the zone adds only the target's radius.
            radius: p.radius + u.radius,
        },
        starts_at: start,
        ends_at: start + 1,
        pulse_every: 1,
        next_pulse: start,
        effect: ZoneEffect::Damage {
            amount: p.amount(cast.rank_index(), &u.stats).total,
            dtype: DamageType::Physical,
            on_hit: OnHit::Status {
                kind: StatusKind::Stun,
                secs: p.stun_secs,
            },
        },
        source: u.id,
        follows_source: true,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abilities::{AbilityDef, AbilityEffect};
    use crate::champions::ChampionKind;
    use crate::math::Vec2;
    use crate::orders::{CastTarget, Command, StandingOrder};
    use crate::stats::{DamageType, mitigate};
    use crate::testkit::*;
    use crate::types::{Seat, Slot, Team, secs};
    use crate::unit::{Status, StatusKind};

    const GRAVEL: Seat = Seat(0);
    const RED_VESPER: Seat = Seat(7);
    const RED_QUILL: Seat = Seat(8);

    /// Gravel at rank 1 everywhere, standing at `open_point(0)`; the ground east of
    /// it is clear of structures for well over 1,000 units.
    fn gravel_at_open_point() -> (Game, Vec2) {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, GRAVEL, p);
        learn_all(&mut g, GRAVEL);
        (g, p)
    }

    fn def(g: &Game, slot: Slot) -> AbilityDef {
        g.balance().champion(ChampionKind::Gravel).abilities[slot.index()].clone()
    }

    fn physical(g: &Game, seat: Seat, amount: f32) -> f32 {
        let s = g.champion(seat).stats;
        mitigate(amount, DamageType::Physical, s.armor, s.mr)
    }

    fn empowered(g: &Game) -> bool {
        g.champion(GRAVEL)
            .statuses
            .iter()
            .any(|s| matches!(s.kind, StatusKind::EmpoweredAttack { .. }))
    }

    #[test]
    fn shatter_strike_empowers_next_attack_and_slows() {
        let (mut g, p) = gravel_at_open_point();
        let AbilityEffect::ShatterStrike(q) = def(&g, Slot::Q).effect else {
            panic!("Gravel's Q is Shatter Strike");
        };
        assert_eq!((q.slow, q.slow_secs, q.window_secs), (0.3, 1.5, 4.0));
        let me = g.champion_id(GRAVEL);
        let ad = g.champion(GRAVEL).stats.ad;
        let base = &g.balance().champion(ChampionKind::Gravel).base;
        let windup = secs(0.25 / base.attack_speed);
        let d = spawn_dummy(&mut g, Some(Team::Red), p + east(100.0), 1000.0);
        issue_cast(&mut g, GRAVEL, Slot::Q, CastTarget::None).unwrap();
        let attack = StandingOrder::AttackUnit {
            target: d,
            cast: vec![],
        };
        g.issue(GRAVEL, Command::Order(attack)).unwrap();
        g.advance(windup);
        let landed = g.tick - 1;
        let bonus = q.bonus[0] + q.ad_ratio * ad;
        assert_close(hp(&g, d), 1000.0 - (ad + bonus));
        let slow = Status {
            kind: StatusKind::Slow(0.3),
            expires_at: landed + 1 + secs(1.5),
            source: Some(me),
        };
        assert_eq!(g.unit(d).unwrap().statuses, vec![slow]);
        assert!(!empowered(&g), "used up by the attack");
        g.advance(secs(1.0 / g.champion(GRAVEL).stats.attack_speed));
        assert_close(hp(&g, d), 1000.0 - (2.0 * ad + bonus));

        // Unused, it lapses after the window.
        let (mut g, p) = gravel_at_open_point();
        issue_cast(&mut g, GRAVEL, Slot::Q, CastTarget::None).unwrap();
        g.advance(secs(4.0));
        assert!(empowered(&g), "in force on the last tick of the window");
        g.tick();
        assert!(!empowered(&g));
        let d = spawn_dummy(&mut g, Some(Team::Red), p + east(100.0), 1000.0);
        let attack = StandingOrder::AttackUnit {
            target: d,
            cast: vec![],
        };
        g.issue(GRAVEL, Command::Order(attack)).unwrap();
        g.advance(windup);
        assert_close(hp(&g, d), 1000.0 - ad);
    }

    #[test]
    fn stone_skin_shields_and_adds_armor() {
        let (mut g, _) = gravel_at_open_point();
        let AbilityEffect::StoneSkin(w) = def(&g, Slot::W).effect else {
            panic!("Gravel's W is Stone Skin");
        };
        assert_eq!(w.duration_secs, 3.0);
        let me = g.champion_id(GRAVEL);
        let (armor, max_hp) = (
            g.champion(GRAVEL).stats.armor,
            g.champion(GRAVEL).stats.max_hp,
        );
        issue_cast(&mut g, GRAVEL, Slot::W, CastTarget::None).unwrap();
        let cast_at = g.tick;
        g.tick();
        let shield = Status {
            kind: StatusKind::Shield(w.shield[0] + w.hp_ratio * max_hp),
            expires_at: cast_at + secs(3.0),
            source: None,
        };
        let u = g.champion(GRAVEL);
        assert!(u.statuses.contains(&shield), "{:?}", u.statuses);
        assert_eq!(u.stats.armor, armor + w.armor[0]);
        let full = u.hp;
        assert_eq!(g.apply_damage(me, 50.0, DamageType::True, None), 0.0);
        assert_eq!(g.champion(GRAVEL).hp, full);
        g.advance(secs(3.0));
        let u = g.champion(GRAVEL);
        assert!(
            !u.statuses
                .iter()
                .any(|s| matches!(s.kind, StatusKind::Shield(_)))
        );
        assert_eq!(u.stats.armor, armor);
    }

    /// A live Charge lifts a dashing champion without moving its collision circle.
    #[test]
    fn player_charge_keeps_ground_hitbox_until_landing() {
        use crate::combat::{Projectile, ProjectileKind};
        use crate::effects::start_dash;
        use crate::orders::Reject;
        let (mut game, origin) = gravel_at_open_point();
        game.config.player_controls = true;
        place(&mut game, RED_VESPER, origin + east(300.));
        let target = game.champion_id(RED_VESPER);
        let caster = game.champion_id(GRAVEL);
        start_dash(
            &mut game,
            target,
            Dash {
                dest: DashDest::Point {
                    to: origin + east(440.),
                    stop_at: None,
                },
                speed: 50.,
                strike: None,
            },
        );
        issue_cast(
            &mut game,
            GRAVEL,
            Slot::E,
            CastTarget::Point(origin + east(450.)),
        )
        .unwrap();
        finish_dash(&mut game, caster);
        let victim = game.champion(RED_VESPER);
        assert!(victim.dash.is_none());
        assert!(victim.is_immobile());
        let ground = victim.pos;
        let health = victim.hp;
        let until = victim.statuses[0].expires_at;
        assert!(matches!(
            victim.statuses[0].kind,
            StatusKind::Airborne { .. }
        ));
        assert_eq!(
            issue_cast(&mut game, RED_VESPER, Slot::Q, CastTarget::Point(origin)),
            Err(Reject::Disabled)
        );
        game.issue(RED_VESPER, Command::Order(StandingOrder::MoveTo(origin)))
            .unwrap();
        game.projectiles.push(Projectile {
            owner: caster,
            team: Team::Blue,
            pos: origin,
            speed: 1200.,
            kind: ProjectileKind::Line {
                cast: None,
                dir: east(1.),
                remaining: 600.,
                width: 40.,
                hits: LineHits::FirstEnemyChampion,
                damage: 50.,
                dtype: DamageType::True,
                on_hit: OnHit::None,
            },
        });
        while game.tick < until {
            game.tick();
            assert_eq!(game.champion(RED_VESPER).pos, ground);
        }
        assert!(game.champion(RED_VESPER).hp < health - 40.);
        game.tick();
        assert_ne!(game.champion(RED_VESPER).pos, ground);
        assert!(!game.champion(RED_VESPER).is_immobile());
    }

    #[test]
    fn charge_dashes_and_stuns_first_champion() {
        let (mut g, p) = gravel_at_open_point();
        assert_eq!(def(&g, Slot::E).range, 450.0);
        let AbilityEffect::Charge(e) = def(&g, Slot::E).effect else {
            panic!("Gravel's E is Charge");
        };
        assert_eq!(e.stun_secs, 0.75);
        let me = g.champion_id(GRAVEL);
        let ad = g.champion(GRAVEL).stats.ad;
        let minion = spawn_dummy(&mut g, Some(Team::Red), p + east(100.0), 1000.0);
        place(&mut g, Seat(1), p + east(170.0));
        place(&mut g, RED_VESPER, p + east(300.0));
        place(&mut g, RED_QUILL, p + east(400.0));
        let full = [Seat(1), RED_VESPER, RED_QUILL].map(|s| g.champion(s).hp);
        let hit = physical(&g, RED_VESPER, e.damage[0] + e.ad_ratio * ad);
        issue_cast(&mut g, GRAVEL, Slot::E, CastTarget::Point(p + east(450.0))).unwrap();
        let contact = finish_dash(&mut g, me);
        // Stops where his body first touches Red Vesper, passing the minion and the ally.
        let r = g.balance().combat.champion_radius;
        assert_close(
            g.champion(GRAVEL).pos.distance(p + east(300.0 - 2.0 * r)),
            0.0,
        );
        assert_eq!(hp(&g, minion), 1000.0);
        assert_eq!(g.champion(Seat(1)).hp, full[0]);
        let v = g.champion(RED_VESPER);
        assert_close(v.hp, full[1] - hit);
        let stun = Status {
            kind: StatusKind::Stun,
            expires_at: contact + 1 + secs(0.75),
            source: Some(me),
        };
        assert_eq!(v.statuses, vec![stun]);
        assert_eq!(g.champion(RED_QUILL).hp, full[2]);
        assert!(!g.champion(RED_QUILL).is_stunned());

        // With no champion in the way it runs up to its range and stops.
        let (mut g, p) = gravel_at_open_point();
        issue_cast(&mut g, GRAVEL, Slot::E, CastTarget::Point(p + east(1000.0))).unwrap();
        finish_dash(&mut g, me);
        assert_eq!(g.champion(GRAVEL).pos, p + east(450.0));
    }

    #[test]
    fn landslide_stuns_in_radius_after_delay() {
        let (mut g, p) = gravel_at_open_point();
        let AbilityEffect::Landslide(r) = def(&g, Slot::R).effect else {
            panic!("Gravel's R is Landslide");
        };
        assert_eq!((r.radius, r.delay_secs, r.stun_secs), (350.0, 0.5, 1.0));
        let me = g.champion_id(GRAVEL);
        let ad = g.champion(GRAVEL).stats.ad;
        // Gravel walks 100 east during the delay; what counts is where he stands when
        // it lands, so `left_behind` (in reach when cast) is spared. The reach is edge
        // to edge: `ahead` is exactly at it from where he lands, `beyond` 1 past it.
        let combat = &g.balance().combat;
        let reach = r.radius + combat.champion_radius + combat.minion_radius;
        let lands_at = p + east(100.0);
        let ahead = spawn_dummy(&mut g, Some(Team::Red), lands_at + east(reach), 1000.0);
        let beyond_at = lands_at - Vec2::new(0.0, reach + 1.0);
        let beyond = spawn_dummy(&mut g, Some(Team::Red), beyond_at, 1000.0);
        let left_behind = spawn_dummy(&mut g, Some(Team::Red), p - east(reach), 1000.0);
        let ally = spawn_dummy(&mut g, Some(Team::Blue), p + east(50.0), 1000.0);
        place(&mut g, RED_VESPER, p + Vec2::new(100.0, 300.0));
        hold_fire(&mut g, RED_VESPER);
        let full = g.champion(RED_VESPER).hp;
        issue_cast(&mut g, GRAVEL, Slot::R, CastTarget::None).unwrap();
        let walk = StandingOrder::MoveTo(lands_at);
        g.issue(GRAVEL, Command::Order(walk)).unwrap();
        let lands = g.tick + secs(0.5);
        g.advance(secs(0.5));
        assert_eq!(g.tick, lands);
        assert_eq!(g.champion(GRAVEL).pos, lands_at);
        assert_eq!(hp(&g, ahead), 1000.0);
        assert!(!g.unit(ahead).unwrap().is_stunned());
        g.tick();
        let damage = r.damage[0] + r.ad_ratio * ad;
        let stun = Status {
            kind: StatusKind::Stun,
            expires_at: lands + 1 + secs(1.0),
            source: Some(me),
        };
        let t = g.unit(ahead).unwrap();
        assert_close(t.hp, 1000.0 - damage);
        assert_eq!(t.statuses, vec![stun]);
        let hit = physical(&g, RED_VESPER, damage);
        let v = g.champion(RED_VESPER);
        assert_close(v.hp, full - hit);
        assert_eq!(v.statuses, vec![stun]);
        let spared = [left_behind, beyond, ally].map(|d| hp(&g, d));
        assert_eq!(spared, [1000.0; 3]);
        assert!(g.zones.is_empty());
    }
}
