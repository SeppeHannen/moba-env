mod death_grace;

use crate::effects::{self, LineHits};
use crate::game::Game;
use crate::jungle;
use crate::math::Vec2;
use crate::stats::{DamageType, mitigate};
use crate::types::{DT, Team, Tick, UnitId, secs};
use crate::unit::{StatusKind, Unit, UnitKind};
use crate::vision;

#[derive(Clone, Debug, PartialEq)]
pub struct Projectile {
    pub owner: UnitId,
    pub team: Team,
    pub pos: Vec2,
    pub speed: f32,
    pub kind: ProjectileKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProjectileKind {
    /// Follows its target and hits it on arrival; fizzles if the target dies first.
    Homing {
        target: UnitId,
        damage: f32,
        dtype: DamageType,
        on_hit: OnHit,
    },
    /// Flies straight along `dir` (a unit vector) and strikes the first unit `hits`
    /// allows that it touches (see `effects::line_contact`); gone once it has flown
    /// `remaining` more units. Passes over walls.
    Line {
        cast: Option<crate::abilities::CastOrigin>,
        dir: Vec2,
        remaining: f32,
        width: f32,
        hits: LineHits,
        damage: f32,
        dtype: DamageType,
        on_hit: OnHit,
    },
}

/// Extra effects applied when an attack, projectile, zone pulse, or dash hits.
#[derive(Clone, Debug, PartialEq)]
pub enum OnHit {
    None,
    /// Carry eligibility with a minion attack even if its owner dies during flight.
    MinionDeathGrace,
    /// Gives the target a status for `secs` seconds, counted from the next tick.
    Status {
        kind: StatusKind,
        secs: f32,
    },
    /// Heals the hit's source by `base`, or by `champion_or_monster` when the unit
    /// hit is a champion or monster. Lands before any of the phase's damage.
    HealSource {
        base: f32,
        champion_or_monster: f32,
    },
    /// Gives the target each status for its seconds, timed like `Status`.
    Statuses(Vec<(StatusKind, f32)>),
}

/// Damage, and its on-hit effect, landing in the combat phase.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hit {
    pub cast: Option<crate::abilities::CastOrigin>,
    pub source: UnitId,
    pub target: UnitId,
    pub damage: f32,
    pub dtype: DamageType,
    pub on_hit: OnHit,
}

/// How a unit delivers its basic attack.
struct AttackProfile {
    windup_frac: f32,
    /// `None` for melee attacks, which land at the end of the windup.
    projectile_speed: Option<f32>,
}

/// `None` for units that do not attack.
fn attack_profile(game: &Game, u: &Unit) -> Option<AttackProfile> {
    match &u.kind {
        UnitKind::Champion(c) => {
            let def = game.balance().champion(c.champ);
            Some(AttackProfile {
                windup_frac: def.windup_frac,
                projectile_speed: def.ranged.then_some(def.projectile_speed),
            })
        }
        UnitKind::Minion(m) => {
            let b = &game.balance().minions;
            Some(AttackProfile {
                windup_frac: b.windup_frac,
                projectile_speed: b.projectile[m.kind.index()]
                    .then_some(game.balance().combat.minion_projectile_speed),
            })
        }
        UnitKind::Monster(_) => Some(AttackProfile {
            windup_frac: game.balance().jungle.windup_frac,
            projectile_speed: None,
        }),
        _ => None,
    }
}

/// Starts a basic-attack windup if `attacker` can attack, is ready, and has `target` in range.
/// The windup lasts `windup_frac / attack_speed` seconds and the next attack may start
/// `1 / attack_speed` seconds after this one.
pub(crate) fn begin_attack(game: &mut Game, attacker: UnitId, target: UnitId) -> bool {
    let (Some(a), Some(t)) = (game.unit(attacker), game.unit(target)) else {
        return false;
    };
    let Some(profile) = attack_profile(game, a) else {
        return false;
    };
    let now = game.tick;
    let speed = a.stats.attack_speed;
    let ready = a.can_act()
        && t.alive
        && attacker != target
        && !a.is_stunned()
        && a.dash.is_none()
        && speed > 0.0
        && a.attack.windup_done_at.is_none()
        && now >= a.attack.next_attack_at;
    if !ready || !a.in_range(t, a.stats.attack_range) {
        return false;
    }
    let a = game.unit_mut(attacker).expect("attacker exists");
    a.attack.target = Some(target);
    a.attack.windup_done_at = Some(now.saturating_add(secs(profile.windup_frac / speed)));
    a.attack.next_attack_at = now.saturating_add(secs(1.0 / speed));
    game.note_attack(attacker, target, crate::practice::Event::Windup);
    true
}

/// Combat phase: hits queued by casts and dashes, projectiles in flight, zone
/// pulses, and finished melee windups land; finished ranged windups launch a
/// projectile.
///
/// Everything that lands is decided at the start of the phase: every windup
/// finishing this tick whose attacker can act then, and every unit a projectile or
/// zone strikes, chosen before any damage of the phase is dealt. Hits within the
/// phase are simultaneous, so a unit brought to zero HP this phase still lands its
/// own windup and still stops a line projectile, every hit on a unit the phase
/// brings to zero HP is lethal (`Game::record_kills_together`), and unit id order
/// (Blue before Red) gives no side an edge. Heals from zones and from
/// `OnHit::HealSource` land before any of the damage.
/// Return minions eligible for a one-tick reprieve if this batch kills them.
pub(crate) fn combat_phase(game: &mut Game) -> Vec<UnitId> {
    let landing = take_finished_windups(game);
    let mut hits = std::mem::take(&mut game.pending_hits);
    hits.extend(advance_projectiles(game));
    hits.extend(effects::advance_zones(game));
    hits.extend(land_windups(game, landing));
    for h in &hits {
        heal_source(game, h);
    }
    let grace_candidates = death_grace::candidates(game, &hits);
    let mut spared = Vec::new();
    for h in &hits {
        land_hit(game, h);
        if game.unit(h.target).is_some_and(|t| t.hp > 0.0) {
            spared.push((h.target, Some(h.source)));
        }
    }
    game.record_kills_together(&spared);
    grace_candidates
}

/// Moves every projectile and returns the hits of those that strike this tick;
/// they are removed, as are line projectiles that have flown their full range and
/// homing ones whose target died.
fn advance_projectiles(game: &mut Game) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut kept = Vec::with_capacity(game.projectiles.len());
    for mut p in std::mem::take(&mut game.projectiles) {
        match &mut p.kind {
            ProjectileKind::Homing {
                target,
                damage,
                dtype,
                on_hit,
            } => {
                let Some((pos, radius)) = game
                    .unit(*target)
                    .filter(|t| t.alive)
                    .map(|t| (t.pos, t.radius))
                else {
                    continue;
                };
                let step = p.speed * DT;
                if p.pos.distance(pos) <= step + radius {
                    game.note_attack(p.owner, *target, crate::practice::Event::Contact);
                    game.signal(*target, crate::orders::CastTarget::Unit(p.owner), "impact");
                    hits.push(Hit {
                        cast: None,
                        source: p.owner,
                        target: *target,
                        damage: *damage,
                        dtype: *dtype,
                        on_hit: on_hit.clone(),
                    });
                } else {
                    p.pos = p.pos.move_towards(pos, step);
                    kept.push(p);
                }
            }
            ProjectileKind::Line {
                cast,
                dir,
                remaining,
                width,
                hits: stops_on,
                damage,
                dtype,
                on_hit,
            } => {
                let step = (p.speed * DT).min(*remaining);
                let end = p.pos + *dir * step;
                let struck =
                    effects::line_contact(game, p.owner, p.team, p.pos, end, *width, *stops_on);
                if let Some(target) = struck {
                    game.signal(target, crate::orders::CastTarget::Unit(p.owner), "impact");
                    hits.push(Hit {
                        cast: *cast,
                        source: p.owner,
                        target,
                        damage: *damage,
                        dtype: *dtype,
                        on_hit: on_hit.clone(),
                    });
                    continue;
                }
                *remaining -= step;
                p.pos = end;
                if *remaining > 0.0 && step > 0.0 {
                    kept.push(p);
                }
            }
        }
    }
    game.projectiles = kept;
    hits
}

/// A finished windup that lands this tick, captured at the start of the combat phase.
struct Landing {
    attacker: UnitId,
    target: UnitId,
    team: Option<Team>,
    pos: Vec2,
    damage: f32,
    on_hit: OnHit,
    /// `None` for melee attacks.
    projectile_speed: Option<f32>,
}

/// Clears every windup that finishes this tick and returns those whose attacker can
/// act, each using up its attacker's `EmpoweredAttack` (the strongest, if several)
/// and carrying the burn and slow of a Fury buff.
fn take_finished_windups(game: &mut Game) -> Vec<Landing> {
    let now = game.tick;
    let mut landing = Vec::new();
    for i in 0..game.units.len() {
        let u = &game.units[i];
        let (Some(done), Some(target)) = (u.attack.windup_done_at, u.attack.target) else {
            continue;
        };
        // A windup of `w` ticks started on tick `s` covers ticks `s..s + w` and
        // lands at the end of its last tick.
        if done > now + 1 {
            continue;
        }
        if u.can_act() {
            let (bonus, on_hit) = attack_effects(u);
            let on_hit = match on_hit {
                OnHit::None
                    if game.config.player_controls && matches!(u.kind, UnitKind::Minion(_)) =>
                {
                    OnHit::MinionDeathGrace
                }
                effect => effect,
            };
            landing.push(Landing {
                attacker: u.id,
                target,
                team: u.team,
                pos: u.pos,
                damage: u.stats.ad + bonus,
                on_hit,
                projectile_speed: attack_profile(game, u).and_then(|p| p.projectile_speed),
            });
            if u.statuses
                .iter()
                .any(|s| matches!(s.kind, StatusKind::EmpoweredAttack { .. }))
            {
                game.signal(u.id, crate::orders::CastTarget::Unit(target), "empowered");
                game.units[i]
                    .statuses
                    .retain(|s| !matches!(s.kind, StatusKind::EmpoweredAttack { .. }));
            }
        }
        game.units[i].attack.windup_done_at = None;
    }
    landing
}

/// The bonus damage and on-hit effect of `u`'s basic attack: those of its
/// `EmpoweredAttack` (see `empowerment`), plus the burn and slow of a `FuryBuff`.
fn attack_effects(u: &Unit) -> (f32, OnHit) {
    let (bonus, empowered) = empowerment(u);
    let fury = u.statuses.iter().find_map(|s| match s.kind {
        StatusKind::FuryBuff {
            burn_dps,
            slow,
            secs,
        } => Some((burn_dps, slow, secs)),
        _ => None,
    });
    let Some((dps, slow, secs)) = fury else {
        return (bonus, empowered);
    };
    let mut statuses = vec![
        (StatusKind::Burn { dps }, secs),
        (StatusKind::Slow(slow), secs),
    ];
    if let OnHit::Status { kind, secs } = empowered {
        statuses.push((kind, secs));
    }
    (bonus, OnHit::Statuses(statuses))
}

/// The bonus damage and on-hit effect of `u`'s strongest `EmpoweredAttack`, if any.
fn empowerment(u: &Unit) -> (f32, OnHit) {
    let strongest = u
        .statuses
        .iter()
        .filter_map(|s| match s.kind {
            StatusKind::EmpoweredAttack {
                bonus,
                slow,
                slow_secs,
            } => Some((bonus, slow, slow_secs)),
            _ => None,
        })
        .reduce(|a, b| if b.0 > a.0 { b } else { a });
    match strongest {
        Some((bonus, slow, slow_secs)) if slow > 0.0 => (
            bonus,
            OnHit::Status {
                kind: StatusKind::Slow(slow),
                secs: slow_secs,
            },
        ),
        Some((bonus, ..)) => (bonus, OnHit::None),
        None => (0.0, OnHit::None),
    }
}

/// Ranged windups launch their projectiles; melee ones are returned as hits.
fn land_windups(game: &mut Game, landing: Vec<Landing>) -> Vec<Hit> {
    let mut hits = Vec::new();
    for l in landing {
        if !game.unit(l.target).is_some_and(|t| t.alive) {
            continue;
        }
        game.signal(
            l.attacker,
            crate::orders::CastTarget::Unit(l.target),
            if l.projectile_speed.is_some() {
                "release"
            } else {
                "strike"
            },
        );
        game.note_attack(l.attacker, l.target, crate::practice::Event::Release);
        if l.projectile_speed.is_none() {
            game.note_attack(l.attacker, l.target, crate::practice::Event::Contact);
        }
        match (l.projectile_speed, l.team) {
            (Some(speed), Some(team)) => game.projectiles.push(Projectile {
                owner: l.attacker,
                team,
                pos: l.pos,
                speed,
                kind: ProjectileKind::Homing {
                    target: l.target,
                    damage: l.damage,
                    dtype: DamageType::Physical,
                    on_hit: l.on_hit,
                },
            }),
            _ => hits.push(Hit {
                cast: None,
                source: l.attacker,
                target: l.target,
                damage: l.damage,
                dtype: DamageType::Physical,
                on_hit: l.on_hit,
            }),
        }
    }
    hits
}

/// The heal `OnHit::HealSource` gives the source of `hit`.
fn heal_source(game: &mut Game, hit: &Hit) {
    let OnHit::HealSource {
        base,
        champion_or_monster,
    } = hit.on_hit
    else {
        return;
    };
    let major = game
        .unit(hit.target)
        .is_some_and(|t| matches!(t.kind, UnitKind::Champion(_) | UnitKind::Monster(_)));
    let amount = if major { champion_or_monster } else { base };
    game.heal(hit.source, amount);
}

/// A basic attack, projectile, zone pulse, or dash reaching its target. A status from
/// `on_hit` counts its duration from the next tick, since this tick's actions are over.
/// A ward takes neither damage nor statuses (see `vision::hit_ward`).
fn land_hit(game: &mut Game, hit: &Hit) {
    if game
        .unit(hit.target)
        .is_some_and(|t| matches!(t.kind, UnitKind::Ward(_)))
    {
        vision::hit_ward(game, hit.target, hit.source);
        return;
    }
    let lost = game.apply_damage(hit.target, hit.damage, hit.dtype, Some(hit.source));
    game.note_minion(
        hit.target,
        crate::practice::Event::Damage {
            source: hit.source,
            cast: hit.cast,
            lost,
        },
    );
    let statuses = match &hit.on_hit {
        OnHit::None | OnHit::MinionDeathGrace | OnHit::HealSource { .. } => &[][..],
        OnHit::Status { kind, secs } => &[(*kind, *secs)][..],
        OnHit::Statuses(list) => &list[..],
    };
    for &(kind, duration) in statuses {
        let expires_at = game.tick + 1 + secs(duration);
        effects::push_status(game, hit.target, kind, expires_at, Some(hit.source));
    }
}

/// What `amount` of `kind` damage from `source` comes to on `target` before shields:
/// scaled by the source's `damage_dealt_pct` and the target's `damage_taken_pct`
/// (epic objective bonuses included, see `jungle::objective_mods`), then mitigated
/// by armor or magic resist. `seen_by` is `None` for the damage itself, and the
/// estimating team for a standing-order estimate, which counts objective auras only
/// from champions that team sees.
pub(crate) fn damage_after_mods(
    game: &Game,
    seen_by: Option<Team>,
    source: Option<&Unit>,
    target: &Unit,
    amount: f32,
    kind: DamageType,
) -> f32 {
    let dealt_pct = source.map_or(0.0, |s| {
        (s.mods() + jungle::objective_mods(game, s, seen_by)).damage_dealt_pct
    });
    let taken_pct =
        (target.mods() + jungle::objective_mods(game, target, seen_by)).damage_taken_pct;
    let scaled = amount.max(0.0) * (1.0 + dealt_pct).max(0.0) * (1.0 + taken_pct).max(0.0);
    mitigate(scaled, kind, target.stats.armor, target.stats.mr)
}

/// The physical damage `u`'s next basic attack carries, before modifiers and
/// mitigation (see `damage_after_mods`).
pub(crate) fn basic_attack_damage(u: &Unit) -> f32 {
    u.stats.ad + empowerment(u).0
}

/// How long `u`'s basic attack winds up, in ticks, and the speed of its projectile
/// (`None` for melee). `None` for units that do not attack.
pub(crate) fn attack_timing(game: &Game, u: &Unit) -> Option<(Tick, Option<f32>)> {
    let profile = attack_profile(game, u)?;
    let speed = u.stats.attack_speed;
    (speed > 0.0).then(|| (secs(profile.windup_frac / speed), profile.projectile_speed))
}

impl Game {
    /// Deals damage and returns the HP lost. The amount is scaled and mitigated (see
    /// `damage_after_mods`), then absorbed by shields (soonest-expiring first) before
    /// reaching HP. Any damage to a champion cancels its recall.
    /// Damage between enemy champions updates assist and aggro tracking and the
    /// source's damage log; a champion damaging a monster makes it and its campmates
    /// ready to fight back. A champion standing in a bush that damages an enemy
    /// champion is revealed (`StatusKind::Revealed`) for the reveal time. A unit at
    /// zero HP that the death phase has not yet processed loses no more HP, but
    /// champion hits on it still register for credit. A hit that leaves its target
    /// at zero HP is recorded as lethal; the phases also record their hits that left
    /// it HP when later ones finished it (`Game::record_kills_together`).
    /// Invulnerable structures, resetting monsters, and wards (see
    /// `vision::hit_ward`) take nothing.
    pub(crate) fn apply_damage(
        &mut self,
        target: UnitId,
        amount: f32,
        kind: DamageType,
        source: Option<UnitId>,
    ) -> f32 {
        let Some(ti) = self.index_of(target) else {
            return 0.0;
        };
        let t = &self.units[ti];
        if !t.alive
            || matches!(t.kind, UnitKind::Ward(_))
            || !crate::structures::can_be_damaged(self, t)
            || jungle::is_invulnerable(t)
        {
            return 0.0;
        }
        let src = source.and_then(|s| self.unit(s));
        let damage = damage_after_mods(self, None, src, t, amount, kind);
        // The source champion's seat when an enemy champion is hit.
        let champion_hit = src
            .filter(|s| t.champion().is_some() && s.team != t.team)
            .and_then(Unit::seat);
        let from_bush = src.is_some_and(|s| self.map.grid.bush_at(s.pos).is_some());

        let now = self.tick;
        let t = &mut self.units[ti];
        let (mut left, mut absorbed) = (damage, 0.0);
        // Soonest-expiring first, the smaller first between equal expiries, so the
        // order shields were given in never matters.
        let mut shields: Vec<_> = (t.statuses.iter().enumerate())
            .filter_map(|(i, s)| match s.kind {
                StatusKind::Shield(v) => Some((s.expires_at, v, i)),
                _ => None,
            })
            .collect();
        shields.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        for (_, _, i) in shields {
            if let StatusKind::Shield(shield) = &mut t.statuses[i].kind {
                let a = shield.min(left);
                *shield -= a;
                left -= a;
                absorbed += a;
            }
        }
        t.statuses
            .retain(|s| !matches!(s.kind, StatusKind::Shield(v) if v <= 0.0));
        if damage > 0.0
            && let Some(c) = t.champion_mut()
        {
            c.recall_done_at = None;
        }
        let before = t.hp;
        t.hp = (t.hp - left).max(0.0);
        let lost = before - t.hp;
        let dealt = absorbed + lost;
        let window = secs(self.config.balance.economy.assist_window_secs);
        if let Some(seat) = champion_hit
            && damage > 0.0
        {
            if let Some(c) = t.champion_mut() {
                c.last_damaged_by[seat.0 as usize] = Some(now);
                c.damage_log.retain(|&(tick, _, _)| now - tick <= window);
                c.damage_log.push((now, seat, damage));
            }
            if let Some(c) = source
                .and_then(|s| self.unit_mut(s))
                .and_then(Unit::champion_mut)
            {
                c.last_champion_damage = Some((now, target));
                c.log.damage_to_champions += dealt;
            }
            if let Some(source) = source
                && from_bush
            {
                // Seen from this tick's vision phase for the reveal time.
                let until = now + secs(self.config.balance.vision.reveal_secs);
                effects::push_status(self, source, StatusKind::Revealed, until, None);
            }
        }
        if let Some(source) = source
            && damage > 0.0
        {
            self.signal_damage(source, target, lost, absorbed);
            jungle::record_attacker(self, target, source);
        }
        if absorbed > 0. {
            self.signal(target, crate::orders::CastTarget::None, "absorb");
        }
        if self.units[ti].hp <= 0.0 {
            // Recorded for every hit that lands at zero HP, so same-tick hits all count.
            self.record_killing_blow(target, source);
        }
        lost
    }

    /// Restores HP up to max. Units at zero HP cannot be healed.
    pub(crate) fn heal(&mut self, target: UnitId, amount: f32) {
        if let Some(u) = self.unit_mut(target)
            && u.alive
            && u.hp > 0.0
        {
            u.hp = (u.hp + amount.max(0.0)).min(u.stats.max_hp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::champions::ChampionKind;
    use crate::effects::{Area, Zone, ZoneEffect};
    use crate::events::Event;
    use crate::game::GameConfig;
    use crate::orders::{Command, StandingOrder};
    use crate::stats::{StatMods, Stats};
    use crate::testkit::*;
    use crate::types::{DT, Seat, Team, secs};
    use crate::unit::{MonsterKind, MonsterState, Status, StatusKind};

    fn windup_ticks(g: &Game, kind: ChampionKind) -> u32 {
        let def = g.balance().champion(kind);
        secs(def.windup_frac / def.base.attack_speed)
    }

    fn attack(g: &mut Game, seat: Seat, target: UnitId) {
        let order = StandingOrder::AttackUnit {
            target,
            cast: vec![],
        };
        g.issue(seat, Command::Order(order)).unwrap();
    }

    /// Gravel (Seat 0) attacking a neutral dummy 100 units away, inside his range.
    fn gravel_vs_dummy(hp: f32) -> (Game, UnitId) {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        let d = spawn_dummy(&mut g, None, p + Vec2::new(100.0, 0.0), hp);
        attack(&mut g, Seat(0), d);
        (g, d)
    }

    fn add_status(g: &mut Game, id: UnitId, kind: StatusKind) {
        let expires_at = g.tick + secs(10.0);
        g.unit_mut(id).unwrap().statuses.push(Status {
            kind,
            expires_at,
            source: None,
        });
    }

    #[test]
    fn shield_absorbs_before_hp() {
        let mut g = sandbox();
        let d = spawn_dummy(&mut g, None, open_point(0), 1000.0);
        add_status(&mut g, d, StatusKind::Shield(50.0));
        let lost = g.apply_damage(d, 80.0, DamageType::True, None);
        assert_eq!(lost, 30.0);
        assert_eq!(hp(&g, d), 970.0);
        let statuses = &g.unit(d).unwrap().statuses;
        assert!(
            !statuses
                .iter()
                .any(|s| matches!(s.kind, StatusKind::Shield(_)))
        );
    }

    #[test]
    fn damage_pct_mods_and_armor_scale_damage() {
        let mut g = sandbox();
        let src = g.champion_id(Seat(0));
        let d = spawn_dummy(&mut g, None, open_point(0), 1000.0);
        let dealt = StatMods {
            damage_dealt_pct: 0.5,
            ..StatMods::default()
        };
        let taken = StatMods {
            damage_taken_pct: -0.2,
            flat: Stats {
                armor: 100.0,
                ..Stats::default()
            },
            ..StatMods::default()
        };
        add_status(&mut g, src, StatusKind::Mods(dealt));
        add_status(&mut g, d, StatusKind::Mods(taken));
        g.tick(); // recompute effective armor
        let lost = g.apply_damage(d, 100.0, DamageType::Physical, Some(src));
        assert!((lost - 100.0 * 1.5 * 0.8 * 0.5).abs() < 1e-3, "{lost}");
    }

    #[test]
    fn champion_damage_updates_tracking_and_log() {
        let mut g = sandbox();
        let (a, v) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        g.advance(3);
        let lost = g.apply_damage(v, 100.0, DamageType::True, Some(a));
        assert_eq!(lost, 100.0);
        assert_eq!(g.champion_state(Seat(5)).last_damaged_by[0], Some(3));
        assert_eq!(g.champion_state(Seat(0)).last_champion_damage, Some((3, v)));
        assert_eq!(g.champion_state(Seat(0)).log.damage_to_champions, 100.0);
    }

    /// Damage beyond several shields drains them all and the rest reaches HP, and the
    /// source's log counts what the shields absorbed as dealt; a hit smaller than a
    /// shield leaves the rest of it and HP untouched.
    #[test]
    fn damage_drains_several_shields_then_hp() {
        let mut g = sandbox();
        let (a, v) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        let full = hp(&g, v);
        add_status(&mut g, v, StatusKind::Shield(30.0));
        add_status(&mut g, v, StatusKind::Shield(20.0));
        assert_eq!(g.apply_damage(v, 80.0, DamageType::True, Some(a)), 30.0);
        assert_eq!(hp(&g, v), full - 30.0);
        let shields = |g: &Game| -> Vec<StatusKind> {
            let u = g.unit(v).unwrap();
            u.statuses.iter().map(|s| s.kind).collect()
        };
        assert!(shields(&g).is_empty());
        assert_eq!(g.champion_state(Seat(0)).log.damage_to_champions, 80.0);
        add_status(&mut g, v, StatusKind::Shield(50.0));
        assert_eq!(g.apply_damage(v, 20.0, DamageType::True, Some(a)), 0.0);
        assert_eq!(hp(&g, v), full - 30.0);
        assert_eq!(shields(&g), vec![StatusKind::Shield(30.0)]);
        assert_eq!(g.champion_state(Seat(0)).log.damage_to_champions, 100.0);
    }

    /// Damage from an allied champion lands but is not tracked: no assist or kill
    /// credit, aggro, or damage log entry for either side.
    #[test]
    fn ally_damage_is_not_tracked() {
        let mut g = sandbox();
        let (ally, v) = (g.champion_id(Seat(1)), g.champion_id(Seat(0)));
        let full = hp(&g, v);
        g.advance(3);
        assert_eq!(
            g.apply_damage(v, 100.0, DamageType::True, Some(ally)),
            100.0
        );
        assert_eq!(hp(&g, v), full - 100.0);
        let victim = g.champion_state(Seat(0));
        assert_eq!(victim.last_damaged_by, [None; 10]);
        assert!(victim.damage_log.is_empty());
        let hitter = g.champion_state(Seat(1));
        assert_eq!(hitter.last_champion_damage, None);
        assert_eq!(hitter.log.damage_to_champions, 0.0);
        // Killed by it, the champion is no one's kill.
        g.apply_damage(v, 1.0e6, DamageType::True, Some(ally));
        g.tick();
        let killed = g.events.iter().find_map(|(_, e)| match e {
            Event::ChampionKilled { killer, .. } => Some(*killer),
            _ => None,
        });
        assert_eq!(killed, Some(None));
        assert_eq!(g.champion_state(Seat(1)).log.kills, 0);
    }

    #[test]
    fn melee_attack_lands_after_windup_only() {
        let (mut g, d) = gravel_vs_dummy(1000.0);
        let windup = windup_ticks(&g, ChampionKind::Gravel);
        g.advance(windup - 1);
        assert_eq!(hp(&g, d), 1000.0);
        g.advance(1);
        assert_eq!(hp(&g, d), 1000.0 - 64.0);
    }

    /// Moving before contact cancels. Once released, the shot travels while its owner
    /// moves and the next attack remains gated by the original attack period.
    #[test]
    fn player_can_kite_only_after_release() {
        let mut game = sandbox();
        game.config.player_controls = true;
        let seat = Seat(3);
        let start = open_point(0);
        place(&mut game, seat, start);
        let victim = spawn_dummy(&mut game, None, start + Vec2::new(420.0, 0.0), 1000.0);
        let walk = || Command::Order(StandingOrder::MoveTo(start - Vec2::new(100.0, 0.0)));
        let windup = windup_ticks(&game, ChampionKind::Quill);
        attack(&mut game, seat, victim);
        game.advance(windup - 1);
        game.issue(seat, walk()).unwrap();
        game.tick();
        assert!(game.projectiles.is_empty());
        attack(&mut game, seat, victim);
        game.advance(windup);
        assert_eq!(game.projectiles.len(), 1);
        let release = game.champion(seat).pos;
        let ready = game.champion(seat).attack.next_attack_at;
        game.issue(seat, walk()).unwrap();
        game.advance(3);
        assert_ne!(game.champion(seat).pos, release);
        attack(&mut game, seat, victim);
        game.advance(ready - game.tick);
        assert_eq!(hp(&game, victim), 940.);
        assert!(game.champion(seat).attack.windup_done_at.is_none());
        game.tick();
        assert!(game.champion(seat).attack.windup_done_at.is_some());
    }

    #[test]
    fn ranged_attack_uses_projectile() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(3), p - Vec2::new(250.0, 0.0));
        let d = spawn_dummy(&mut g, None, p + Vec2::new(250.0, 0.0), 1000.0);
        attack(&mut g, Seat(3), d);
        g.advance(windup_ticks(&g, ChampionKind::Quill));
        assert_eq!(g.projectiles.len(), 1);
        assert_eq!(hp(&g, d), 1000.0);
        run_secs(&mut g, 0.5);
        assert!(g.projectiles.is_empty());
        assert_eq!(hp(&g, d), 1000.0 - 60.0);
    }

    const EMPOWERED: StatusKind = StatusKind::EmpoweredAttack {
        bonus: 40.0,
        slow: 0.3,
        slow_secs: 1.5,
    };

    #[test]
    fn empowered_attack_adds_bonus_and_slows_once() {
        let (mut g, d) = gravel_vs_dummy(1000.0);
        let me = g.champion_id(Seat(0));
        add_status(&mut g, me, EMPOWERED);
        g.advance(windup_ticks(&g, ChampionKind::Gravel));
        let landed = g.tick - 1;
        assert_eq!(hp(&g, d), 1000.0 - 64.0 - 40.0);
        let slow = Status {
            kind: StatusKind::Slow(0.3),
            expires_at: landed + 1 + secs(1.5),
            source: Some(me),
        };
        assert_eq!(g.unit(d).unwrap().statuses, vec![slow]);
        assert!(g.champion(Seat(0)).statuses.is_empty(), "used up");
        g.advance(secs(1.0 / g.champion(Seat(0)).stats.attack_speed));
        assert_eq!(hp(&g, d), 1000.0 - 2.0 * 64.0 - 40.0);
    }

    #[test]
    fn empowered_ranged_attack_carries_it_on_its_projectile() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(3), p - Vec2::new(250.0, 0.0));
        let d = spawn_dummy(&mut g, None, p + Vec2::new(250.0, 0.0), 1000.0);
        let me = g.champion_id(Seat(3));
        add_status(&mut g, me, EMPOWERED);
        attack(&mut g, Seat(3), d);
        g.advance(windup_ticks(&g, ChampionKind::Quill));
        assert_eq!(g.projectiles.len(), 1);
        assert!(g.champion(Seat(3)).statuses.is_empty(), "used up at launch");
        run_secs(&mut g, 0.5);
        let t = g.unit(d).unwrap();
        assert_eq!(t.hp, 1000.0 - 60.0 - 40.0);
        assert!(t.strongest_slow() == 0.3);
    }

    /// A windup lands on a unit that a burn brought to zero HP earlier in the tick: it
    /// still uses up its attacker's empowered attack, and it counts as lethal, so its
    /// attacker and the burn's source compete for the kill.
    #[test]
    fn windup_landing_at_zero_hp_still_lands() {
        let trials = 40;
        let mut gravel = 0;
        for seed in 0..trials {
            let mut g = Game::new(GameConfig::sandbox(seed));
            let p = open_point(0);
            place(&mut g, Seat(0), p);
            let d = spawn_dummy(&mut g, Some(Team::Red), p + east(100.0), 1000.0);
            attack(&mut g, Seat(0), d);
            let me = g.champion_id(Seat(0));
            add_status(&mut g, me, EMPOWERED);
            g.advance(windup_ticks(&g, ChampionKind::Gravel) - 1);
            // Seat 1's burn takes the dummy's last HP in the status phase of the tick
            // the windup lands on.
            let source = Some(g.champion_id(Seat(1)));
            let u = g.unit_mut(d).unwrap();
            u.hp = 1.0;
            u.statuses.push(Status {
                kind: StatusKind::Burn { dps: 100.0 },
                expires_at: secs(60.0),
                source,
            });
            g.tick();
            assert!(g.champion(Seat(0)).statuses.is_empty(), "used up");
            let kills = |s| g.champion_state(Seat(s)).log.minion_kills;
            assert_eq!(kills(0) + kills(1), 1, "seed {seed}");
            gravel += u32::from(kills(0) == 1);
        }
        assert!(
            (8..=32).contains(&gravel),
            "Gravel credited {gravel} of {trials}"
        );
    }

    #[test]
    fn heal_source_heals_per_unit_hit_before_the_damage_lands() {
        let mut g = sandbox();
        let c = open_point(0);
        place(&mut g, Seat(1), c);
        place(&mut g, Seat(5), c - Vec2::new(100.0, 0.0));
        let (me, enemy) = (g.champion_id(Seat(1)), g.champion_id(Seat(5)));
        spawn_dummy(&mut g, Some(Team::Red), c + Vec2::new(100.0, 0.0), 1000.0);
        let base = Stats {
            max_hp: 1000.0,
            ..Stats::default()
        };
        let at = c + Vec2::new(0.0, 100.0);
        let monster = UnitKind::Monster(MonsterState::new(MonsterKind::Golem, None, at));
        g.spawn_unit(None, monster, at, 40.0, base);
        // Out of reach: not hit, so no heal for it.
        spawn_dummy(&mut g, Some(Team::Red), c + Vec2::new(0.0, -400.0), 1000.0);
        // On 50 HP and about to take 100 in the same combat phase as the heals.
        g.unit_mut(me).unwrap().hp = 50.0;
        g.pending_hits.push(Hit {
            cast: None,
            source: enemy,
            target: me,
            damage: 100.0,
            dtype: DamageType::True,
            on_hit: OnHit::None,
        });
        let now = g.tick;
        g.zones.push(Zone {
            cast: None,
            team: Team::Blue,
            area: Area::Circle {
                center: c,
                radius: 200.0,
            },
            starts_at: now,
            ends_at: now + 1,
            pulse_every: 1,
            next_pulse: now,
            effect: ZoneEffect::Damage {
                amount: 10.0,
                dtype: DamageType::True,
                on_hit: OnHit::HealSource {
                    base: 15.0,
                    champion_or_monster: 40.0,
                },
            },
            source: me,
            follows_source: false,
        });
        g.tick();
        let u = g.champion(Seat(1));
        let regen = u.stats.hp_regen * DT;
        assert!(u.alive, "healed before the damage landed");
        assert!((u.hp - (50.0 + regen + 15.0 + 2.0 * 40.0 - 100.0)).abs() < 1e-3);
    }

    #[test]
    fn new_order_during_windup_cancels_attack() {
        let (mut g, d) = gravel_vs_dummy(1000.0);
        let windup = windup_ticks(&g, ChampionKind::Gravel);
        g.advance(windup / 2);
        assert!(g.champion(Seat(0)).attack.windup_done_at.is_some());
        let away = g.champion(Seat(0)).pos - Vec2::new(100.0, 0.0);
        g.issue(Seat(0), Command::Order(StandingOrder::MoveTo(away)))
            .unwrap();
        g.advance(windup);
        assert_eq!(hp(&g, d), 1000.0);
        assert!(g.champion(Seat(0)).attack.windup_done_at.is_none());
    }

    #[test]
    fn stun_during_windup_cancels_attack() {
        let (mut g, d) = gravel_vs_dummy(1000.0);
        let windup = windup_ticks(&g, ChampionKind::Gravel);
        g.advance(windup / 2);
        let me = g.champion_id(Seat(0));
        add_status(&mut g, me, StatusKind::Stun);
        g.advance(windup);
        assert_eq!(hp(&g, d), 1000.0);
        assert!(g.champion(Seat(0)).attack.windup_done_at.is_none());
    }

    #[test]
    fn retarget_mid_windup_starts_new_windup_next_tick() {
        let (mut g, first) = gravel_vs_dummy(1000.0);
        let p = g.champion(Seat(0)).pos;
        let second = spawn_dummy(&mut g, None, p + Vec2::new(0.0, 100.0), 1000.0);
        let windup = windup_ticks(&g, ChampionKind::Gravel);
        g.advance(windup / 2);
        attack(&mut g, Seat(0), second);
        let start = g.tick;
        g.tick();
        let a = g.champion(Seat(0)).attack;
        assert_eq!(a.target, Some(second));
        assert_eq!(a.windup_done_at, Some(start + windup));
        g.advance(windup - 1);
        assert_eq!((hp(&g, first), hp(&g, second)), (1000.0, 1000.0 - 64.0));
    }

    #[test]
    fn attacker_at_zero_hp_lands_nothing() {
        let (mut g, d) = gravel_vs_dummy(1000.0);
        g.advance(windup_ticks(&g, ChampionKind::Gravel) - 1);
        let me = g.champion_id(Seat(0));
        g.apply_damage(me, 10_000.0, DamageType::True, None);
        g.tick(); // the windup would land on this tick
        assert_eq!(hp(&g, d), 1000.0);
        assert!(!g.champion(Seat(0)).alive);
    }

    #[test]
    fn same_tick_melee_trade_kills_both() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        place(&mut g, Seat(5), p + Vec2::new(100.0, 0.0));
        let (blue, red) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        for id in [blue, red] {
            g.unit_mut(id).unwrap().hp = 10.0;
        }
        attack(&mut g, Seat(0), red);
        attack(&mut g, Seat(5), blue);
        g.advance(windup_ticks(&g, ChampionKind::Gravel));
        assert!(!g.champion(Seat(0)).alive && !g.champion(Seat(5)).alive);
        for (victim, killer) in [(Seat(0), Seat(5)), (Seat(5), Seat(0))] {
            assert!(g.events.iter().any(|(_, e)| *e
                == Event::ChampionKilled {
                    victim,
                    killer: Some(killer),
                    assists: vec![],
                }));
        }
    }

    /// Hits within a combat phase are simultaneous, so when they bring a unit to zero
    /// HP between them each is lethal, though none is alone: a neutral monster that
    /// one attack each from Blue's and Red's Gravel kills goes to either side at
    /// random, though Blue's lands first in unit id order.
    #[test]
    fn hits_that_kill_together_are_all_lethal() {
        let trials = 40;
        let mut blue = 0;
        for seed in 0..trials {
            let mut g = Game::new(GameConfig::sandbox(seed));
            let p = open_point(0);
            let one_and_a_half_hits = 1.5 * g.champion(Seat(0)).stats.ad;
            let m = spawn_monster(&mut g, p, one_and_a_half_hits);
            place(&mut g, Seat(0), p - east(100.0));
            place(&mut g, Seat(5), p + east(100.0));
            attack(&mut g, Seat(0), m);
            attack(&mut g, Seat(5), m);
            g.advance(windup_ticks(&g, ChampionKind::Gravel));
            let kills = |s| g.champion_state(Seat(s)).log.monster_kills;
            assert_eq!(kills(0) + kills(5), 1, "seed {seed}");
            blue += u32::from(kills(0) == 1);
        }
        assert!((8..=32).contains(&blue), "Blue credited {blue} of {trials}");
    }

    /// Hits queued for one combat phase on a champion they kill between them land
    /// alike in any order: the shield is used up, each applies its on-hit status (one
    /// landing at zero HP too), and each is lethal, so the biggest hitter is the
    /// killer and the others assist.
    #[test]
    fn same_tick_hits_kill_alike_in_any_order() {
        let hitters = [
            (Seat(0), 60.0, StatusKind::Slow(0.3)),
            (Seat(1), 90.0, StatusKind::Stun),
            (Seat(2), 20.0, StatusKind::Root),
        ];
        let orders = [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ];
        for order in orders {
            let mut g = sandbox();
            let v = g.champion_id(Seat(5));
            g.unit_mut(v).unwrap().hp = 100.0;
            add_status(&mut g, v, StatusKind::Shield(30.0));
            for i in order {
                let (seat, damage, kind) = hitters[i];
                g.pending_hits.push(Hit {
                    cast: None,
                    source: g.champion_id(seat),
                    target: v,
                    damage,
                    dtype: DamageType::True,
                    on_hit: OnHit::Status { kind, secs: 1.0 },
                });
            }
            g.tick();
            let killed = Event::ChampionKilled {
                victim: Seat(5),
                killer: Some(Seat(1)),
                assists: vec![Seat(0), Seat(2)],
            };
            let events: Vec<&Event> = g.events.iter().map(|(_, e)| e).collect();
            assert_eq!(events, [&killed], "{order:?}");
            let statuses = &g.unit(v).unwrap().statuses;
            assert_eq!(statuses.len(), 3, "{order:?}: no shield left");
            for (.., kind) in hitters {
                assert!(statuses.iter().any(|s| s.kind == kind), "{order:?}");
            }
        }
    }

    #[test]
    fn attack_rate_matches_attack_speed() {
        let (mut g, d) = gravel_vs_dummy(100_000.0);
        run_secs(&mut g, 10.0);
        let hits = (100_000.0 - hp(&g, d)) / 64.0;
        assert!(hits == 6.0 || hits == 7.0, "{hits}");
    }

    #[test]
    fn attack_at_zero_distance_no_nan() {
        for seat in [Seat(0), Seat(3)] {
            let mut g = sandbox();
            let p = open_point(0);
            place(&mut g, seat, p);
            let d = spawn_dummy(&mut g, None, p, 1000.0);
            attack(&mut g, seat, d);
            run_secs(&mut g, 2.0);
            let c = g.champion(seat);
            assert!(c.pos.x.is_finite() && c.pos.y.is_finite() && c.hp.is_finite());
            assert!(hp(&g, d).is_finite() && hp(&g, d) < 1000.0, "{seat:?}");
            for pr in &g.projectiles {
                assert!(pr.pos.x.is_finite() && pr.pos.y.is_finite());
            }
        }
    }

    #[test]
    fn projectile_fizzles_when_target_dies() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(3), p - Vec2::new(250.0, 0.0));
        let d = spawn_dummy(&mut g, None, p + Vec2::new(250.0, 0.0), 1000.0);
        attack(&mut g, Seat(3), d);
        g.advance(windup_ticks(&g, ChampionKind::Quill));
        assert_eq!(g.projectiles.len(), 1);
        g.apply_damage(d, 5000.0, DamageType::True, None);
        g.advance(2);
        assert!(g.projectiles.is_empty());
        assert_eq!(g.champion_state(Seat(3)).order, StandingOrder::Hold);
    }
}
