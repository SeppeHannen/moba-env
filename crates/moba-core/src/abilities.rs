//! Ability definitions, cast validation, and level-up rules.

use crate::champions::vesper::{ArcBolt, GravityWell, Starfall};
use crate::game::Game;
use crate::map::MAP_SIZE;
use crate::math::Vec2;
use crate::orders::{CastTarget, Reject};
use crate::stats::hasted_cooldown;
use crate::types::{Seat, Slot, Tick, UnitId, secs};
use crate::unit::{StatusKind, Unit};
use std::sync::Arc;

/// Highest rank of Q, W, and E (a fixed rule of the game).
pub const MAX_BASIC_RANK: u8 = 5;
/// R gains a rank at each of these levels (a fixed rule of the game).
pub const ULT_LEVELS: [u8; 3] = [6, 11, 16];

/// What an ability is aimed at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Targeting {
    /// Takes `CastTarget::None`.
    SelfCast,
    /// A living enemy or neutral champion, minion, or monster within range.
    EnemyUnit,
    /// A living enemy champion within range.
    EnemyChampion,
    /// A living allied champion within range, the caster included.
    AllyChampion,
    /// Any point; one beyond range is pulled back to range, then into the map.
    Point,
}

/// An ability's tunable definition, stored in `ChampionDef::abilities`. Per-rank
/// arrays are indexed by rank minus one; R uses the first 3 entries.
#[derive(Clone, Debug, PartialEq)]
pub struct AbilityDef {
    pub name: &'static str,
    pub targeting: Targeting,
    /// Edge to edge for unit targets; from the caster's centre for points.
    pub range: f32,
    /// Seconds, before ability haste.
    pub cooldown: [f32; 5],
    pub mana: [f32; 5],
    /// What the cast does, with its own numbers.
    pub effect: AbilityEffect,
}

/// The kit an ability belongs to and that kit's numbers.
#[derive(Clone, Debug, PartialEq)]
pub enum AbilityEffect {
    ArcBolt(ArcBolt),
    GravityWell(GravityWell),
    /// Teleports up to the ability's range; it has no other numbers.
    Blink,
    Starfall(Starfall),
    /// Cannot be cast yet; Task 9 fills in the other champions' kits.
    Unimplemented,
}

impl AbilityEffect {
    /// Whether the ability dashes or teleports its caster. A rooted caster cannot
    /// cast these, and a caster moves at most once as the casts of a tick resolve.
    pub fn moves_caster(&self) -> bool {
        match self {
            AbilityEffect::Blink => true,
            AbilityEffect::ArcBolt(_)
            | AbilityEffect::GravityWell(_)
            | AbilityEffect::Starfall(_)
            | AbilityEffect::Unimplemented => false,
        }
    }
}

/// A validated, paid-for cast waiting to resolve at the start of the next tick.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PendingCast {
    pub caster: UnitId,
    pub slot: Slot,
    pub rank: u8,
    /// A unit, or a point already pulled into range and into the map.
    pub target: CastTarget,
}

impl PendingCast {
    /// Index into the ability's per-rank arrays.
    pub fn rank_index(&self) -> usize {
        usize::from(self.rank.saturating_sub(1))
    }
}

/// The highest rank `slot` may have at `level`: Q, W, and E up to half the level
/// rounded up and at most `MAX_BASIC_RANK`; R one rank per level in `ULT_LEVELS` reached.
pub fn max_rank(slot: Slot, level: u8) -> u8 {
    match slot {
        Slot::R => ULT_LEVELS.iter().filter(|&&l| level >= l).count() as u8,
        _ => level.div_ceil(2).min(MAX_BASIC_RANK),
    }
}

/// Validates a cast for `seat` and pays for it: the mana is spent and the hasted
/// cooldown starts now. The cast resolves at the start of the next tick (see
/// `champions::resolve_casts`). Checks in order: `Dead`; `Disabled` (stunned or
/// dashing, or for an ability that moves the caster, `can_move_now` fails);
/// `NotLearned`; `OnCooldown`; `NotEnoughMana`; then the target, with
/// `InvalidTarget` for the wrong kind of target, team, or unit, `InvalidPoint` for a
/// point that is not finite, and `OutOfRange` for a unit beyond range. A rejected
/// cast costs nothing.
pub(crate) fn cast(
    game: &mut Game,
    seat: Seat,
    slot: Slot,
    target: CastTarget,
) -> Result<(), Reject> {
    let balance = Arc::clone(&game.config.balance);
    let me = game.champion(seat);
    let c = me.champion().expect("champion units hold champion state");
    let def = &balance.champion(c.champ).abilities[slot.index()];
    if !me.can_act() {
        return Err(Reject::Dead);
    }
    let moves = def.effect.moves_caster();
    if stunned_during(me, game.tick) || me.dash.is_some() || (moves && !can_move_now(game, me)) {
        return Err(Reject::Disabled);
    }
    let rank = c.ranks[slot.index()];
    if rank == 0 {
        return Err(Reject::NotLearned);
    }
    if game.tick < c.ready_at[slot.index()] {
        return Err(Reject::OnCooldown);
    }
    let r = usize::from(rank - 1);
    if me.mana < def.mana[r] {
        return Err(Reject::NotEnoughMana);
    }
    let target = aim(game, me, def, target)?;
    if matches!(def.effect, AbilityEffect::Unimplemented) {
        return Err(Reject::NotImplemented);
    }
    let cooldown = secs(hasted_cooldown(def.cooldown[r], me.stats.ability_haste));
    let (caster, now) = (me.id, game.tick);
    let u = game.unit_mut(caster).expect("champions are never removed");
    u.mana -= def.mana[r];
    u.champion_mut().expect("champion state").ready_at[slot.index()] = now + cooldown;
    game.casts.push(PendingCast {
        caster,
        slot,
        rank,
        target,
    });
    Ok(())
}

/// Stunned during tick `now`, when the cast would resolve; statuses that expire at
/// `now` are removed as it starts.
fn stunned_during(u: &Unit, now: Tick) -> bool {
    u.statuses
        .iter()
        .any(|s| s.kind == StatusKind::Stun && s.expires_at > now)
}

/// Whether champion `u` may start a dash or teleport as the next tick's casts
/// resolve: not rooted or stunned then, and no other cast that moves it pending.
/// Flash follows the same rule.
pub(crate) fn can_move_now(game: &Game, u: &Unit) -> bool {
    let immobile = u
        .statuses
        .iter()
        .any(|s| matches!(s.kind, StatusKind::Root | StatusKind::Stun) && s.expires_at > game.tick);
    let abilities = u
        .champion()
        .map(|c| &game.balance().champion(c.champ).abilities);
    let moving = game.casts.iter().any(|c| {
        c.caster == u.id && abilities.is_some_and(|a| a[c.slot.index()].effect.moves_caster())
    });
    !immobile && !moving
}

/// Where a resolving cast is aimed: its point, or where its target unit stands as
/// resolution starts.
pub(crate) fn cast_point(game: &Game, target: CastTarget) -> Option<Vec2> {
    match target {
        CastTarget::Point(p) => Some(p),
        CastTarget::Unit(id) => game.unit(id).map(|u| u.pos),
        CastTarget::None => None,
    }
}

/// Checks `target` against the ability's targeting; points come back pulled into
/// range along the same direction, then into the map.
fn aim(game: &Game, me: &Unit, def: &AbilityDef, target: CastTarget) -> Result<CastTarget, Reject> {
    match (def.targeting, target) {
        (Targeting::SelfCast, CastTarget::None) => Ok(CastTarget::None),
        (Targeting::EnemyUnit, CastTarget::Unit(id)) => {
            unit_in_range(game, me, def.range, id, |t| {
                t.team != me.team && t.ability_targetable()
            })
        }
        (Targeting::EnemyChampion, CastTarget::Unit(id)) => {
            unit_in_range(game, me, def.range, id, |t| {
                t.team != me.team && t.champion().is_some()
            })
        }
        (Targeting::AllyChampion, CastTarget::Unit(id)) => {
            unit_in_range(game, me, def.range, id, |t| {
                t.team == me.team && t.champion().is_some()
            })
        }
        (Targeting::Point, CastTarget::Point(p)) => {
            if !(p.x.is_finite() && p.y.is_finite()) {
                return Err(Reject::InvalidPoint);
            }
            let p = me.pos + (p - me.pos).clamp_length(def.range);
            Ok(CastTarget::Point(Vec2::new(
                p.x.clamp(0.0, MAP_SIZE),
                p.y.clamp(0.0, MAP_SIZE),
            )))
        }
        _ => Err(Reject::InvalidTarget),
    }
}

/// A unit target that can act and passes `valid`, then edge-to-edge within `range`.
fn unit_in_range(
    game: &Game,
    me: &Unit,
    range: f32,
    id: UnitId,
    valid: impl Fn(&Unit) -> bool,
) -> Result<CastTarget, Reject> {
    let t = game
        .unit(id)
        .filter(|t| t.can_act() && valid(t))
        .ok_or(Reject::InvalidTarget)?;
    if me.in_range(t, range) {
        Ok(CastTarget::Unit(id))
    } else {
        Err(Reject::OutOfRange)
    }
}

/// Spends a skill point on `slot`. Needs a point (`NoSkillPoint`) and a rank the
/// champion's level allows (`CannotLevelYet`, see `max_rank`). Allowed while dead.
pub(crate) fn level_up(game: &mut Game, seat: Seat, slot: Slot) -> Result<(), Reject> {
    let id = game.champion_id(seat);
    let c = game
        .unit_mut(id)
        .and_then(Unit::champion_mut)
        .expect("champion units hold champion state");
    if c.skill_points == 0 {
        return Err(Reject::NoSkillPoint);
    }
    if c.ranks[slot.index()] >= max_rank(slot, c.level) {
        return Err(Reject::CannotLevelYet);
    }
    c.ranks[slot.index()] += 1;
    c.skill_points -= 1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::balance::Balance;
    use crate::champions::ChampionKind;
    use crate::economy::{grant_xp, xp_to_next};
    use crate::effects::{Dash, DashDest, apply_status, start_dash};
    use crate::game::GameConfig;
    use crate::orders::{Action, Command};
    use crate::stats::{DamageType, StatMods, Stats};
    use crate::testkit::*;
    use crate::types::{Team, secs};
    use std::sync::Arc;

    const VESPER: Seat = Seat(2);

    fn cast_as(g: &mut Game, seat: Seat, slot: Slot, target: CastTarget) -> Result<(), Reject> {
        g.issue(seat, Command::Act(Action::Cast { slot, target }))
    }

    fn cast(g: &mut Game, slot: Slot, target: CastTarget) -> Result<(), Reject> {
        cast_as(g, VESPER, slot, target)
    }

    fn level_up(g: &mut Game, slot: Slot) -> Result<(), Reject> {
        g.issue(VESPER, Command::Act(Action::LevelUp(slot)))
    }

    /// Raises Vesper to `level`, with a skill point for each level gained.
    fn reach_level(g: &mut Game, level: u8) {
        let b = g.balance().economy.clone();
        let c = g.champion_state(VESPER);
        let xp: f32 = (c.level..level).map(|l| xp_to_next(&b, l)).sum::<f32>() - c.xp;
        grant_xp(g, VESPER, xp);
        assert_eq!(g.champion_state(VESPER).level, level);
    }

    fn learn_all(g: &mut Game, seat: Seat) {
        let id = g.champion_id(seat);
        g.unit_mut(id).unwrap().champion_mut().unwrap().ranks = [1; 4];
    }

    /// Vesper on open ground with every ability at rank 1.
    fn vesper_ready(config: GameConfig) -> Game {
        let mut g = Game::new(config);
        place(&mut g, VESPER, open_point(0));
        learn_all(&mut g, VESPER);
        g
    }

    fn ahead(g: &Game, d: f32) -> CastTarget {
        CastTarget::Point(g.champion(VESPER).pos + Vec2::new(d, 0.0))
    }

    fn q_def(g: &Game) -> AbilityDef {
        g.balance().champion(ChampionKind::Vesper).abilities[0].clone()
    }

    /// A sandbox whose Vesper Q is aimed as `targeting` with `range`.
    fn q_targeting(targeting: Targeting, range: f32) -> Game {
        let mut b = Balance::default();
        let q = &mut b.champions[ChampionKind::Vesper.index()].abilities[0];
        q.targeting = targeting;
        q.range = range;
        vesper_ready(GameConfig {
            balance: Arc::new(b),
            ..GameConfig::sandbox(0)
        })
    }

    fn paid_nothing(g: &Game, mana: f32) -> bool {
        g.champion(VESPER).mana == mana && g.champion_state(VESPER).ready_at == [0; 4]
    }

    #[test]
    fn cannot_cast_unlearned() {
        let mut g = sandbox();
        let target = CastTarget::Point(Vec2::new(3000.0, 3000.0));
        assert_eq!(cast(&mut g, Slot::Q, target), Err(Reject::NotLearned));
    }

    #[test]
    fn level_up_rules() {
        let mut g = sandbox();
        assert_eq!(level_up(&mut g, Slot::R), Err(Reject::CannotLevelYet));
        assert_eq!(level_up(&mut g, Slot::Q), Ok(()));
        assert_eq!(level_up(&mut g, Slot::W), Err(Reject::NoSkillPoint));
        reach_level(&mut g, 3);
        assert_eq!(g.champion_state(VESPER).skill_points, 2);
        assert_eq!(level_up(&mut g, Slot::Q), Ok(()));
        assert_eq!(level_up(&mut g, Slot::Q), Err(Reject::CannotLevelYet));
        assert_eq!(level_up(&mut g, Slot::R), Err(Reject::CannotLevelYet));
        reach_level(&mut g, 6);
        assert_eq!(level_up(&mut g, Slot::R), Ok(()));
        assert_eq!(level_up(&mut g, Slot::R), Err(Reject::CannotLevelYet));
        let c = g.champion_state(VESPER);
        assert_eq!((c.ranks, c.skill_points), ([2, 0, 0, 1], 3));
    }

    #[test]
    fn rank_caps_by_level() {
        let caps = |slot| [1, 2, 5, 6, 9, 10, 11, 16, 18].map(|l| max_rank(slot, l));
        assert_eq!(caps(Slot::Q), [1, 1, 3, 3, 5, 5, 5, 5, 5]);
        assert_eq!(caps(Slot::E), caps(Slot::Q));
        assert_eq!(caps(Slot::R), [0, 0, 0, 1, 1, 1, 2, 3, 3]);
    }

    #[test]
    fn level_up_works_while_dead() {
        let mut g = sandbox();
        let id = g.champion_id(VESPER);
        g.apply_damage(id, 10_000.0, DamageType::True, None);
        g.tick();
        assert!(!g.champion(VESPER).alive);
        assert_eq!(level_up(&mut g, Slot::W), Ok(()));
    }

    #[test]
    fn cooldown_and_mana_spent() {
        let mut g = vesper_ready(GameConfig::sandbox(0));
        let q = q_def(&g);
        let before = g.champion(VESPER).mana;
        let target = ahead(&g, 500.0);
        assert_eq!(cast(&mut g, Slot::Q, target), Ok(()));
        assert_eq!(g.champion(VESPER).mana, before - q.mana[0]);
        assert_eq!(cast(&mut g, Slot::Q, target), Err(Reject::OnCooldown));
        g.advance(secs(q.cooldown[0]) - 1);
        let target = ahead(&g, 500.0);
        assert_eq!(cast(&mut g, Slot::Q, target), Err(Reject::OnCooldown));
        g.tick();
        assert_eq!(cast(&mut g, Slot::Q, target), Ok(()));
    }

    #[test]
    fn haste_shortens_cooldown() {
        let mut g = vesper_ready(GameConfig::sandbox(0));
        let haste = StatMods {
            flat: Stats {
                ability_haste: 100.0,
                ..Stats::default()
            },
            ..StatMods::default()
        };
        let id = g.champion_id(VESPER);
        apply_status(&mut g, id, StatusKind::Mods(haste), 60.0, None);
        g.tick(); // recompute effective stats
        let target = ahead(&g, 500.0);
        cast(&mut g, Slot::Q, target).unwrap();
        let ready_in = g.champion_state(VESPER).ready_at[Slot::Q.index()] - g.tick;
        assert_eq!(ready_in, secs(q_def(&g).cooldown[0]) / 2);
    }

    #[test]
    fn stunned_cannot_cast() {
        let mut g = vesper_ready(GameConfig::sandbox(0));
        let id = g.champion_id(VESPER);
        apply_status(&mut g, id, StatusKind::Stun, 1.0, None);
        let mana = g.champion(VESPER).mana;
        let target = ahead(&g, 500.0);
        assert_eq!(cast(&mut g, Slot::Q, target), Err(Reject::Disabled));
        assert!(paid_nothing(&g, mana));
        g.advance(secs(1.0) - 1);
        let target = ahead(&g, 500.0);
        assert_eq!(cast(&mut g, Slot::Q, target), Err(Reject::Disabled));
        // The stun is over by the tick this cast would resolve on.
        g.tick();
        assert_eq!(cast(&mut g, Slot::Q, target), Ok(()));
    }

    #[test]
    fn dashing_cannot_cast() {
        let mut g = vesper_ready(GameConfig::sandbox(0));
        let id = g.champion_id(VESPER);
        let to = g.champion(VESPER).pos + Vec2::new(0.0, 300.0);
        let dash = Dash {
            dest: DashDest::Point { to, stop_at: None },
            speed: 600.0,
            strike: None,
        };
        start_dash(&mut g, id, dash);
        let target = ahead(&g, 500.0);
        assert_eq!(cast(&mut g, Slot::Q, target), Err(Reject::Disabled));
        run_secs(&mut g, 0.5);
        assert!(g.champion(VESPER).dash.is_none());
        let target = ahead(&g, 500.0);
        assert_eq!(cast(&mut g, Slot::Q, target), Ok(()));
    }

    #[test]
    fn rooted_cannot_blink() {
        let mut g = vesper_ready(GameConfig::sandbox(0));
        assert!(AbilityEffect::Blink.moves_caster() && !q_def(&g).effect.moves_caster());
        let id = g.champion_id(VESPER);
        apply_status(&mut g, id, StatusKind::Root, 1.0, None);
        let mana = g.champion(VESPER).mana;
        let target = ahead(&g, 300.0);
        assert_eq!(cast(&mut g, Slot::E, target), Err(Reject::Disabled));
        assert!(paid_nothing(&g, mana));
        // A rooted caster still casts what does not move it.
        let target = ahead(&g, 500.0);
        assert_eq!(cast(&mut g, Slot::Q, target), Ok(()));
        g.advance(secs(1.0) - 1);
        let target = ahead(&g, 300.0);
        assert_eq!(cast(&mut g, Slot::E, target), Err(Reject::Disabled));
        // The root is over by the tick this cast would resolve on.
        g.tick();
        assert_eq!(cast(&mut g, Slot::E, target), Ok(()));
    }

    #[test]
    fn one_move_per_caster_each_tick() {
        let mut b = Balance::default();
        b.champions[ChampionKind::Vesper.index()].abilities[0].effect = AbilityEffect::Blink;
        let mut g = vesper_ready(GameConfig {
            balance: Arc::new(b),
            ..GameConfig::sandbox(0)
        });
        let start = g.champion(VESPER).pos;
        let target = ahead(&g, 300.0);
        assert_eq!(cast(&mut g, Slot::E, target), Ok(()));
        let mana = g.champion(VESPER).mana;
        let target = ahead(&g, 200.0);
        assert_eq!(cast(&mut g, Slot::Q, target), Err(Reject::Disabled));
        assert_eq!(g.champion(VESPER).mana, mana);
        assert_eq!(g.champion_state(VESPER).ready_at[Slot::Q.index()], 0);
        g.tick();
        assert_eq!(g.champion(VESPER).pos, start + Vec2::new(300.0, 0.0));
        let target = ahead(&g, 200.0);
        assert_eq!(cast(&mut g, Slot::Q, target), Ok(()));
    }

    #[test]
    fn rejections_follow_the_validation_order_and_cost_nothing() {
        let mut g = vesper_ready(GameConfig::sandbox(0));
        let id = g.champion_id(VESPER);
        let mana = g.champion(VESPER).mana;
        // Stunned beats not learned; not learned beats a bad target.
        g.unit_mut(id).unwrap().champion_mut().unwrap().ranks = [0; 4];
        apply_status(&mut g, id, StatusKind::Stun, 0.5, None);
        assert_eq!(
            cast(&mut g, Slot::Q, CastTarget::None),
            Err(Reject::Disabled)
        );
        run_secs(&mut g, 0.5);
        assert_eq!(
            cast(&mut g, Slot::Q, CastTarget::None),
            Err(Reject::NotLearned)
        );
        // Out of mana beats a bad target.
        learn_all(&mut g, VESPER);
        g.unit_mut(id).unwrap().mana = q_def(&g).mana[0] - 1.0;
        assert_eq!(
            cast(&mut g, Slot::Q, CastTarget::None),
            Err(Reject::NotEnoughMana)
        );
        g.unit_mut(id).unwrap().mana = mana;
        // The target has to match the targeting.
        let me = g.champion_id(VESPER);
        for bad in [CastTarget::None, CastTarget::Unit(me)] {
            assert_eq!(cast(&mut g, Slot::Q, bad), Err(Reject::InvalidTarget));
        }
        let nan = CastTarget::Point(Vec2::new(f32::NAN, 0.0));
        assert_eq!(cast(&mut g, Slot::Q, nan), Err(Reject::InvalidPoint));
        assert!(paid_nothing(&g, mana));
        // Dead beats everything.
        g.apply_damage(id, 10_000.0, DamageType::True, None);
        let target = ahead(&g, 500.0);
        assert_eq!(cast(&mut g, Slot::Q, target), Err(Reject::Dead));
        g.tick();
        assert_eq!(cast(&mut g, Slot::Q, target), Err(Reject::Dead));
    }

    #[test]
    fn enemy_unit_target_checks() {
        let mut g = q_targeting(Targeting::EnemyUnit, 500.0);
        let p = g.champion(VESPER).pos;
        let r = g.balance().combat.champion_radius + g.balance().combat.minion_radius;
        let near = spawn_dummy(
            &mut g,
            Some(Team::Red),
            p + Vec2::new(500.0 + r, 0.0),
            100.0,
        );
        let far = spawn_dummy(
            &mut g,
            Some(Team::Red),
            p + Vec2::new(501.0 + r, 0.0),
            100.0,
        );
        let neutral = spawn_dummy(&mut g, None, p + Vec2::new(0.0, 300.0), 100.0);
        let ally = spawn_dummy(&mut g, Some(Team::Blue), p + Vec2::new(0.0, -300.0), 100.0);
        let dying = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(-300.0, 0.0), 100.0);
        g.apply_damage(dying, 100.0, DamageType::True, None);
        let tower = g
            .units
            .iter()
            .find(|u| u.team == Some(Team::Red))
            .unwrap()
            .id;
        g.unit_mut(tower).unwrap().pos = p + Vec2::new(-200.0, 0.0);
        let me = g.champion_id(VESPER);
        let unit = CastTarget::Unit;
        let point = CastTarget::Point(p);
        for bad in [me, ally, tower, dying, UnitId(999_999)] {
            assert_eq!(cast(&mut g, Slot::Q, unit(bad)), Err(Reject::InvalidTarget));
        }
        assert_eq!(cast(&mut g, Slot::Q, point), Err(Reject::InvalidTarget));
        assert_eq!(cast(&mut g, Slot::Q, unit(far)), Err(Reject::OutOfRange));
        assert_eq!(cast(&mut g, Slot::Q, unit(near)), Ok(()));
        g.unit_mut(me).unwrap().champion_mut().unwrap().ready_at = [0; 4];
        assert_eq!(cast(&mut g, Slot::Q, unit(neutral)), Ok(()));
    }

    #[test]
    fn ally_champion_target_checks() {
        let mut g = q_targeting(Targeting::AllyChampion, 700.0);
        let p = g.champion(VESPER).pos;
        place(&mut g, Seat(3), p + Vec2::new(600.0, 0.0));
        place(&mut g, Seat(4), p + Vec2::new(0.0, 900.0));
        place(&mut g, Seat(7), p + Vec2::new(-300.0, 0.0));
        let ally_minion = spawn_dummy(&mut g, Some(Team::Blue), p + Vec2::new(0.0, -300.0), 100.0);
        let id = |g: &Game, s: u8| CastTarget::Unit(g.champion_id(Seat(s)));
        let enemy = id(&g, 7);
        assert_eq!(cast(&mut g, Slot::Q, enemy), Err(Reject::InvalidTarget));
        let minion = CastTarget::Unit(ally_minion);
        assert_eq!(cast(&mut g, Slot::Q, minion), Err(Reject::InvalidTarget));
        let far = id(&g, 4);
        assert_eq!(cast(&mut g, Slot::Q, far), Err(Reject::OutOfRange));
        for ok in [id(&g, 3), id(&g, 2)] {
            let me = g.champion_id(VESPER);
            g.unit_mut(me).unwrap().champion_mut().unwrap().ready_at = [0; 4];
            assert_eq!(cast(&mut g, Slot::Q, ok), Ok(()));
        }
    }

    #[test]
    fn enemy_champion_target_checks() {
        let mut g = q_targeting(Targeting::EnemyChampion, 900.0);
        let p = g.champion(VESPER).pos;
        let minion = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(300.0, 0.0), 100.0);
        place(&mut g, Seat(3), p + Vec2::new(0.0, 300.0));
        place(&mut g, Seat(7), p + Vec2::new(-600.0, 0.0));
        place(&mut g, Seat(8), p + Vec2::new(0.0, -1000.0));
        let id = |g: &Game, s: u8| CastTarget::Unit(g.champion_id(Seat(s)));
        for bad in [
            CastTarget::Unit(minion),
            id(&g, 3),
            id(&g, 2),
            ahead(&g, 100.0),
        ] {
            assert_eq!(cast(&mut g, Slot::Q, bad), Err(Reject::InvalidTarget));
        }
        let far = id(&g, 8);
        assert_eq!(cast(&mut g, Slot::Q, far), Err(Reject::OutOfRange));
        let near = id(&g, 7);
        assert_eq!(cast(&mut g, Slot::Q, near), Ok(()));
        let hunt = &g.balance().champion(ChampionKind::Thorn).abilities[Slot::R.index()];
        assert_eq!(hunt.targeting, Targeting::EnemyChampion);
    }

    #[test]
    fn self_cast_takes_no_target() {
        let mut g = q_targeting(Targeting::SelfCast, 0.0);
        let me = CastTarget::Unit(g.champion_id(VESPER));
        assert_eq!(cast(&mut g, Slot::Q, me), Err(Reject::InvalidTarget));
        let p = ahead(&g, 100.0);
        assert_eq!(cast(&mut g, Slot::Q, p), Err(Reject::InvalidTarget));
        assert_eq!(cast(&mut g, Slot::Q, CastTarget::None), Ok(()));
    }

    #[test]
    fn unbuilt_kits_reject_without_cost() {
        let mut g = sandbox();
        learn_all(&mut g, Seat(0));
        let mana = g.champion(Seat(0)).mana;
        let r = cast_as(&mut g, Seat(0), Slot::W, CastTarget::None);
        assert_eq!(r, Err(Reject::NotImplemented));
        let gravel = g.champion_state(Seat(0));
        assert_eq!((g.champion(Seat(0)).mana, gravel.ready_at), (mana, [0; 4]));
    }

    #[test]
    fn casts_resolve_at_the_start_of_the_next_tick() {
        let mut g = vesper_ready(GameConfig::sandbox(0));
        let target = ahead(&g, 500.0);
        cast(&mut g, Slot::Q, target).unwrap();
        assert!(g.projectiles.is_empty());
        g.tick();
        assert_eq!(g.projectiles.len(), 1);
    }

    #[test]
    fn cast_from_a_caster_at_zero_hp_does_nothing() {
        let mut g = vesper_ready(GameConfig::sandbox(0));
        for (slot, d) in [(Slot::Q, 500.0), (Slot::W, 500.0), (Slot::E, 300.0)] {
            let target = ahead(&g, d);
            cast(&mut g, slot, target).unwrap();
        }
        let id = g.champion_id(VESPER);
        let pos = g.champion(VESPER).pos;
        g.apply_damage(id, 10_000.0, DamageType::True, None);
        g.tick();
        assert!(g.projectiles.is_empty() && g.zones.is_empty());
        assert_eq!(g.unit(id).map(|u: &Unit| u.pos), Some(pos));
    }
}
