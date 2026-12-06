//! Ability definitions, cast validation, and level-up rules.

use crate::balance::SummonerBalance;
use crate::champions::gravel::{Charge, Landslide, ShatterStrike, StoneSkin};
use crate::champions::mender::{Bind, Bulwark, Mend, Sanctuary};
use crate::champions::quill::{Focus, Longshot, Tumble, Volley};
use crate::champions::thorn::{Bramble, Hamstring, Hunt, Lunge};
use crate::champions::vesper::{ArcBolt, GravityWell, Starfall};
use crate::combat::{Hit, OnHit};
use crate::effects::Effect;
use crate::game::Game;
use crate::map::MAP_SIZE;
use crate::math::Vec2;
use crate::orders::{CastTarget, Reject};
use crate::stats::{DamageType, hasted_cooldown};
use crate::types::{Role, Seat, Slot, Tick, UnitId, secs};
use crate::unit::{StatusKind, Unit, UnitKind};
use crate::vision;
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
    /// A living allied champion within range other than the caster.
    OtherAllyChampion,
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
    ShatterStrike(ShatterStrike),
    StoneSkin(StoneSkin),
    Charge(Charge),
    Landslide(Landslide),
    Lunge(Lunge),
    Bramble(Bramble),
    Hamstring(Hamstring),
    Hunt(Hunt),
    ArcBolt(ArcBolt),
    GravityWell(GravityWell),
    /// Teleports up to the ability's range; it has no other numbers.
    Blink,
    Starfall(Starfall),
    Volley(Volley),
    Focus(Focus),
    Tumble(Tumble),
    Longshot(Longshot),
    Bind(Bind),
    Mend(Mend),
    Bulwark(Bulwark),
    Sanctuary(Sanctuary),
}

impl AbilityEffect {
    /// Whether the ability dashes or teleports its caster. A rooted caster cannot
    /// cast these, and a caster moves at most once as the casts of a tick resolve.
    pub fn moves_caster(&self) -> bool {
        match self {
            AbilityEffect::Charge(_)
            | AbilityEffect::Lunge(_)
            | AbilityEffect::Hunt(_)
            | AbilityEffect::Blink
            | AbilityEffect::Tumble(_) => true,
            AbilityEffect::ShatterStrike(_)
            | AbilityEffect::StoneSkin(_)
            | AbilityEffect::Landslide(_)
            | AbilityEffect::Bramble(_)
            | AbilityEffect::Hamstring(_)
            | AbilityEffect::ArcBolt(_)
            | AbilityEffect::GravityWell(_)
            | AbilityEffect::Starfall(_)
            | AbilityEffect::Volley(_)
            | AbilityEffect::Focus(_)
            | AbilityEffect::Longshot(_)
            | AbilityEffect::Bind(_)
            | AbilityEffect::Mend(_)
            | AbilityEffect::Bulwark(_)
            | AbilityEffect::Sanctuary(_) => false,
        }
    }

    /// Whether the ability is aimed in a direction from its caster (skillshots and
    /// directional dashes). A point target on the caster gives no direction, so it
    /// is rejected as `InvalidPoint`.
    pub fn directional(&self) -> bool {
        match self {
            AbilityEffect::Charge(_)
            | AbilityEffect::ArcBolt(_)
            | AbilityEffect::Volley(_)
            | AbilityEffect::Tumble(_)
            | AbilityEffect::Longshot(_)
            | AbilityEffect::Bind(_) => true,
            AbilityEffect::ShatterStrike(_)
            | AbilityEffect::StoneSkin(_)
            | AbilityEffect::Landslide(_)
            | AbilityEffect::Lunge(_)
            | AbilityEffect::Bramble(_)
            | AbilityEffect::Hamstring(_)
            | AbilityEffect::Hunt(_)
            | AbilityEffect::GravityWell(_)
            | AbilityEffect::Blink
            | AbilityEffect::Starfall(_)
            | AbilityEffect::Focus(_)
            | AbilityEffect::Mend(_)
            | AbilityEffect::Bulwark(_)
            | AbilityEffect::Sanctuary(_) => false,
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

/// A summoner spell (spec section 6.7): Flash for every seat, Smite for the jungle
/// seat, Heal for the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Summoner {
    Flash,
    Smite,
    Heal,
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
    let jungle = seat.role() == Role::Jungle;
    let available = match spell {
        Summoner::Flash => true,
        Summoner::Smite => jungle,
        Summoner::Heal => !jungle,
    };
    if !available {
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
    if moves && move_pending(game, me) {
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
    let cooldown = match spell {
        Summoner::Flash => b.flash_cooldown_secs,
        Summoner::Smite => b.smite_cooldown_secs,
        Summoner::Heal => b.heal_cooldown_secs,
    };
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

/// `p` pulled back to within `range` of `from` along the same direction, then into
/// the map.
fn pull_in(from: Vec2, p: Vec2, range: f32) -> Vec2 {
    let p = from + (p - from).clamp_length(range);
    Vec2::new(p.x.clamp(0.0, MAP_SIZE), p.y.clamp(0.0, MAP_SIZE))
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
/// dashing, or rooted for an ability that moves the caster); `NotLearned`;
/// `OnCooldown`; `NotEnoughMana`; `Disabled` again for an ability that moves the
/// caster when it already has a move pending (see `move_pending`); then the target:
/// `InvalidTarget` for the wrong kind of target; for a unit, `NotVisible` when the
/// caster's team does not see it (whether it is hidden, dead, removed or never
/// existed), then `InvalidTarget` for the wrong team or kind of unit and
/// `OutOfRange` beyond range; for a point, `InvalidPoint` when it is not finite or,
/// for a directional ability, on the caster. A rejected cast costs nothing.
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
    if stunned_during(me, game.tick) || me.dash.is_some() || (moves && rooted_during(me, game.tick))
    {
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
    if moves && move_pending(game, me) {
        return Err(Reject::Disabled);
    }
    let target = aim(game, me, def, target)?;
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
pub(crate) fn stunned_during(u: &Unit, now: Tick) -> bool {
    u.statuses
        .iter()
        .any(|s| s.kind == StatusKind::Stun && s.expires_at > now)
}

/// Rooted during tick `now`, so unable to start a dash or teleport as the casts
/// resolve.
fn rooted_during(u: &Unit, now: Tick) -> bool {
    u.statuses
        .iter()
        .any(|s| s.kind == StatusKind::Root && s.expires_at > now)
}

/// Whether champion `u` already has a cast or Flash pending that moves it: a
/// champion starts at most one dash or teleport per tick.
fn move_pending(game: &Game, u: &Unit) -> bool {
    let abilities = u
        .champion()
        .map(|c| &game.balance().champion(c.champ).abilities);
    game.casts.iter().any(|c| {
        c.caster == u.id && abilities.is_some_and(|a| a[c.slot.index()].effect.moves_caster())
    }) || game
        .summoners
        .iter()
        .any(|s| s.caster == u.id && s.spell == Summoner::Flash)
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
/// range along the same direction, then into the map. A directional ability's point
/// must not end up on the caster (`InvalidPoint`).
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
        (Targeting::OtherAllyChampion, CastTarget::Unit(id)) => {
            unit_in_range(game, me, def.range, id, |t| {
                t.team == me.team && t.champion().is_some() && t.id != me.id
            })
        }
        (Targeting::Point, CastTarget::Point(p)) => {
            if !(p.x.is_finite() && p.y.is_finite()) {
                return Err(Reject::InvalidPoint);
            }
            let p = pull_in(me.pos, p, def.range);
            // A directional skillshot needs a direction.
            if def.effect.directional() && p == me.pos {
                return Err(Reject::InvalidPoint);
            }
            Ok(CastTarget::Point(p))
        }
        _ => Err(Reject::InvalidTarget),
    }
}

/// A unit target the caster's team sees (else `NotVisible`, see
/// `vision::visible_unit`), that can act and passes `valid` (else `InvalidTarget`),
/// then edge-to-edge within `range` (else `OutOfRange`).
fn unit_in_range(
    game: &Game,
    me: &Unit,
    range: f32,
    id: UnitId,
    valid: impl Fn(&Unit) -> bool,
) -> Result<CastTarget, Reject> {
    let team = me.team.expect("champions have a team");
    let t = vision::visible_unit(game, team, id)?;
    if !(t.can_act() && valid(t)) {
        return Err(Reject::InvalidTarget);
    }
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
    use crate::orders::{Action, Command, WardKind};
    use crate::stats::{DamageType, StatMods, Stats};
    use crate::testkit::*;
    use crate::types::{Team, secs};
    use crate::unit::UnitKind;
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

    /// Raises `seat`'s champion to `level`, with a skill point for each level gained.
    fn reach_level(g: &mut Game, seat: Seat, level: u8) {
        let b = g.balance().economy.clone();
        let c = g.champion_state(seat);
        let xp: f32 = (c.level..level).map(|l| xp_to_next(&b, l)).sum::<f32>() - c.xp;
        grant_xp(g, seat, xp);
        assert_eq!(g.champion_state(seat).level, level);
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
        reach_level(&mut g, VESPER, 3);
        assert_eq!(g.champion_state(VESPER).skill_points, 2);
        assert_eq!(level_up(&mut g, Slot::Q), Ok(()));
        assert_eq!(level_up(&mut g, Slot::Q), Err(Reject::CannotLevelYet));
        assert_eq!(level_up(&mut g, Slot::R), Err(Reject::CannotLevelYet));
        reach_level(&mut g, VESPER, 6);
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
        // Red's wards: Blue sees a sentry, but not a stealth ward without a sentry.
        let sentry = spawn_ward(&mut g, Seat(5), WardKind::Sentry, p + Vec2::new(150.0, 0.0));
        let stealth = spawn_ward(
            &mut g,
            Seat(5),
            WardKind::Stealth,
            p + Vec2::new(150.0, 150.0),
        );
        let gone = spawn_ward(
            &mut g,
            Seat(5),
            WardKind::Stealth,
            p + Vec2::new(150.0, -150.0),
        );
        g.units.retain(|u| u.id != gone);
        let me = g.champion_id(VESPER);
        let unit = CastTarget::Unit;
        let point = CastTarget::Point(p);
        for bad in [me, ally, tower, dying, sentry] {
            assert_eq!(cast(&mut g, Slot::Q, unit(bad)), Err(Reject::InvalidTarget));
        }
        for unseen in [stealth, gone, UnitId(999_999)] {
            let got = cast(&mut g, Slot::Q, unit(unseen));
            assert_eq!(got, Err(Reject::NotVisible), "{unseen:?}");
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
        // Beyond range but in sight along the bot lane.
        place(&mut g, Seat(8), p + Vec2::new(1000.0, 0.0));
        assert!(crate::vision::is_visible(
            &g,
            Team::Blue,
            g.champion_id(Seat(8))
        ));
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

    fn flash(g: &mut Game, seat: Seat, to: Vec2) -> Result<(), Reject> {
        g.issue(seat, Command::Act(Action::Flash(to)))
    }

    fn smite(g: &mut Game, seat: Seat, target: UnitId) -> Result<(), Reject> {
        g.issue(seat, Command::Act(Action::Smite(target)))
    }

    fn heal(g: &mut Game, seat: Seat) -> Result<(), Reject> {
        g.issue(seat, Command::Act(Action::Heal))
    }

    fn east(d: f32) -> Vec2 {
        Vec2::new(d, 0.0)
    }

    fn hp(g: &Game, id: UnitId) -> f32 {
        g.unit(id).unwrap().hp
    }

    /// A point too far to square in `f32` still gives the direction.
    #[test]
    fn flash_toward_a_huge_point_moves_400() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, VESPER, p);
        assert_eq!(flash(&mut g, VESPER, Vec2::new(f32::MAX, p.y)), Ok(()));
        g.tick();
        assert_eq!(g.champion(VESPER).pos, p + east(400.0));
    }

    #[test]
    fn flash_moves_400_and_crosses_walls() {
        let mut g = sandbox();
        assert_eq!(g.balance().summoners.flash_range, 400.0);
        let p = open_point(0);
        place(&mut g, VESPER, p);
        assert_eq!(flash(&mut g, VESPER, p + east(1000.0)), Ok(()));
        g.tick();
        assert_eq!(g.champion(VESPER).pos, p + east(400.0));

        // Over the Titan pit wall between its Blue and centre openings.
        let (south, north) = (Vec2::new(4200.0, 6850.0), Vec2::new(4200.0, 7250.0));
        let grid = &g.map.grid;
        assert!(grid.is_walkable(south) && grid.is_walkable(north));
        assert!(!grid.line_of_sight(south, north));
        place(&mut g, Seat(3), south);
        assert_eq!(flash(&mut g, Seat(3), north), Ok(()));
        g.tick();
        assert_eq!(g.champion(Seat(3)).pos, north);

        // Into a wall block spanning x 2450 to 3150: lands on the near side, on the
        // line back toward the caster.
        let west = Vec2::new(2150.0, 5800.0);
        let grid = &g.map.grid;
        assert!(grid.is_walkable(west) && !grid.is_walkable(west + east(400.0)));
        place(&mut g, Seat(4), west);
        assert_eq!(flash(&mut g, Seat(4), west + east(400.0)), Ok(()));
        g.tick();
        let landed = g.champion(Seat(4)).pos;
        assert!(g.map.grid.is_walkable(landed), "{landed:?}");
        assert!(
            landed.y == west.y && landed.x > west.x + 200.0 && landed.x < 2450.0,
            "{landed:?}"
        );
    }

    #[test]
    fn flash_cooldown_300s() {
        let mut g = vesper_ready(GameConfig::sandbox(0));
        assert_eq!(g.balance().summoners.flash_cooldown_secs, 300.0);
        // Ability haste does not shorten summoner spells.
        let haste = StatMods {
            flat: Stats {
                ability_haste: 100.0,
                ..Stats::default()
            },
            ..StatMods::default()
        };
        let id = g.champion_id(VESPER);
        apply_status(&mut g, id, StatusKind::Mods(haste), 1000.0, None);
        g.tick();
        let p = g.champion(VESPER).pos;
        assert_eq!(flash(&mut g, VESPER, p + east(300.0)), Ok(()));
        let ready_at = g.tick + secs(300.0);
        assert_eq!(g.champion_state(VESPER).flash_ready_at, ready_at);
        // A second Flash before the first resolves is on cooldown, not disabled.
        assert_eq!(flash(&mut g, VESPER, p), Err(Reject::OnCooldown));
        g.advance(ready_at - g.tick - 1);
        let p = g.champion(VESPER).pos;
        assert_eq!(
            flash(&mut g, VESPER, p + east(300.0)),
            Err(Reject::OnCooldown)
        );
        g.tick();
        assert_eq!(flash(&mut g, VESPER, p + east(300.0)), Ok(()));
    }

    #[test]
    fn flash_needs_mobility_and_one_move_per_tick() {
        let mut g = vesper_ready(GameConfig::sandbox(0));
        let id = g.champion_id(VESPER);
        let p = g.champion(VESPER).pos;
        let paid_nothing = |g: &Game| {
            let c = g.champion_state(VESPER);
            c.flash_ready_at == 0 && c.ready_at == [0; 4]
        };
        for cc in [StatusKind::Root, StatusKind::Stun] {
            apply_status(&mut g, id, cc, 1.0, None);
            assert_eq!(
                flash(&mut g, VESPER, p + east(300.0)),
                Err(Reject::Disabled)
            );
            run_secs(&mut g, 1.0);
        }
        let nan = Vec2::new(f32::NAN, 0.0);
        assert_eq!(flash(&mut g, VESPER, nan), Err(Reject::InvalidPoint));
        assert!(paid_nothing(&g));
        // A pending Flash is the caster's one move this tick, and the other way round.
        assert_eq!(flash(&mut g, VESPER, p + east(300.0)), Ok(()));
        let (blink, bolt) = (ahead(&g, 200.0), ahead(&g, 500.0));
        assert_eq!(cast(&mut g, Slot::E, blink), Err(Reject::Disabled));
        assert_eq!(cast(&mut g, Slot::Q, bolt), Ok(()));
        g.tick();
        assert_eq!(g.champion(VESPER).pos, p + east(300.0));
        let blink = ahead(&g, 200.0);
        assert_eq!(cast(&mut g, Slot::E, blink), Ok(()));
        g.unit_mut(id)
            .unwrap()
            .champion_mut()
            .unwrap()
            .flash_ready_at = 0;
        assert_eq!(flash(&mut g, VESPER, p), Err(Reject::Disabled));
        // A repeat Blink is on cooldown, not disabled.
        assert_eq!(cast(&mut g, Slot::E, blink), Err(Reject::OnCooldown));
        // Dead beats everything.
        g.apply_damage(id, 10_000.0, DamageType::True, None);
        assert_eq!(flash(&mut g, VESPER, p), Err(Reject::Dead));
    }

    #[test]
    fn smite_only_jungler_only_monsters_and_minions() {
        let mut g = sandbox();
        let b = g.balance().summoners.clone();
        assert_eq!(
            (b.smite_damage, b.smite_range, b.smite_cooldown_secs),
            (450.0, 500.0, 60.0)
        );
        let thorn = Seat(1);
        let p = open_point(0);
        place(&mut g, thorn, p);
        let c = &g.balance().combat;
        let reach = b.smite_range + c.champion_radius + c.minion_radius;
        let minion = spawn_dummy(&mut g, Some(Team::Red), p + east(reach), 1000.0);
        let far = spawn_dummy(&mut g, Some(Team::Red), p - east(reach + 1.0), 1000.0);
        let ally = spawn_dummy(&mut g, Some(Team::Blue), p + Vec2::new(0.0, 200.0), 1000.0);
        let monster = spawn_monster(&mut g, p - Vec2::new(0.0, 200.0), 1000.0);
        place(&mut g, Seat(6), p + Vec2::new(200.0, 200.0));
        let tower = g
            .units
            .iter()
            .find(|u| u.team == Some(Team::Red) && matches!(u.kind, UnitKind::Structure(_)))
            .unwrap()
            .id;
        for seat in [0, 2, 3, 4, 5, 7, 8, 9].map(Seat) {
            assert_eq!(smite(&mut g, seat, minion), Err(Reject::NotAvailable));
        }
        let enemy = g.champion_id(Seat(6));
        let me = g.champion_id(thorn);
        for bad in [enemy, tower, ally, me] {
            assert_eq!(smite(&mut g, thorn, bad), Err(Reject::InvalidTarget));
        }
        let unknown = smite(&mut g, thorn, UnitId(999_999));
        assert_eq!(unknown, Err(Reject::NotVisible));
        assert_eq!(smite(&mut g, thorn, far), Err(Reject::OutOfRange));
        assert_eq!(g.champion_state(thorn).spell_ready_at, 0);
        assert_eq!(smite(&mut g, thorn, minion), Ok(()));
        assert_eq!(g.champion_state(thorn).spell_ready_at, g.tick + secs(60.0));
        assert_eq!(smite(&mut g, thorn, monster), Err(Reject::OnCooldown));
        // Red's jungler smites Blue's minions.
        assert_eq!(smite(&mut g, Seat(6), ally), Ok(()));
        g.tick();
        assert_eq!(hp(&g, minion), 1000.0 - 450.0);

        // On a monster, and rising with level.
        reach_level(&mut g, thorn, 5);
        assert_eq!(smite_damage(&b, 5), 450.0 + 4.0 * b.smite_damage_per_level);
        g.unit_mut(me)
            .unwrap()
            .champion_mut()
            .unwrap()
            .spell_ready_at = 0;
        assert_eq!(smite(&mut g, thorn, monster), Ok(()));
        g.tick();
        assert_eq!(hp(&g, monster), 1000.0 - smite_damage(&b, 5));
    }

    #[test]
    fn tied_heals_agree_in_both_issue_orders() {
        let p = open_point(0);
        // Each side's healer has two allies tied for the lowest HP fraction.
        let layout = [
            (Seat(0), 0.0),
            (Seat(2), 300.0),
            (Seat(3), -300.0),
            (Seat(5), 1000.0),
            (Seat(7), 1300.0),
            (Seat(8), 700.0),
        ];
        for seed in 0..16 {
            let outcome = |healers: [Seat; 2]| {
                let mut g = Game::new(GameConfig::sandbox(seed));
                for (seat, x) in layout {
                    place(&mut g, seat, p + east(x));
                    let id = g.champion_id(seat);
                    let u = g.unit_mut(id).unwrap();
                    u.hp = u.stats.max_hp / 2.0;
                }
                for seat in healers {
                    heal(&mut g, seat).unwrap();
                }
                g.tick();
                layout.map(|(seat, _)| g.champion(seat).hp)
            };
            let blue_first = outcome([Seat(0), Seat(5)]);
            assert_eq!(blue_first, outcome([Seat(5), Seat(0)]), "seed {seed}");
        }
    }

    #[test]
    fn heal_heals_self_and_lowest_ally() {
        let mut g = sandbox();
        let b = g.balance().summoners.clone();
        assert_eq!((b.heal_range, b.heal_cooldown_secs), (800.0, 240.0));
        let amount = heal_amount(&b, 1);
        assert_eq!(amount, b.heal_amount);
        let p = open_point(0);
        let reach = b.heal_range + 2.0 * g.balance().combat.champion_radius;
        // Gravel heals. Quill is the lowest ally in reach: Mender is lower but out of
        // reach, and Red Gravel is lower still but an enemy.
        let spots = [
            (Seat(0), p, 0.5),
            (Seat(1), p - Vec2::new(0.0, 300.0), 1.0),
            (Seat(2), p + east(reach), 0.4),
            (Seat(3), p - east(300.0), 0.3),
            (Seat(4), p + Vec2::new(0.0, reach + 1.0), 0.1),
            (Seat(5), p + Vec2::new(0.0, 300.0), 0.05),
        ];
        for (seat, at, frac) in spots {
            place(&mut g, seat, at);
            let id = g.champion_id(seat);
            let u = g.unit_mut(id).unwrap();
            u.hp = u.stats.max_hp * frac;
        }
        assert_eq!(heal(&mut g, Seat(1)), Err(Reject::NotAvailable));
        assert_eq!(heal(&mut g, Seat(6)), Err(Reject::NotAvailable));
        let before = spots.map(|(seat, ..)| g.champion(seat).hp);
        assert_eq!(heal(&mut g, Seat(0)), Ok(()));
        assert_eq!(heal(&mut g, Seat(0)), Err(Reject::OnCooldown));
        assert_eq!(
            g.champion_state(Seat(0)).spell_ready_at,
            g.tick + secs(240.0)
        );
        g.tick();
        for ((seat, ..), hp_before) in spots.iter().zip(before) {
            let id = g.champion_id(*seat);
            let healed = if [Seat(0), Seat(3)].contains(seat) {
                amount
            } else {
                0.0
            };
            let max = g.champion(*seat).stats.max_hp;
            let expected = (hp_before + regen(&g, id, 1)).min(max) + healed;
            assert_close(g.champion(*seat).hp, expected);
        }

        // An exact tie for the lowest goes either way across seeds; exactly one is healed.
        let mut healed = [false; 2];
        for seed in 0..16 {
            let mut g = Game::new(GameConfig::sandbox(seed));
            place(&mut g, Seat(0), p);
            let tied = [Seat(2), Seat(3)];
            for (seat, at) in tied.into_iter().zip([p + east(300.0), p - east(300.0)]) {
                place(&mut g, seat, at);
                let id = g.champion_id(seat);
                let u = g.unit_mut(id).unwrap();
                u.hp = u.stats.max_hp / 2.0;
            }
            let half = tied.map(|s| g.champion(s).hp);
            heal(&mut g, Seat(0)).unwrap();
            g.tick();
            let gained = [0, 1].map(|i| g.champion(tied[i]).hp - half[i] > 1.0);
            assert!(gained[0] != gained[1], "seed {seed}: {gained:?}");
            healed[usize::from(gained[1])] = true;
        }
        assert_eq!(healed, [true, true]);

        // With no ally in reach, only the caster is healed.
        let mut g = sandbox();
        place(&mut g, Seat(0), p);
        place(&mut g, Seat(2), p + east(reach + 1.0));
        for seat in [Seat(0), Seat(2)] {
            let id = g.champion_id(seat);
            g.unit_mut(id).unwrap().hp = 200.0;
        }
        heal(&mut g, Seat(0)).unwrap();
        g.tick();
        let (gravel, vesper) = (g.champion_id(Seat(0)), g.champion_id(Seat(2)));
        assert_close(hp(&g, gravel), 200.0 + regen(&g, gravel, 1) + amount);
        assert_close(hp(&g, vesper), 200.0 + regen(&g, vesper, 1));
    }

    #[test]
    fn recall_issued_after_a_cast_or_flash_ends_when_it_resolves() {
        let p = open_point(0);
        let casts = [
            Action::Cast {
                slot: Slot::E,
                target: CastTarget::Point(p + Vec2::new(400.0, 0.0)),
            },
            Action::Flash(p + Vec2::new(0.0, 300.0)),
        ];
        for cast in casts {
            let mut g = sandbox();
            place(&mut g, VESPER, p);
            learn_all(&mut g, VESPER);
            g.issue(VESPER, Command::Act(cast)).unwrap();
            g.issue(VESPER, Command::Act(Action::Recall)).unwrap();
            g.tick();
            let c = g.champion_state(VESPER);
            assert_eq!(c.recall_done_at, None, "{cast:?}");
        }
    }
}
