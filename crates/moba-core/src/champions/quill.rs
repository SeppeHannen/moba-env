//! Quill, the bot lane marksman (spec section 6.7).

use super::caster_and_direction;
use crate::abilities::{AbilityDef, PendingCast, SpellAmount};
use crate::combat::{OnHit, Projectile, ProjectileKind};
use crate::effects::{Area, Dash, DashDest, Effect, LineHits, Zone, ZoneEffect};
use crate::game::Game;
use crate::stats::{DamageType, StatMods, Stats};
use crate::unit::StatusKind;

/// Q: physical damage to every enemy in a rectangle running from Quill toward the
/// target point, as long as the ability's range.
#[derive(Clone, Debug, PartialEq)]
pub struct Volley {
    /// By rank.
    pub damage: [f32; 5],
    pub ad_ratio: f32,
    pub width: f32,
}

impl Volley {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount::physical(self.damage[index], self.ad_ratio, stats)
    }
}

/// W: bonus attack speed for a while.
#[derive(Clone, Debug, PartialEq)]
pub struct Focus {
    /// A fraction: `0.4` is +40%.
    pub attack_speed_pct: f32,
    pub duration_secs: f32,
}

/// E: a dash of the ability's range toward the target point.
#[derive(Clone, Debug, PartialEq)]
pub struct Tumble {
    pub speed: f32,
}

/// R: a line skillshot flying the ability's range that passes through everything
/// but enemy champions; the first one hit takes heavy physical damage.
#[derive(Clone, Debug, PartialEq)]
pub struct Longshot {
    /// By rank.
    pub damage: [f32; 3],
    pub ad_ratio: f32,
    pub speed: f32,
    pub width: f32,
}

impl Longshot {
    /// Return the raw amount for this rank and caster.
    pub(crate) fn amount(&self, index: usize, stats: &Stats) -> SpellAmount {
        SpellAmount::physical(self.damage[index], self.ad_ratio, stats)
    }
}

/// A single pulse over the rectangle. A point on Quill herself is rejected when the
/// cast is issued; one that still gives no direction does nothing.
pub(crate) fn volley(
    game: &Game,
    cast: &PendingCast,
    def: &AbilityDef,
    p: &Volley,
    out: &mut Vec<Effect>,
) {
    let Some((u, team, dir)) = caster_and_direction(game, cast) else {
        return;
    };
    let now = game.tick;
    out.push(Effect::Zone(Zone {
        cast: Some(cast.origin()),
        team,
        area: Area::Rect {
            from: u.pos,
            dir,
            length: def.range,
            width: p.width,
        },
        starts_at: now,
        ends_at: now + 1,
        pulse_every: 1,
        next_pulse: now,
        effect: ZoneEffect::Damage {
            amount: p.amount(cast.rank_index(), &u.stats).total,
            dtype: DamageType::Physical,
            on_hit: OnHit::None,
        },
        source: u.id,
        follows_source: false,
    }));
}

/// Raises Quill's attack speed.
pub(crate) fn focus(game: &Game, cast: &PendingCast, p: &Focus, out: &mut Vec<Effect>) {
    let Some(u) = game.unit(cast.caster) else {
        return;
    };
    let faster = StatMods {
        attack_speed_pct: p.attack_speed_pct,
        ..StatMods::default()
    };
    out.push(Effect::Status {
        target: u.id,
        kind: StatusKind::Mods(faster),
        secs: p.duration_secs,
        source: Some(u.id),
    });
}

/// Dashes Quill the ability's range toward the target point, stopping short of walls.
pub(crate) fn tumble(
    game: &Game,
    cast: &PendingCast,
    def: &AbilityDef,
    p: &Tumble,
    out: &mut Vec<Effect>,
) {
    let Some((u, _, dir)) = caster_and_direction(game, cast) else {
        return;
    };
    out.push(Effect::Dash {
        unit: u.id,
        dash: Dash {
            dest: DashDest::Point {
                to: u.pos + dir * def.range,
                stop_at: None,
            },
            speed: p.speed,
            strike: None,
        },
    });
}

/// Fires the arrow from Quill toward the target point.
pub(crate) fn longshot(
    game: &Game,
    cast: &PendingCast,
    def: &AbilityDef,
    p: &Longshot,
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
            hits: LineHits::FirstEnemyChampion,
            damage: p.amount(cast.rank_index(), &u.stats).total,
            dtype: DamageType::Physical,
            on_hit: OnHit::None,
        },
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abilities::AbilityEffect;
    use crate::champions::ChampionKind;
    use crate::math::Vec2;
    use crate::orders::CastTarget;
    use crate::stats::{DamageType, mitigate};
    use crate::testkit::*;
    use crate::types::{Seat, Slot, Team, secs};

    const QUILL: Seat = Seat(3);
    const RED_VESPER: Seat = Seat(7);

    /// Quill at rank 1 everywhere, standing at `open_point(0)`; the ground east of it
    /// is clear of structures for well over 2,000 units.
    fn quill_at_open_point() -> (Game, Vec2) {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, QUILL, p);
        learn_all(&mut g, QUILL);
        (g, p)
    }

    fn def(g: &Game, slot: Slot) -> AbilityDef {
        g.balance().champion(ChampionKind::Quill).abilities[slot.index()].clone()
    }

    fn physical(g: &Game, seat: Seat, amount: f32) -> f32 {
        let s = g.champion(seat).stats;
        mitigate(amount, DamageType::Physical, s.armor, s.mr)
    }

    #[test]
    fn volley_hits_everyone_in_rectangle_only() {
        let (mut g, p) = quill_at_open_point();
        let AbilityEffect::Volley(q) = def(&g, Slot::Q).effect else {
            panic!("Quill's Q is Volley");
        };
        assert_eq!((def(&g, Slot::Q).range, q.width), (600.0, 250.0));
        let ad = g.champion(QUILL).stats.ad;
        let r = g.balance().combat.minion_radius;
        let at = |along: f32, across: f32| p + Vec2::new(along, across);
        let inside = [
            at(300.0, 0.0),
            at(599.5 + r, 0.0),
            at(300.0, 124.5 + r),
            at(300.0, -124.5 - r),
            at(0.5 - r, 0.0),
        ];
        let outside = [
            at(600.5 + r, 0.0),
            at(300.0, 125.5 + r),
            at(-0.5 - r, 0.0),
            at(-300.0, 0.0),
        ];
        let red = |g: &mut Game, pos: Vec2| spawn_dummy(g, Some(Team::Red), pos, 1000.0);
        let inside = inside.map(|pos| red(&mut g, pos));
        let outside = outside.map(|pos| red(&mut g, pos));
        let ally = spawn_dummy(&mut g, Some(Team::Blue), at(200.0, 0.0), 1000.0);
        place(&mut g, RED_VESPER, at(450.0, 60.0));
        let full = g.champion(RED_VESPER).hp;
        // The rectangle has its full length however near the point it is aimed at.
        issue_cast(&mut g, QUILL, Slot::Q, CastTarget::Point(at(100.0, 0.0))).unwrap();
        g.tick();
        let damage = q.damage[0] + q.ad_ratio * ad;
        for d in inside {
            assert_close(hp(&g, d), 1000.0 - damage);
        }
        assert_eq!(outside.map(|d| hp(&g, d)), [1000.0; 4]);
        assert_eq!(hp(&g, ally), 1000.0);
        let hit = physical(&g, RED_VESPER, damage);
        assert_close(g.champion(RED_VESPER).hp, full - hit);
        assert!(g.zones.is_empty());
    }

    #[test]
    fn focus_raises_attack_speed_40pct_for_4s() {
        let (mut g, _) = quill_at_open_point();
        let AbilityEffect::Focus(w) = def(&g, Slot::W).effect else {
            panic!("Quill's W is Focus");
        };
        assert_eq!((w.attack_speed_pct, w.duration_secs), (0.4, 4.0));
        let speed = g.champion(QUILL).stats.attack_speed;
        issue_cast(&mut g, QUILL, Slot::W, CastTarget::None).unwrap();
        g.tick();
        assert_close(g.champion(QUILL).stats.attack_speed, speed * 1.4);
        g.advance(secs(4.0) - 1);
        assert_close(g.champion(QUILL).stats.attack_speed, speed * 1.4);
        g.tick();
        assert_eq!(g.champion(QUILL).stats.attack_speed, speed);
    }

    #[test]
    fn tumble_dashes_300() {
        let (mut g, p) = quill_at_open_point();
        assert_eq!(def(&g, Slot::E).range, 300.0);
        let me = g.champion_id(QUILL);
        // Aimed short of 300 or far beyond it, Tumble covers 300.
        issue_cast(&mut g, QUILL, Slot::E, CastTarget::Point(p + east(100.0))).unwrap();
        finish_dash(&mut g, me);
        let from = p + east(300.0);
        assert_eq!(g.champion(QUILL).pos, from);
        g.unit_mut(me).unwrap().champion_mut().unwrap().ready_at = [0; 4];
        let north = Vec2::new(0.0, 1.0);
        issue_cast(
            &mut g,
            QUILL,
            Slot::E,
            CastTarget::Point(from + north * 2000.0),
        )
        .unwrap();
        finish_dash(&mut g, me);
        assert_eq!(g.champion(QUILL).pos, from + north * 300.0);
    }

    /// Volley's rectangle and Tumble's dash are as long as the abilities' ranges, so a
    /// Balance that changes a range changes the ability itself, not only where it may
    /// be aimed.
    #[test]
    fn volley_and_tumble_reach_their_ability_ranges() {
        let mut b = crate::balance::Balance::default();
        let quill = &mut b.champions[ChampionKind::Quill.index()].abilities;
        quill[Slot::Q.index()].range = 800.0;
        quill[Slot::E.index()].range = 450.0;
        let mut g = Game::new(crate::game::GameConfig {
            balance: std::sync::Arc::new(b),
            ..crate::game::GameConfig::sandbox(0)
        });
        let p = open_point(0);
        place(&mut g, QUILL, p);
        learn_all(&mut g, QUILL);
        hold_fire(&mut g, QUILL);
        let far = spawn_dummy(&mut g, Some(Team::Red), p + east(750.0), 1000.0);
        issue_cast(&mut g, QUILL, Slot::Q, CastTarget::Point(p + east(100.0))).unwrap();
        g.tick();
        assert!(hp(&g, far) < 1000.0, "Volley reaches 800");
        let me = g.champion_id(QUILL);
        let north = Vec2::new(0.0, 1.0);
        issue_cast(&mut g, QUILL, Slot::E, CastTarget::Point(p + north * 100.0)).unwrap();
        finish_dash(&mut g, me);
        assert_eq!(
            g.champion(QUILL).pos,
            p + north * 450.0,
            "Tumble covers 450"
        );
    }

    #[test]
    fn longshot_passes_minions_hits_champion() {
        let (mut g, p) = quill_at_open_point();
        assert_eq!(def(&g, Slot::R).range, 3000.0);
        let AbilityEffect::Longshot(r) = def(&g, Slot::R).effect else {
            panic!("Quill's R is Longshot");
        };
        assert_eq!((r.width, r.speed), (120.0, 2000.0));
        let ad = g.champion(QUILL).stats.ad;
        let minion = spawn_dummy(&mut g, Some(Team::Red), p + east(300.0), 1000.0);
        let monster = spawn_monster(&mut g, p + east(600.0), 1000.0);
        place(&mut g, Seat(4), p + east(900.0));
        place(&mut g, RED_VESPER, p + east(2000.0));
        place(&mut g, Seat(8), p + east(2300.0));
        for s in [QUILL, Seat(4)] {
            hold_fire(&mut g, s);
        }
        let full = [Seat(4), RED_VESPER, Seat(8)].map(|s| g.champion(s).hp);
        let hit = physical(&g, RED_VESPER, r.damage[0] + r.ad_ratio * ad);
        issue_cast(&mut g, QUILL, Slot::R, CastTarget::Point(p + east(3000.0))).unwrap();
        // Ends on Vesper, about 1 s out, and checked on that tick, before she regenerates.
        g.tick();
        while !g.projectiles.is_empty() && g.tick < secs(1.5) {
            g.tick();
        }
        assert!(g.projectiles.is_empty());
        assert_eq!((hp(&g, minion), hp(&g, monster)), (1000.0, 1000.0));
        assert_eq!(g.champion(Seat(4)).hp, full[0]);
        assert_close(g.champion(RED_VESPER).hp, full[1] - hit);
        assert_eq!(g.champion(Seat(8)).hp, full[2]);
    }
}
