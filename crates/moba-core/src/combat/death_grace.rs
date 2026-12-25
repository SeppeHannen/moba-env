//! A narrow last-hit window for screen-controlled matches.

use super::{Hit, OnHit, damage_after_mods};
use crate::game::Game;
use crate::types::UnitId;
use crate::unit::UnitKind;

const LOW_HEALTH_FRACTION: f32 = 0.0035;
const MAX_HIT: f32 = 190.0;

/// Inspect health before simultaneous hits land. Mixed batches resolve normally,
/// preserving champion priority and avoiding any dependence on attacker order.
pub(super) fn candidates(game: &Game, hits: &[Hit]) -> Vec<UnitId> {
    let mut eligible = Vec::new();
    if !game.config.player_controls {
        return eligible;
    }
    for hit in hits {
        if hit.on_hit != OnHit::MinionDeathGrace {
            continue;
        }
        let Some(target) = game.unit(hit.target) else {
            continue;
        };
        if !matches!(target.kind, UnitKind::Minion(_))
            || target.hp <= 0.0
            || target.hp >= LOW_HEALTH_FRACTION * target.stats.max_hp
            || game.minion_death_grace.contains(&target.id)
            || eligible.contains(&target.id)
        {
            continue;
        }
        let mut incoming = hits.iter().filter(|h| h.target == target.id);
        if incoming.all(|h| {
            h.on_hit == OnHit::MinionDeathGrace
                && damage_after_mods(game, None, game.unit(h.source), target, h.damage, h.dtype)
                    <= MAX_HIT
        }) {
            eligible.push(target.id);
        }
    }
    eligible
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::{Projectile, ProjectileKind};
    use crate::practice::Event;
    use crate::stats::DamageType;
    use crate::testkit::{open_point, sandbox, spawn_dummy};
    use crate::types::{Lane, Seat, Team};
    use crate::unit::{MinionKind, MinionState};

    const PLAYER: Seat = Seat(2);

    /// Finish a blue melee swing on the next step against an injured red minion.
    fn lane(health: f32, damage: f32) -> (Game, UnitId, UnitId) {
        let mut game = sandbox();
        game.config.player_controls = true;
        game.start_drill(PLAYER, Lane::Mid);
        let point = open_point(0);
        let target = spawn_dummy(&mut game, Some(Team::Red), point, 1000.);
        game.unit_mut(target).unwrap().hp = health;
        let attacker = spawn_dummy(&mut game, Some(Team::Blue), point, 480.);
        let unit = game.unit_mut(attacker).unwrap();
        unit.base.ad = damage;
        unit.attack.target = Some(target);
        unit.attack.windup_done_at = Some(1);
        (game, attacker, target)
    }

    /// Launch a real homing attack that advances 50 units each tick.
    fn fire(game: &mut Game, target: UnitId, distance: f32) {
        let mut pos = game.unit(target).unwrap().pos;
        pos.x += distance;
        game.projectiles.push(Projectile {
            owner: game.champion_id(PLAYER),
            team: Team::Blue,
            pos,
            speed: 1000.,
            kind: ProjectileKind::Homing {
                target,
                damage: 52.,
                dtype: DamageType::Physical,
                on_hit: OnHit::None,
            },
        });
    }

    /// The champion takes the award on simultaneous or next-tick contact only.
    #[test]
    fn projectile_deadline_and_single_award() {
        for (distance, death, secured) in [(50., 1, true), (100., 2, true), (150., 2, false)] {
            let (mut game, _, target) = lane(1.5, 12.);
            fire(&mut game, target, distance);
            game.advance(death);
            assert!(game.unit(target).is_none());
            let awards: Vec<_> = game
                .drill()
                .unwrap()
                .events
                .iter()
                .filter_map(|fact| {
                    if let Event::Death { killer, gold } = fact.event {
                        Some((killer, gold))
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(
                awards,
                [if secured {
                    ("player", 26.)
                } else {
                    ("minion", 0.)
                }]
            );
            game.advance(3);
            assert_eq!(
                game.champion_state(PLAYER).log.minion_kills,
                u16::from(secured)
            );
        }
    }

    /// Exactly 0.35 percent is outside grace. Exactly 190 damage is allowed.
    #[test]
    fn eligibility_limits_and_nonrenewal() {
        for (health, damage, survives) in [
            (3.5, 12., false),
            (3.49, 190., true),
            (0.2, 191., false),
            (0.2, 12., true),
        ] {
            let (mut game, attacker, target) = lane(health, damage);
            game.tick();
            assert_eq!(game.unit(target).map(|u| u.hp), survives.then_some(1.));
            if survives {
                let mut control = game.clone();
                control.minion_death_grace.clear();
                assert_ne!(control.state_hash(), game.state_hash());
                let attack = &mut game.unit_mut(attacker).unwrap().attack;
                attack.target = Some(target);
                attack.windup_done_at = Some(2);
                game.tick();
                assert!(game.unit(target).is_none());
            }
        }
    }

    /// Two hits cannot manufacture grace by crossing the low health threshold mid-batch.
    #[test]
    fn simultaneous_hits_use_starting_health() {
        for (health, expected) in [(4., None), (3., Some(1.))] {
            let (mut game, attacker, target) = lane(health, 2.);
            let other = spawn_dummy(&mut game, Some(Team::Blue), open_point(0), 480.);
            let attack = game.unit(attacker).unwrap().attack;
            let unit = game.unit_mut(other).unwrap();
            unit.base.ad = 2.;
            unit.attack = attack;
            game.tick();
            assert_eq!(game.unit(target).map(|u| u.hp), expected);
        }
    }

    /// An ordinary nonlethal trade must not start a timer. Scripted rules never defer.
    #[test]
    fn normal_damage_and_scripted_matches() {
        let (mut game, _, target) = lane(3., 1.);
        game.advance(2);
        assert_eq!(game.unit(target).unwrap().hp, 2.);
        let (mut game, _, target) = lane(1., 12.);
        game.config.player_controls = false;
        game.drill = None;
        game.tick();
        assert!(game.unit(target).is_none());
    }

    /// A caster bolt retains its effect after the firing minion leaves the map.
    #[test]
    fn caster_can_die_before_impact() {
        let (mut game, attacker, target) = lane(1., 24.);
        let caster = game.unit_mut(attacker).unwrap();
        caster.kind = UnitKind::Minion(MinionState::new(MinionKind::Caster, Lane::Mid));
        game.tick();
        assert_eq!(game.projectiles.len(), 1);
        game.units.retain(|u| u.id != attacker);
        game.tick();
        assert_eq!(game.minion_death_grace, [target]);
        game.tick();
        assert!(game.unit(target).is_none());
    }
}
