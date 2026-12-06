//! Vesper, the mid lane mage (spec section 6.7). Blink (E) has no numbers beyond
//! its `AbilityDef`.

use crate::abilities::{self, AbilityDef, PendingCast};
use crate::combat::{OnHit, Projectile, ProjectileKind};
use crate::effects::{Area, Effect, LineHits, Zone, ZoneEffect};
use crate::game::Game;
use crate::math::Vec2;
use crate::stats::DamageType;
use crate::types::{Team, secs};
use crate::unit::{StatusKind, Unit};

/// Q: a line skillshot flying the ability's range; the first enemy hit takes magic damage.
#[derive(Clone, Debug, PartialEq)]
pub struct ArcBolt {
    /// By rank.
    pub damage: [f32; 5],
    pub ap_ratio: f32,
    pub speed: f32,
    pub width: f32,
}

/// W: a circle at a point that, after a delay, deals magic damage and stuns.
#[derive(Clone, Debug, PartialEq)]
pub struct GravityWell {
    /// By rank.
    pub damage: [f32; 5],
    pub ap_ratio: f32,
    pub radius: f32,
    pub delay_secs: f32,
    pub stun_secs: f32,
}

/// R: a circle at a point dealing magic damage in equal pulses, the first at once.
#[derive(Clone, Debug, PartialEq)]
pub struct Starfall {
    /// Total over all pulses, by rank.
    pub damage: [f32; 3],
    pub ap_ratio: f32,
    pub radius: f32,
    pub duration_secs: f32,
    pub pulses: u32,
}

/// The caster, its team, and where a resolving cast is aimed (see
/// `abilities::cast_point`).
fn caster_and_point<'a>(game: &'a Game, cast: &PendingCast) -> Option<(&'a Unit, Team, Vec2)> {
    let u = game.unit(cast.caster)?;
    Some((u, u.team?, abilities::cast_point(game, cast.target)?))
}

/// Fires the bolt from Vesper toward the target point. A point on Vesper herself
/// gives no direction, so nothing is fired.
pub(crate) fn arc_bolt(
    game: &Game,
    cast: &PendingCast,
    def: &AbilityDef,
    p: &ArcBolt,
    out: &mut Vec<Effect>,
) {
    let Some((u, team, aim)) = caster_and_point(game, cast) else {
        return;
    };
    let dir = (aim - u.pos).normalized();
    if dir == Vec2::ZERO {
        return;
    }
    out.push(Effect::Projectile(Projectile {
        owner: u.id,
        team,
        pos: u.pos,
        speed: p.speed,
        kind: ProjectileKind::Line {
            dir,
            remaining: def.range,
            width: p.width,
            hits: LineHits::FirstEnemy,
            damage: p.damage[cast.rank_index()] + p.ap_ratio * u.stats.ap,
            dtype: DamageType::Magic,
            on_hit: OnHit::None,
        },
    }));
}

/// Places the well; it detonates once, `delay_secs` later.
pub(crate) fn gravity_well(
    game: &Game,
    cast: &PendingCast,
    p: &GravityWell,
    out: &mut Vec<Effect>,
) {
    let Some((u, team, center)) = caster_and_point(game, cast) else {
        return;
    };
    let start = game.tick + secs(p.delay_secs);
    out.push(Effect::Zone(Zone {
        team,
        area: Area::Circle {
            center,
            radius: p.radius,
        },
        starts_at: start,
        ends_at: start + 1,
        pulse_every: 1,
        next_pulse: start,
        effect: ZoneEffect::Damage {
            amount: p.damage[cast.rank_index()] + p.ap_ratio * u.stats.ap,
            dtype: DamageType::Magic,
            on_hit: OnHit::Status {
                kind: StatusKind::Stun,
                secs: p.stun_secs,
            },
        },
        source: u.id,
    }));
}

/// Teleports Vesper to the target point (already within range); see `effects::teleport`.
pub(crate) fn blink(game: &Game, cast: &PendingCast, out: &mut Vec<Effect>) {
    if let Some(to) = abilities::cast_point(game, cast.target) {
        out.push(Effect::Teleport {
            unit: cast.caster,
            to,
        });
    }
}

/// Places the starfall: `pulses` equal pulses spread over `duration_secs`.
pub(crate) fn starfall(game: &Game, cast: &PendingCast, p: &Starfall, out: &mut Vec<Effect>) {
    let Some((u, team, center)) = caster_and_point(game, cast) else {
        return;
    };
    let pulses = p.pulses.max(1);
    let every = secs(p.duration_secs / pulses as f32).max(1);
    let total = p.damage[cast.rank_index()] + p.ap_ratio * u.stats.ap;
    let now = game.tick;
    out.push(Effect::Zone(Zone {
        team,
        area: Area::Circle {
            center,
            radius: p.radius,
        },
        starts_at: now,
        ends_at: now + pulses * every,
        pulse_every: every,
        next_pulse: now,
        effect: ZoneEffect::Damage {
            amount: total / pulses as f32,
            dtype: DamageType::Magic,
            on_hit: OnHit::None,
        },
        source: u.id,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abilities::{AbilityEffect, Targeting};
    use crate::balance::Balance;
    use crate::champions::ChampionKind;
    use crate::effects::Area;
    use crate::events::Event;
    use crate::game::GameConfig;
    use crate::map::MAP_SIZE;
    use crate::orders::{Action, CastTarget, Command, Reject};
    use crate::testkit::*;
    use crate::types::{Seat, Slot, UnitId};
    use std::sync::Arc;

    const VESPER: Seat = Seat(2);
    const RED_VESPER: Seat = Seat(7);

    fn cast_as(g: &mut Game, seat: Seat, slot: Slot, at: Vec2) -> Result<(), Reject> {
        let target = CastTarget::Point(at);
        g.issue(seat, Command::Act(Action::Cast { slot, target }))
    }

    fn cast(g: &mut Game, slot: Slot, at: Vec2) -> Result<(), Reject> {
        cast_as(g, VESPER, slot, at)
    }

    fn learn_all(g: &mut Game, seat: Seat) {
        let id = g.champion_id(seat);
        g.unit_mut(id).unwrap().champion_mut().unwrap().ranks = [1; 4];
    }

    /// Vesper at rank 1 everywhere, standing at `open_point(0)`; ground east of it is
    /// clear of structures for well over 1,000 units.
    fn vesper_at_open_point() -> (Game, Vec2) {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, VESPER, p);
        learn_all(&mut g, VESPER);
        (g, p)
    }

    fn def(g: &Game, slot: Slot) -> AbilityDef {
        g.balance().champion(ChampionKind::Vesper).abilities[slot.index()].clone()
    }

    fn hp(g: &Game, id: UnitId) -> f32 {
        g.unit(id).unwrap().hp
    }

    fn east(d: f32) -> Vec2 {
        Vec2::new(d, 0.0)
    }

    fn center(z: &Zone) -> Vec2 {
        match z.area {
            Area::Circle { center, .. } => center,
            Area::Rect { .. } => panic!("Vesper's zones are circles"),
        }
    }

    #[test]
    fn arc_bolt_hits_first_enemy_in_line() {
        let (mut g, p) = vesper_at_open_point();
        let minion = spawn_dummy(&mut g, Some(Team::Red), p + east(400.0), 1000.0);
        place(&mut g, RED_VESPER, p + east(800.0));
        let champ = g.champion_id(RED_VESPER);
        let full = hp(&g, champ);
        cast(&mut g, Slot::Q, p + east(1000.0)).unwrap();
        run_secs(&mut g, 1.0);
        let AbilityEffect::ArcBolt(q) = def(&g, Slot::Q).effect else {
            panic!("Vesper's Q is Arc Bolt");
        };
        assert_eq!(hp(&g, minion), 1000.0 - q.damage[0]);
        assert_eq!(hp(&g, champ), full);
        assert!(g.projectiles.is_empty());
    }

    #[test]
    fn arc_bolt_expires_at_range() {
        let (mut g, p) = vesper_at_open_point();
        assert_eq!(def(&g, Slot::Q).range, 1000.0);
        let target = spawn_dummy(&mut g, Some(Team::Red), p + east(1200.0), 1000.0);
        cast(&mut g, Slot::Q, p + east(1000.0)).unwrap();
        g.tick();
        assert_eq!(g.projectiles.len(), 1);
        run_secs(&mut g, 2.0);
        assert_eq!(hp(&g, target), 1000.0);
        assert!(g.projectiles.is_empty());
    }

    #[test]
    fn gravity_well_stuns_after_delay() {
        let (mut g, p) = vesper_at_open_point();
        let at = p + east(500.0);
        let target = spawn_dummy(&mut g, Some(Team::Red), at, 1000.0);
        let AbilityEffect::GravityWell(w) = def(&g, Slot::W).effect else {
            panic!("Vesper's W is Gravity Well");
        };
        cast(&mut g, Slot::W, at).unwrap();
        let detonation = g.tick + secs(w.delay_secs);
        g.advance(secs(0.75));
        assert_eq!(g.tick, detonation);
        assert_eq!(hp(&g, target), 1000.0);
        assert!(!g.unit(target).unwrap().is_stunned());
        run_secs(&mut g, 0.25);
        let t = g.unit(target).unwrap();
        assert_eq!(t.hp, 1000.0 - w.damage[0]);
        assert!(t.is_stunned());
        // Stunned for the full second after the detonation tick, then free.
        g.advance(detonation + 1 + secs(w.stun_secs) - g.tick);
        assert!(g.unit(target).unwrap().is_stunned());
        g.tick();
        assert!(!g.unit(target).unwrap().is_stunned());
    }

    #[test]
    fn blink_limits_and_walls() {
        let (mut g, p) = vesper_at_open_point();
        assert_eq!(def(&g, Slot::E).range, 400.0);
        cast(&mut g, Slot::E, p + east(1000.0)).unwrap();
        g.tick();
        assert_eq!(g.champion(VESPER).pos, p + east(400.0));

        // West of a wall block in Blue's west jungle that spans x 2450 to 3150.
        let mut g = sandbox();
        learn_all(&mut g, VESPER);
        let west = Vec2::new(2150.0, 5800.0);
        let into_wall = west + east(400.0);
        assert!(g.map.grid.is_walkable(west) && !g.map.grid.is_walkable(into_wall));
        place(&mut g, VESPER, west);
        cast(&mut g, Slot::E, into_wall).unwrap();
        g.tick();
        let landed = g.champion(VESPER).pos;
        assert!(g.map.grid.is_walkable(landed), "{landed:?}");
        assert!(landed.x > west.x + 200.0 && landed.x < 2450.0, "{landed:?}");
    }

    #[test]
    fn starfall_pulses_over_two_seconds() {
        let (mut g, p) = vesper_at_open_point();
        let at = p + east(600.0);
        let target = spawn_dummy(&mut g, Some(Team::Red), at, 10_000.0);
        let AbilityEffect::Starfall(r) = def(&g, Slot::R).effect else {
            panic!("Vesper's R is Starfall");
        };
        cast(&mut g, Slot::R, at).unwrap();
        let mut pulses = 0;
        let mut last = hp(&g, target);
        for _ in 0..secs(r.duration_secs) {
            g.tick();
            if hp(&g, target) < last {
                pulses += 1;
                last = hp(&g, target);
            }
        }
        assert_eq!(pulses, r.pulses);
        assert!(pulses > 1);
        assert_eq!(hp(&g, target), 10_000.0 - r.damage[0]);
        run_secs(&mut g, 1.0);
        assert_eq!(hp(&g, target), 10_000.0 - r.damage[0]);
        assert!(g.zones.is_empty());
    }

    #[test]
    fn ground_cast_clamped_to_range_and_map() {
        let (mut g, p) = vesper_at_open_point();
        assert_eq!(def(&g, Slot::W).range, 850.0);
        cast(&mut g, Slot::W, p + east(5000.0)).unwrap();
        g.tick();
        assert_eq!(center(&g.zones[0]), p + east(850.0));

        let mut g = sandbox();
        learn_all(&mut g, VESPER);
        place(&mut g, VESPER, Vec2::new(200.0, 200.0));
        let off_map = Vec2::new(-100.0, -100.0);
        for slot in [Slot::Q, Slot::W, Slot::E, Slot::R] {
            cast(&mut g, slot, off_map).unwrap();
        }
        g.tick();
        for z in &g.zones {
            assert_eq!(center(z), Vec2::ZERO);
        }
        assert_eq!(g.zones.len(), 2);
        run_secs(&mut g, 3.0);
        let pos = g.champion(VESPER).pos;
        assert!((0.0..=MAP_SIZE).contains(&pos.x) && (0.0..=MAP_SIZE).contains(&pos.y));
    }

    #[test]
    fn blink_and_bolt_in_one_tick_resolve_from_the_same_state() {
        for blink_first in [true, false] {
            let (mut g, p) = vesper_at_open_point();
            let near = spawn_dummy(&mut g, Some(Team::Red), p + east(300.0), 1000.0);
            let casts = [(Slot::E, p + east(400.0)), (Slot::Q, p + east(1000.0))];
            let order = if blink_first { [0, 1] } else { [1, 0] };
            for i in order {
                cast(&mut g, casts[i].0, casts[i].1).unwrap();
            }
            run_secs(&mut g, 1.0);
            // The bolt flies from where Vesper stood as the casts resolved; she lands after.
            let AbilityEffect::ArcBolt(q) = def(&g, Slot::Q).effect else {
                panic!("Vesper's Q is Arc Bolt");
            };
            assert_eq!(
                hp(&g, near),
                1000.0 - q.damage[0],
                "blink first: {blink_first}"
            );
            assert_eq!(g.champion(VESPER).pos, p + east(400.0));
        }
    }

    #[test]
    fn enemy_targeted_cast_and_blink_agree_in_both_orders() {
        for blue_first in [true, false] {
            let mut b = Balance::default();
            let w = &mut b.champions[ChampionKind::Vesper.index()].abilities[Slot::W.index()];
            w.targeting = Targeting::EnemyUnit;
            let mut g = Game::new(GameConfig {
                balance: Arc::new(b),
                ..GameConfig::sandbox(0)
            });
            let p = open_point(0);
            for (seat, at) in [(VESPER, p), (RED_VESPER, p + east(600.0))] {
                place(&mut g, seat, at);
                learn_all(&mut g, seat);
            }
            let red = g.champion_id(RED_VESPER);
            let full = hp(&g, red);
            // Inside the well wherever it lands if aimed where Red Vesper starts.
            let bystander =
                spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(600.0, 100.0), 1000.0);
            let well = (VESPER, Slot::W, CastTarget::Unit(red));
            let blink = (RED_VESPER, Slot::E, CastTarget::Point(p + east(1000.0)));
            let order = if blue_first {
                [well, blink]
            } else {
                [blink, well]
            };
            for (seat, slot, target) in order {
                g.issue(seat, Command::Act(Action::Cast { slot, target }))
                    .unwrap();
            }
            run_secs(&mut g, 1.5);
            // The well is aimed where Red Vesper stood as the casts resolved; her
            // blink lands only after every cast has read that state.
            assert_eq!(g.champion(RED_VESPER).pos, p + east(1000.0));
            assert_eq!(hp(&g, red), full, "blue first: {blue_first}");
            assert!(hp(&g, bystander) < 1000.0, "blue first: {blue_first}");
        }
    }

    #[test]
    fn arc_bolts_trade_regardless_of_issue_order() {
        for blue_first in [true, false] {
            let (mut g, p) = vesper_at_open_point();
            place(&mut g, RED_VESPER, p + east(600.0));
            learn_all(&mut g, RED_VESPER);
            for s in [VESPER, RED_VESPER] {
                let id = g.champion_id(s);
                g.unit_mut(id).unwrap().hp = 10.0;
            }
            let shots = [(VESPER, p + east(600.0)), (RED_VESPER, p)];
            let order = if blue_first { [0, 1] } else { [1, 0] };
            for i in order {
                cast_as(&mut g, shots[i].0, Slot::Q, shots[i].1).unwrap();
            }
            run_secs(&mut g, 1.0);
            for (victim, killer) in [(VESPER, RED_VESPER), (RED_VESPER, VESPER)] {
                assert!(!g.champion(victim).alive, "blue first: {blue_first}");
                assert!(g.events.iter().any(|(_, e)| matches!(
                    e,
                    Event::ChampionKilled { victim: v, killer: Some(k), .. } if *v == victim && *k == killer
                )));
            }
        }
    }
}
