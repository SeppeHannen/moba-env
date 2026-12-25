//! `Game::state_hash`, a fingerprint of all simulation state, so a replay can check
//! that re-simulating its commands reaches the state it recorded.
//!
//! Values feed the hasher through `Fingerprint` as fixed-width words: an option as a
//! presence flag and then its value, a list as its length and then its items, and an
//! enum as its variant number and then its fields, so two different states never feed
//! the same words. Every struct is unpacked field by field, so a field added later
//! fails to compile here until it is hashed or listed as left out.

use crate::abilities::{
    AbilityDef, AbilityEffect, CastOrigin, PendingCast, PendingSummoner, Summoner, Targeting,
};
use crate::balance::{
    Balance, CombatBalance, ControllerBalance, EconomyBalance, JungleBalance, MinionBalance,
    MonsterDef, ShopBalance, StructureBalance, SummonerBalance, VisionBalance,
};
use crate::champions::gravel::{Charge, Landslide, ShatterStrike, StoneSkin};
use crate::champions::mender::{Bind, Bulwark, Mend, Sanctuary};
use crate::champions::quill::{Focus, Longshot, Tumble, Volley};
use crate::champions::thorn::{Bramble, Hamstring, Hunt, Lunge};
use crate::champions::vesper::{ArcBolt, GravityWell, Starfall};
use crate::champions::{ChampionDef, ChampionKind};
use crate::combat::{Hit, OnHit, Projectile, ProjectileKind};
use crate::effects::{Area, Dash, DashDest, LineHits, Strike, Zone, ZoneEffect};
use crate::events::Event;
use crate::game::{EndReason, Game, GameConfig, Outcome, Ping, TeamStats};
use crate::hash::StateHasher;
use crate::items::{ItemDef, ItemId, ItemSlot};
use crate::jungle::JungleState;
use crate::map::{CampId, Objective, StructureKind, TowerTier};
use crate::math::Vec2;
use crate::orders::{CastTarget, PingKind, StandingOrder, WardKind};
use crate::stats::{DamageType, StatMods, Stats};
use crate::types::{Lane, Seat, Slot, Team, UnitId};
use crate::unit::{
    AttackState, ChampionLog, ChampionState, MinionKind, MinionState, MonsterKind, MonsterState,
    Status, StatusKind, StructureState, Unit, UnitKind, WardState,
};

/// Feeds each value to `h` in turn.
macro_rules! feed {
    ($h:expr; $($v:expr),* $(,)?) => {{
        $($v.fingerprint($h);)*
    }};
}

/// Fingerprints structs as their fields in order, every field named.
macro_rules! fingerprint_fields {
    ($($t:ident { $($f:ident),* $(,)? })*) => {$(
        impl Fingerprint for $t {
            fn fingerprint(&self, h: &mut StateHasher) {
                let $t { $($f),* } = self;
                feed!(h; $($f),*);
            }
        }
    )*};
}

/// Fingerprints enums without fields as their variant number.
macro_rules! fingerprint_variant_number {
    ($($t:ty),* $(,)?) => {$(
        impl Fingerprint for $t {
            fn fingerprint(&self, h: &mut StateHasher) {
                h.u32(*self as u32);
            }
        }
    )*};
}

impl Game {
    /// Fingerprint of all simulation state: everything that carries from one tick to
    /// the next, so two games that would play on differently hash apart.
    ///
    /// It covers the tick; the config's seed, time cap, spawn switches, and every
    /// balance value (hashed on each call rather than cached, since `config.balance`
    /// is public and a cached fingerprint could go stale); every unit, field by field
    /// (its kind's state, statuses, attack state, path, dash, base and effective
    /// stats, and which teams see it); projectiles, zones, pending casts, summoner
    /// spells, hits, and killing blows; events and pings; the outcome; team totals and
    /// jungle timers; the next unit id and each seat's champion id; and per team, its
    /// sightings, its vision sources, and the units it saw go.
    ///
    /// The drill seat and lane are hashed. Presentation history and passive income
    /// diagnostics are outputs only. The hash also omits the map, which is always the standard map and never changes;
    /// the tie key, which `Game::new` derives from the hashed seed; and each team's
    /// sighting index, the inverse of its first-seen order, which is hashed. The tie
    /// key caches the seed: ties are keyed by the seed at construction, so
    /// `config.seed` must not change after `Game::new`. Apart from it, no field is
    /// left out as a cache: effective stats, visibility, vision sources, and the units
    /// seen going are each read by commands or by the next tick before that tick
    /// recomputes them.
    pub fn state_hash(&self) -> u64 {
        let Game {
            tick,
            config,
            map: _,
            units,
            projectiles,
            zones,
            events,
            pings,
            outcome,
            teams,
            jungle,
            next_id,
            champion_ids,
            minion_death_grace,
            killing_blows,
            casts,
            summoners,
            pending_hits,
            sightings,
            vision_sources,
            seen_going,
            // Pure output, never read by game mechanics.
            history: _,
            drill,
            tie_key: _,
        } = self;
        let GameConfig {
            seed,
            max_game_secs,
            player_controls,
            spawn_waves,
            spawn_jungle,
            spawn_objectives,
            balance,
        } = config;
        let h = &mut StateHasher::new();
        // Separate player rules from the scripted domain.
        if *player_controls {
            feed!(h; 0x41524e31_u32, true, minion_death_grace);
        }
        if let Some(exercise) = drill {
            feed!(h; 0x4641524d_u32, exercise.seat, exercise.lane);
        }
        feed!(h; tick, seed, max_game_secs, spawn_waves, spawn_jungle, spawn_objectives);
        feed!(h; balance, units, projectiles, zones, events, pings, outcome, teams);
        feed!(h; jungle, next_id, champion_ids, killing_blows, casts, summoners, pending_hits);
        feed!(h; sightings, vision_sources, seen_going);
        h.finish()
    }
}

/// A value that feeds the state hash.
pub(crate) trait Fingerprint {
    fn fingerprint(&self, h: &mut StateHasher);
}

impl Fingerprint for u8 {
    fn fingerprint(&self, h: &mut StateHasher) {
        h.u32(u32::from(*self));
    }
}

impl Fingerprint for u16 {
    fn fingerprint(&self, h: &mut StateHasher) {
        h.u32(u32::from(*self));
    }
}

impl Fingerprint for u32 {
    fn fingerprint(&self, h: &mut StateHasher) {
        h.u32(*self);
    }
}

impl Fingerprint for u64 {
    fn fingerprint(&self, h: &mut StateHasher) {
        h.u64(*self);
    }
}

impl Fingerprint for usize {
    fn fingerprint(&self, h: &mut StateHasher) {
        h.u64(*self as u64);
    }
}

impl Fingerprint for f32 {
    fn fingerprint(&self, h: &mut StateHasher) {
        h.f32(*self);
    }
}

impl Fingerprint for bool {
    fn fingerprint(&self, h: &mut StateHasher) {
        h.bool(*self);
    }
}

impl Fingerprint for str {
    fn fingerprint(&self, h: &mut StateHasher) {
        h.u64(self.len() as u64);
        h.bytes(self.as_bytes());
    }
}

impl<T: Fingerprint> Fingerprint for Option<T> {
    fn fingerprint(&self, h: &mut StateHasher) {
        h.bool(self.is_some());
        if let Some(v) = self {
            v.fingerprint(h);
        }
    }
}

impl<T: Fingerprint> Fingerprint for Vec<T> {
    fn fingerprint(&self, h: &mut StateHasher) {
        h.u64(self.len() as u64);
        for v in self {
            v.fingerprint(h);
        }
    }
}

/// Fixed length, so no length word.
impl<T: Fingerprint, const N: usize> Fingerprint for [T; N] {
    fn fingerprint(&self, h: &mut StateHasher) {
        for v in self {
            v.fingerprint(h);
        }
    }
}

impl<A: Fingerprint, B: Fingerprint> Fingerprint for (A, B) {
    fn fingerprint(&self, h: &mut StateHasher) {
        feed!(h; self.0, self.1);
    }
}

impl<A: Fingerprint, B: Fingerprint, C: Fingerprint> Fingerprint for (A, B, C) {
    fn fingerprint(&self, h: &mut StateHasher) {
        feed!(h; self.0, self.1, self.2);
    }
}

impl Fingerprint for UnitId {
    fn fingerprint(&self, h: &mut StateHasher) {
        let UnitId(id) = self;
        id.fingerprint(h);
    }
}

impl Fingerprint for Seat {
    fn fingerprint(&self, h: &mut StateHasher) {
        let Seat(seat) = self;
        seat.fingerprint(h);
    }
}

impl Fingerprint for CampId {
    fn fingerprint(&self, h: &mut StateHasher) {
        let CampId(camp) = self;
        camp.fingerprint(h);
    }
}

fingerprint_variant_number!(
    ChampionKind,
    DamageType,
    EndReason,
    ItemId,
    Lane,
    LineHits,
    MinionKind,
    MonsterKind,
    Objective,
    PingKind,
    Slot,
    Summoner,
    Targeting,
    Team,
    TowerTier,
    WardKind,
);

fingerprint_fields! {
    Vec2 { x, y }
    Stats {
        max_hp,
        hp_regen,
        max_mana,
        mana_regen,
        ad,
        ap,
        armor,
        mr,
        attack_speed,
        attack_range,
        move_speed,
        ability_haste,
    }
    StatMods {
        flat,
        attack_speed_pct,
        move_speed_pct,
        mana_regen_pct,
        damage_dealt_pct,
        damage_taken_pct,
    }
    Unit {
        id,
        team,
        kind,
        pos,
        radius,
        hp,
        mana,
        base,
        stats,
        statuses,
        attack,
        path,
        path_goal,
        repath_at,
        dash,
        alive,
        visible_to,
    }
    ChampionState {
        seat,
        champ,
        level,
        xp,
        gold,
        skill_points,
        ranks,
        ready_at,
        flash_ready_at,
        spell_ready_at,
        items,
        ward_charges,
        ward_recharge_at,
        order,
        attack_seen,
        respawn_at,
        recall_done_at,
        last_damaged_by,
        damage_log,
        last_champion_damage,
        log,
    }
    ChampionLog {
        kills,
        deaths,
        assists,
        minion_kills,
        monster_kills,
        damage_to_champions,
        gold_earned,
    }
    ItemSlot { id, count }
    StructureState { kind, respawn_at, ramp, last_target }
    MinionState { kind, wave, file_offset, lane, waypoint, aggro_target, leash_origin, returning_since }
    MonsterState { kind, camp, home, leash_target, attackers, resetting }
    WardState { kind, owner, expires_at }
    Status { kind, expires_at, source }
    AttackState { target, windup_done_at, next_attack_at }
    Dash { dest, speed, strike }
    CastOrigin {slot, release}
    Strike { cast, damage, missing_hp_ratio, dtype, on_hit }
    Projectile { owner, team, pos, speed, kind }
    Zone {
        cast, team,
        area,
        starts_at,
        ends_at,
        pulse_every,
        next_pulse,
        effect,
        source,
        follows_source,
    }
    Hit { cast, source, target, damage, dtype, on_hit }
    PendingCast { caster, slot, rank, target, release_at }
    PendingSummoner { caster, spell, target }
    Ping { seat, pos, kind, tick }
    Outcome { winner, reason, tick }
    TeamStats { gold_earned, structures_destroyed, kills, ember_stacks }
    JungleState { camp_spawn_at, objective_spawn_at }
}

impl Fingerprint for UnitKind {
    fn fingerprint(&self, h: &mut StateHasher) {
        match self {
            UnitKind::Champion(c) => feed!(h; 0u32, c),
            UnitKind::Minion(m) => feed!(h; 1u32, m),
            UnitKind::Structure(s) => feed!(h; 2u32, s),
            UnitKind::Monster(m) => feed!(h; 3u32, m),
            UnitKind::Ward(w) => feed!(h; 4u32, w),
        }
    }
}

impl Fingerprint for StructureKind {
    fn fingerprint(&self, h: &mut StateHasher) {
        match self {
            StructureKind::Tower { lane, tier } => feed!(h; 0u32, lane, tier),
            StructureKind::CoreTower { index } => feed!(h; 1u32, index),
            StructureKind::Barracks { lane } => feed!(h; 2u32, lane),
            StructureKind::Core => feed!(h; 3u32),
        }
    }
}

impl Fingerprint for StatusKind {
    fn fingerprint(&self, h: &mut StateHasher) {
        match self {
            StatusKind::Slow(fraction) => feed!(h; 0u32, fraction),
            StatusKind::Root => feed!(h; 1u32),
            StatusKind::Stun => feed!(h; 2u32),
            StatusKind::Airborne { duration } => feed!(h; 12u32, duration),
            StatusKind::Shield(amount) => feed!(h; 3u32, amount),
            StatusKind::Mods(mods) => feed!(h; 4u32, mods),
            StatusKind::Burn { dps } => feed!(h; 5u32, dps),
            StatusKind::Revealed => feed!(h; 6u32),
            StatusKind::HealOverTime { per_sec } => feed!(h; 7u32, per_sec),
            StatusKind::HasteBuff(mods) => feed!(h; 8u32, mods),
            StatusKind::FuryBuff {
                burn_dps,
                slow,
                secs,
            } => feed!(h; 9u32, burn_dps, slow, secs),
            StatusKind::TitanBlessing(mods) => feed!(h; 10u32, mods),
            StatusKind::EmpoweredAttack {
                bonus,
                slow,
                slow_secs,
            } => feed!(h; 11u32, bonus, slow, slow_secs),
        }
    }
}

impl Fingerprint for StandingOrder {
    fn fingerprint(&self, h: &mut StateHasher) {
        match self {
            StandingOrder::Hold => feed!(h; 0u32),
            StandingOrder::MoveTo(p) => feed!(h; 1u32, p),
            StandingOrder::AttackUnit { target, cast } => feed!(h; 2u32, target, cast),
            StandingOrder::AttackMove(p) => feed!(h; 3u32, p),
            StandingOrder::Farm(lane) => feed!(h; 4u32, lane),
            StandingOrder::Push(lane) => feed!(h; 5u32, lane),
            StandingOrder::ClearCamp(camp) => feed!(h; 6u32, camp),
            StandingOrder::TakeObjective(o) => feed!(h; 7u32, o),
            StandingOrder::Follow(seat) => feed!(h; 8u32, seat),
            StandingOrder::Retreat => feed!(h; 9u32),
        }
    }
}

impl Fingerprint for CastTarget {
    fn fingerprint(&self, h: &mut StateHasher) {
        match self {
            CastTarget::None => feed!(h; 0u32),
            CastTarget::Unit(id) => feed!(h; 1u32, id),
            CastTarget::Point(p) => feed!(h; 2u32, p),
        }
    }
}

impl Fingerprint for DashDest {
    fn fingerprint(&self, h: &mut StateHasher) {
        match self {
            DashDest::Point { to, stop_at } => feed!(h; 0u32, to, stop_at),
            DashDest::Unit(id) => feed!(h; 1u32, id),
        }
    }
}

impl Fingerprint for OnHit {
    fn fingerprint(&self, h: &mut StateHasher) {
        match self {
            OnHit::None => feed!(h; 0u32),
            OnHit::Status { kind, secs } => feed!(h; 1u32, kind, secs),
            OnHit::HealSource {
                base,
                champion_or_monster,
            } => feed!(h; 2u32, base, champion_or_monster),
            OnHit::Statuses(statuses) => feed!(h; 3u32, statuses),
            OnHit::MinionDeathGrace => feed!(h; 4u32),
        }
    }
}

impl Fingerprint for ProjectileKind {
    fn fingerprint(&self, h: &mut StateHasher) {
        match self {
            ProjectileKind::Homing {
                target,
                damage,
                dtype,
                on_hit,
            } => feed!(h; 0u32, target, damage, dtype, on_hit),
            ProjectileKind::Line {
                cast,
                dir,
                remaining,
                width,
                hits,
                damage,
                dtype,
                on_hit,
            } => feed!(h; 1u32, cast, dir, remaining, width, hits, damage, dtype, on_hit),
        }
    }
}

impl Fingerprint for Area {
    fn fingerprint(&self, h: &mut StateHasher) {
        match self {
            Area::Circle { center, radius } => feed!(h; 0u32, center, radius),
            Area::Rect {
                from,
                dir,
                length,
                width,
            } => feed!(h; 1u32, from, dir, length, width),
        }
    }
}

impl Fingerprint for ZoneEffect {
    fn fingerprint(&self, h: &mut StateHasher) {
        match self {
            ZoneEffect::Damage {
                amount,
                dtype,
                on_hit,
            } => feed!(h; 0u32, amount, dtype, on_hit),
            ZoneEffect::Heal {
                amount,
                damage_reduction,
            } => feed!(h; 1u32, amount, damage_reduction),
        }
    }
}

impl Fingerprint for Event {
    fn fingerprint(&self, h: &mut StateHasher) {
        match self {
            Event::ChampionKilled {
                victim,
                killer,
                assists,
            } => feed!(h; 0u32, victim, killer, assists),
            Event::StructureDestroyed { team, kind, by } => feed!(h; 1u32, team, kind, by),
            Event::ObjectiveSpawned(o) => feed!(h; 2u32, o),
            Event::ObjectiveKilled {
                objective,
                team,
                by,
            } => feed!(h; 3u32, objective, team, by),
            Event::BarracksRespawned { team, lane } => feed!(h; 4u32, team, lane),
            Event::GameOver(outcome) => feed!(h; 5u32, outcome),
        }
    }
}

// The balance: every tunable, so games under one version but edited values hash apart.
fingerprint_fields! {
    Balance {
        version,
        champions,
        combat,
        structures,
        economy,
        minions,
        summoners,
        jungle,
        items,
        shop,
        vision,
        controller,
    }
    ChampionDef { base, growth, ranged, projectile_speed, windup_frac, abilities }
    AbilityDef { name, targeting, range, cooldown, mana, effect }
    ShatterStrike { bonus, ad_ratio, slow, slow_secs, window_secs }
    StoneSkin { shield, hp_ratio, armor, duration_secs }
    Charge { damage, ad_ratio, speed, stun_secs }
    Landslide { damage, ad_ratio, radius, delay_secs, stun_secs }
    Lunge { damage, ad_ratio, speed }
    Bramble { damage, ad_ratio, radius, heal, heal_champion_or_monster }
    Hamstring { damage, ad_ratio, slow, slow_secs }
    Hunt { damage, ad_ratio, missing_hp_ratio, speed }
    ArcBolt { damage, ap_ratio, speed, width }
    GravityWell { damage, ap_ratio, radius, delay_secs, stun_secs }
    Starfall { damage, ap_ratio, radius, duration_secs, pulses }
    Volley { damage, ad_ratio, width }
    Focus { attack_speed_pct, duration_secs }
    Tumble { speed }
    Longshot { damage, ad_ratio, speed, width }
    Bind { damage, ap_ratio, speed, width, root_secs }
    Mend { heal, ap_ratio }
    Bulwark { shield, ap_ratio, duration_secs, move_speed_pct }
    Sanctuary { heal, ap_ratio, radius, duration_secs, pulses, damage_reduction }
    CombatBalance {
        champion_radius,
        minion_radius,
        large_minion_radius,
        tower_radius,
        barracks_radius,
        core_radius,
        small_monster_radius,
        buff_monster_radius,
        epic_monster_radius,
        ward_radius,
        minion_projectile_speed,
        min_move_speed,
        max_attack_speed,
    }
    StructureBalance {
        tower,
        core_tower,
        barracks,
        core,
        tower_projectile_speed,
        tower_minion_damage_frac,
        tower_champion_damage,
        tower_ramp_step,
        tower_ramp_max,
        tower_aggro_secs,
        barracks_respawn_secs,
        fountain_regen_frac,
        fountain_dps,
    }
    EconomyBalance {
        starting_gold,
        passive_gold_per_sec,
        passive_gold_start_secs,
        minion_gold,
        kill_gold,
        assist_pool,
        assist_window_secs,
        tower_gold_each,
        barracks_gold_each,
        minion_xp,
        xp_share_radius,
        xp_share_factor,
        xp_base,
        xp_step,
        kill_xp_base,
        kill_xp_per_level,
        respawn_base_secs,
        respawn_per_level_secs,
        respawn_late_start_mins,
        respawn_late_per_min,
    }
    MinionBalance {
        first_wave_secs,
        wave_interval_secs,
        melee_per_wave,
        casters_per_wave,
        siege_early_every,
        siege_late_every,
        siege_late_start_secs,
        stats,
        projectile,
        windup_frac,
        growth_interval_secs,
        hp_growth,
        ad_growth,
        acquisition_range,
        leash_range,
        assist_range,
        aggro_window_secs,
        return_secs,
        waypoint_reach,
    }
    SummonerBalance {
        flash_range,
        flash_cooldown_secs,
        smite_range,
        smite_damage,
        smite_damage_per_level,
        smite_cooldown_secs,
        heal_range,
        heal_amount,
        heal_per_level,
        heal_cooldown_secs,
    }
    MonsterDef { stats, gold, xp }
    JungleBalance {
        camp_first_spawn_secs,
        small_camp_respawn_secs,
        buff_camp_respawn_secs,
        ember_first_spawn_secs,
        ember_respawn_secs,
        titan_first_spawn_secs,
        titan_respawn_secs,
        leash_range,
        windup_frac,
        monsters,
        camp_buff_secs,
        haste_ability_haste,
        haste_mana_regen_pct,
        fury_burn_dps,
        fury_effect_secs,
        fury_slow,
        ember_max_stacks,
        ember_damage_per_stack,
        titan_blessing_secs,
        titan_ad,
        titan_ap,
        titan_recall_factor,
        titan_aura_range,
        titan_minion_damage_dealt_pct,
        titan_minion_damage_taken_pct,
    }
    ItemDef { name, cost, mods, max_stack }
    ShopBalance { sell_refund_frac, potion_heal, potion_secs }
    VisionBalance {
        champion_sight,
        minion_sight,
        tower_sight,
        stealth_ward_sight,
        sentry_ward_sight,
        ward_hp,
        stealth_ward_secs,
        ward_charges,
        ward_recharge_secs,
        ward_place_range,
        max_stealth_wards,
        max_sentry_wards,
        reveal_secs,
        lose_target_secs,
    }
    ControllerBalance {
        attack_move_radius,
        farm_stand_min,
        farm_stand_max,
        last_hit_horizon_secs,
        follow_min,
        follow_max,
        recall_secs,
    }
}

impl Fingerprint for AbilityEffect {
    fn fingerprint(&self, h: &mut StateHasher) {
        match self {
            AbilityEffect::ShatterStrike(a) => feed!(h; 0u32, a),
            AbilityEffect::StoneSkin(a) => feed!(h; 1u32, a),
            AbilityEffect::Charge(a) => feed!(h; 2u32, a),
            AbilityEffect::Landslide(a) => feed!(h; 3u32, a),
            AbilityEffect::Lunge(a) => feed!(h; 4u32, a),
            AbilityEffect::Bramble(a) => feed!(h; 5u32, a),
            AbilityEffect::Hamstring(a) => feed!(h; 6u32, a),
            AbilityEffect::Hunt(a) => feed!(h; 7u32, a),
            AbilityEffect::ArcBolt(a) => feed!(h; 8u32, a),
            AbilityEffect::GravityWell(a) => feed!(h; 9u32, a),
            AbilityEffect::Blink => feed!(h; 10u32),
            AbilityEffect::Starfall(a) => feed!(h; 11u32, a),
            AbilityEffect::Volley(a) => feed!(h; 12u32, a),
            AbilityEffect::Focus(a) => feed!(h; 13u32, a),
            AbilityEffect::Tumble(a) => feed!(h; 14u32, a),
            AbilityEffect::Longshot(a) => feed!(h; 15u32, a),
            AbilityEffect::Bind(a) => feed!(h; 16u32, a),
            AbilityEffect::Mend(a) => feed!(h; 17u32, a),
            AbilityEffect::Bulwark(a) => feed!(h; 18u32, a),
            AbilityEffect::Sanctuary(a) => feed!(h; 19u32, a),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::abilities::{AbilityEffect, PendingCast, PendingSummoner, Summoner};
    use crate::balance::Balance;
    use crate::champions::ChampionKind;
    use crate::combat::{Hit, OnHit, Projectile, ProjectileKind};
    use crate::effects::{Area, Dash, DashDest, LineHits, Strike, Zone, ZoneEffect};
    use crate::events::Event;
    use crate::game::{EndReason, Game, GameConfig, Outcome, Ping};
    use crate::items::{ItemId, ItemSlot};
    use crate::map::{CampId, Objective, StructureKind, TowerTier};
    use crate::math::Vec2;
    use crate::orders::{CastTarget, PingKind, StandingOrder};
    use crate::stats::{DamageType, StatMods};
    use crate::structures::structure_id;
    use crate::testkit::*;
    use crate::types::{Lane, Seat, Slot, Team, UnitId};
    use crate::unit::{
        ChampionState, MinionKind, MinionState, MonsterKind, MonsterState, Status, StatusKind,
        StructureState, Unit, UnitKind,
    };
    use std::sync::Arc;

    type Change<'a, T = Game> = (&'a str, &'a dyn Fn(&mut T));

    /// Asserts that each change, made alone to a clone of `g`, changes the state hash.
    #[track_caller]
    fn assert_sees(g: &Game, changes: &[Change]) {
        let hash = g.state_hash();
        for (what, change) in changes {
            let mut changed = g.clone();
            change(&mut changed);
            assert_ne!(changed.state_hash(), hash, "the hash misses {what}");
        }
    }

    /// Asserts that `g` with each of `variants` applied hashes differently from all
    /// the others.
    #[track_caller]
    fn assert_all_apart<T>(g: &Game, variants: &[T], apply: impl Fn(&mut Game, &T)) {
        let mut hashes: Vec<u64> = variants
            .iter()
            .map(|v| {
                let mut g = g.clone();
                apply(&mut g, v);
                g.state_hash()
            })
            .collect();
        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), variants.len(), "two variants hash alike");
    }

    fn unit(g: &mut Game, id: UnitId) -> &mut Unit {
        g.unit_mut(id).unwrap()
    }

    fn champ(g: &mut Game, seat: Seat) -> &mut ChampionState {
        let id = g.champion_id(seat);
        unit(g, id).champion_mut().unwrap()
    }

    fn minion(g: &mut Game, id: UnitId) -> &mut MinionState {
        match &mut unit(g, id).kind {
            UnitKind::Minion(m) => m,
            _ => panic!("not a minion"),
        }
    }

    fn monster(g: &mut Game, id: UnitId) -> &mut MonsterState {
        match &mut unit(g, id).kind {
            UnitKind::Monster(m) => m,
            _ => panic!("not a monster"),
        }
    }

    fn structure(g: &mut Game, id: UnitId) -> &mut StructureState {
        match &mut unit(g, id).kind {
            UnitKind::Structure(s) => s,
            _ => panic!("not a structure"),
        }
    }

    /// Item id and stack count are hashed apart, so a stack of 16 cannot read as the
    /// next item's empty stack.
    #[test]
    fn item_slot_hash_has_no_collisions() {
        let with = |id: ItemId, count: u8| {
            let mut g = sandbox();
            champ(&mut g, Seat(0)).items[0] = Some(ItemSlot { id, count });
            g.state_hash()
        };
        assert_eq!(ItemId::IronBlade.index(), 0);
        assert_eq!(ItemId::ApprenticeTome.index(), 1);
        assert_ne!(with(ItemId::IronBlade, 16), with(ItemId::ApprenticeTome, 0));
    }

    #[test]
    fn state_hash_sees_projectiles() {
        let mut g = sandbox();
        let (me, enemy) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        let chaser = Projectile {
            owner: me,
            team: Team::Blue,
            pos: open_point(0),
            speed: 1000.0,
            kind: ProjectileKind::Homing {
                target: enemy,
                damage: 50.0,
                dtype: DamageType::Physical,
                on_hit: OnHit::None,
            },
        };
        let line = Projectile {
            kind: ProjectileKind::Line {
                cast: None,
                dir: Vec2::new(1.0, 0.0),
                remaining: 800.0,
                width: 60.0,
                hits: LineHits::FirstEnemy,
                damage: 80.0,
                dtype: DamageType::Magic,
                on_hit: OnHit::None,
            },
            ..chaser.clone()
        };
        g.projectiles = vec![chaser, line];
        fn homing(g: &mut Game) -> (&mut UnitId, &mut f32, &mut DamageType, &mut OnHit) {
            match &mut g.projectiles[0].kind {
                ProjectileKind::Homing {
                    target,
                    damage,
                    dtype,
                    on_hit,
                } => (target, damage, dtype, on_hit),
                ProjectileKind::Line { .. } => unreachable!(),
            }
        }
        fn line_on_hit(g: &mut Game) -> &mut OnHit {
            match &mut g.projectiles[1].kind {
                ProjectileKind::Line { on_hit, .. } => on_hit,
                ProjectileKind::Homing { .. } => unreachable!(),
            }
        }
        assert_sees(
            &g,
            &[
                ("another projectile", &|g| {
                    g.projectiles.push(g.projectiles[0].clone())
                }),
                ("owner", &|g| g.projectiles[0].owner = enemy),
                ("team", &|g| g.projectiles[0].team = Team::Red),
                ("position", &|g| g.projectiles[0].pos.x += 1.0),
                ("speed", &|g| g.projectiles[0].speed += 1.0),
                ("homing target", &|g| *homing(g).0 = me),
                ("homing damage", &|g| *homing(g).1 += 1.0),
                ("homing damage type", &|g| *homing(g).2 = DamageType::True),
                ("homing on-hit", &|g| {
                    *homing(g).3 = OnHit::Status {
                        kind: StatusKind::Stun,
                        secs: 1.0,
                    }
                }),
                ("line direction", &|g| {
                    if let ProjectileKind::Line { dir, .. } = &mut g.projectiles[1].kind {
                        *dir = Vec2::new(0.0, 1.0);
                    }
                }),
                ("line range left", &|g| {
                    if let ProjectileKind::Line { remaining, .. } = &mut g.projectiles[1].kind {
                        *remaining -= 1.0;
                    }
                }),
                ("line width", &|g| {
                    if let ProjectileKind::Line { width, .. } = &mut g.projectiles[1].kind {
                        *width += 1.0;
                    }
                }),
                ("line hits", &|g| {
                    if let ProjectileKind::Line { hits, .. } = &mut g.projectiles[1].kind {
                        *hits = LineHits::FirstEnemyChampion;
                    }
                }),
                ("line damage", &|g| {
                    if let ProjectileKind::Line { damage, .. } = &mut g.projectiles[1].kind {
                        *damage += 1.0;
                    }
                }),
                ("line damage type", &|g| {
                    if let ProjectileKind::Line { dtype, .. } = &mut g.projectiles[1].kind {
                        *dtype = DamageType::True;
                    }
                }),
                ("line on-hit", &|g| {
                    *line_on_hit(g) = OnHit::Status {
                        kind: StatusKind::Stun,
                        secs: 1.0,
                    }
                }),
            ],
        );
        let on_hits = [
            OnHit::None,
            OnHit::Status {
                kind: StatusKind::Root,
                secs: 1.0,
            },
            OnHit::Status {
                kind: StatusKind::Root,
                secs: 2.0,
            },
            OnHit::HealSource {
                base: 10.0,
                champion_or_monster: 20.0,
            },
            OnHit::HealSource {
                base: 10.0,
                champion_or_monster: 30.0,
            },
            OnHit::MinionDeathGrace,
            OnHit::Statuses(vec![]),
            OnHit::Statuses(vec![(StatusKind::Root, 1.0)]),
            OnHit::Statuses(vec![(StatusKind::Root, 1.0), (StatusKind::Stun, 1.0)]),
        ];
        assert_all_apart(&g, &on_hits, |g, on_hit| *homing(g).3 = on_hit.clone());
        assert_all_apart(&g, &on_hits, |g, on_hit| *line_on_hit(g) = on_hit.clone());
    }

    #[test]
    fn state_hash_sees_zones() {
        let mut g = sandbox();
        let me = g.champion_id(Seat(0));
        let circle = Zone {
            cast: None,
            team: Team::Blue,
            area: Area::Circle {
                center: open_point(0),
                radius: 300.0,
            },
            starts_at: 2,
            ends_at: 60,
            pulse_every: 10,
            next_pulse: 2,
            effect: ZoneEffect::Damage {
                amount: 40.0,
                dtype: DamageType::Magic,
                on_hit: OnHit::None,
            },
            source: me,
            follows_source: false,
        };
        let rect = Zone {
            area: Area::Rect {
                from: open_point(0),
                dir: Vec2::new(1.0, 0.0),
                length: 600.0,
                width: 100.0,
            },
            effect: ZoneEffect::Heal {
                amount: 30.0,
                damage_reduction: 0.2,
            },
            ..circle.clone()
        };
        g.zones = vec![circle, rect];
        assert_sees(
            &g,
            &[
                ("another zone", &|g| g.zones.push(g.zones[0].clone())),
                ("team", &|g| g.zones[0].team = Team::Red),
                ("start", &|g| g.zones[0].starts_at += 1),
                ("end", &|g| g.zones[0].ends_at += 1),
                ("pulse period", &|g| g.zones[0].pulse_every += 1),
                ("next pulse", &|g| g.zones[0].next_pulse += 1),
                ("source", &|g| g.zones[0].source = UnitId(0)),
                ("follows source", &|g| g.zones[0].follows_source = true),
                ("circle center", &|g| {
                    if let Area::Circle { center, .. } = &mut g.zones[0].area {
                        center.y += 1.0;
                    }
                }),
                ("circle radius", &|g| {
                    if let Area::Circle { radius, .. } = &mut g.zones[0].area {
                        *radius += 1.0;
                    }
                }),
                ("rect start", &|g| {
                    if let Area::Rect { from, .. } = &mut g.zones[1].area {
                        from.x += 1.0;
                    }
                }),
                ("rect direction", &|g| {
                    if let Area::Rect { dir, .. } = &mut g.zones[1].area {
                        *dir = Vec2::new(0.0, 1.0);
                    }
                }),
                ("rect length", &|g| {
                    if let Area::Rect { length, .. } = &mut g.zones[1].area {
                        *length += 1.0;
                    }
                }),
                ("rect width", &|g| {
                    if let Area::Rect { width, .. } = &mut g.zones[1].area {
                        *width += 1.0;
                    }
                }),
                ("damage amount", &|g| {
                    if let ZoneEffect::Damage { amount, .. } = &mut g.zones[0].effect {
                        *amount += 1.0;
                    }
                }),
                ("damage type", &|g| {
                    if let ZoneEffect::Damage { dtype, .. } = &mut g.zones[0].effect {
                        *dtype = DamageType::True;
                    }
                }),
                ("damage on-hit", &|g| {
                    if let ZoneEffect::Damage { on_hit, .. } = &mut g.zones[0].effect {
                        *on_hit = OnHit::Statuses(vec![(StatusKind::Revealed, 1.0)]);
                    }
                }),
                ("heal amount", &|g| {
                    if let ZoneEffect::Heal { amount, .. } = &mut g.zones[1].effect {
                        *amount += 1.0;
                    }
                }),
                ("heal damage reduction", &|g| {
                    if let ZoneEffect::Heal {
                        damage_reduction, ..
                    } = &mut g.zones[1].effect
                    {
                        *damage_reduction += 0.1;
                    }
                }),
            ],
        );
    }

    #[test]
    fn state_hash_sees_dashes() {
        let mut g = sandbox();
        let (me, enemy) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        unit(&mut g, me).dash = Some(Dash {
            dest: DashDest::Point {
                to: open_point(0),
                stop_at: None,
            },
            speed: 1200.0,
            strike: Some(Strike {
                cast: None,
                damage: 60.0,
                missing_hp_ratio: 0.0,
                dtype: DamageType::Physical,
                on_hit: OnHit::None,
            }),
        });
        fn dash(g: &mut Game) -> &mut Dash {
            let me = g.champion_id(Seat(0));
            unit(g, me).dash.as_mut().unwrap()
        }
        fn strike(g: &mut Game) -> &mut Strike {
            dash(g).strike.as_mut().unwrap()
        }
        assert_sees(
            &g,
            &[
                ("no dash", &|g| unit(g, me).dash = None),
                ("destination", &|g| {
                    if let DashDest::Point { to, .. } = &mut dash(g).dest {
                        to.x += 1.0;
                    }
                }),
                ("stopping rule", &|g| {
                    if let DashDest::Point { stop_at, .. } = &mut dash(g).dest {
                        *stop_at = Some(LineHits::FirstEnemy);
                    }
                }),
                ("dash after a unit", &|g| {
                    dash(g).dest = DashDest::Unit(enemy)
                }),
                ("speed", &|g| dash(g).speed += 1.0),
                ("no strike", &|g| dash(g).strike = None),
                ("strike damage", &|g| strike(g).damage += 1.0),
                ("strike missing-HP ratio", &|g| {
                    strike(g).missing_hp_ratio += 0.1
                }),
                ("strike damage type", &|g| {
                    strike(g).dtype = DamageType::Magic
                }),
                ("strike on-hit", &|g| {
                    strike(g).on_hit = OnHit::HealSource {
                        base: 1.0,
                        champion_or_monster: 2.0,
                    }
                }),
            ],
        );
        assert_all_apart(
            &g,
            &[DashDest::Unit(me), DashDest::Unit(enemy)],
            |g, dest| dash(g).dest = dest.clone(),
        );
    }

    #[test]
    fn state_hash_sees_pending_casts_and_hits() {
        let mut g = sandbox();
        let (me, enemy) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        g.casts.push(PendingCast {
            release_at: 5,
            caster: me,
            slot: Slot::Q,
            rank: 1,
            target: CastTarget::Unit(enemy),
        });
        g.summoners.push(PendingSummoner {
            caster: me,
            spell: Summoner::Flash,
            target: CastTarget::Point(open_point(0)),
        });
        g.pending_hits.push(Hit {
            cast: None,
            source: me,
            target: enemy,
            damage: 30.0,
            dtype: DamageType::Physical,
            on_hit: OnHit::None,
        });
        assert_sees(
            &g,
            &[
                ("another cast", &|g| g.casts.push(g.casts[0].clone())),
                ("cast caster", &|g| g.casts[0].caster = enemy),
                ("cast slot", &|g| g.casts[0].slot = Slot::R),
                ("cast release", &|g| g.casts[0].release_at += 1),
                ("cast rank", &|g| g.casts[0].rank += 1),
                ("cast target", &|g| g.casts[0].target = CastTarget::Unit(me)),
                ("another summoner", &|g| {
                    g.summoners.push(g.summoners[0].clone())
                }),
                ("summoner caster", &|g| g.summoners[0].caster = enemy),
                ("summoner spell", &|g| g.summoners[0].spell = Summoner::Heal),
                ("summoner target", &|g| {
                    g.summoners[0].target = CastTarget::Point(open_point(1))
                }),
                ("another hit", &|g| {
                    g.pending_hits.push(g.pending_hits[0].clone())
                }),
                ("hit source", &|g| g.pending_hits[0].source = enemy),
                ("hit target", &|g| g.pending_hits[0].target = me),
                ("hit damage", &|g| g.pending_hits[0].damage += 1.0),
                ("hit damage type", &|g| {
                    g.pending_hits[0].dtype = DamageType::Magic
                }),
                ("hit on-hit", &|g| {
                    g.pending_hits[0].on_hit = OnHit::Status {
                        kind: StatusKind::Revealed,
                        secs: 1.0,
                    }
                }),
                ("a killing blow", &|g| {
                    g.killing_blows.push((enemy, Some(me)))
                }),
            ],
        );
        let targets = [
            CastTarget::None,
            CastTarget::Unit(me),
            CastTarget::Unit(enemy),
            CastTarget::Point(open_point(0)),
            CastTarget::Point(open_point(1)),
        ];
        assert_all_apart(&g, &targets, |g, t| g.casts[0].target = *t);
        let mut blows = g.clone();
        blows.killing_blows.push((enemy, None));
        assert_sees(
            &blows,
            &[
                ("killing blow victim", &|g| g.killing_blows[0].0 = me),
                ("killing blow source", &|g| g.killing_blows[0].1 = Some(me)),
            ],
        );
    }

    #[test]
    fn state_hash_sees_attack_state() {
        let mut g = sandbox();
        let (me, enemy) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        unit(&mut g, me).attack.target = Some(enemy);
        assert_sees(
            &g,
            &[
                ("attack target", &|g| unit(g, me).attack.target = Some(me)),
                ("windup", &|g| unit(g, me).attack.windup_done_at = Some(7)),
                ("attack timer", &|g| unit(g, me).attack.next_attack_at += 1),
            ],
        );
    }

    #[test]
    fn state_hash_sees_status_contents() {
        let mut g = sandbox();
        let d = spawn_dummy(&mut g, None, open_point(0), 100.0);
        let status = Status {
            kind: StatusKind::Slow(0.3),
            expires_at: 40,
            source: None,
        };
        unit(&mut g, d).statuses = vec![status];
        assert_sees(
            &g,
            &[
                ("status payload", &|g| {
                    unit(g, d).statuses[0].kind = StatusKind::Slow(0.4)
                }),
                ("status kind", &|g| {
                    unit(g, d).statuses[0].kind = StatusKind::Root
                }),
                ("status expiry", &|g| unit(g, d).statuses[0].expires_at += 1),
                ("status source", &|g| {
                    unit(g, d).statuses[0].source = Some(d)
                }),
                ("another status", &|g| {
                    let u = unit(g, d);
                    u.statuses.insert(
                        0,
                        Status {
                            expires_at: 41,
                            ..u.statuses[0]
                        },
                    );
                }),
            ],
        );
        let mut two = g.clone();
        unit(&mut two, d).statuses.push(Status {
            kind: StatusKind::Root,
            expires_at: 41,
            source: None,
        });
        assert_sees(
            &two,
            &[("status order", &|g| unit(g, d).statuses.swap(0, 1))],
        );
        let mods = |pct: f32| StatMods {
            damage_taken_pct: pct,
            ..StatMods::default()
        };
        let kinds = [
            StatusKind::Slow(0.3),
            StatusKind::Root,
            StatusKind::Stun,
            StatusKind::Shield(50.0),
            StatusKind::Shield(51.0),
            StatusKind::Mods(mods(0.1)),
            StatusKind::Mods(mods(0.2)),
            StatusKind::Burn { dps: 10.0 },
            StatusKind::Revealed,
            StatusKind::HealOverTime { per_sec: 5.0 },
            StatusKind::HasteBuff(mods(0.1)),
            StatusKind::FuryBuff {
                burn_dps: 1.0,
                slow: 0.1,
                secs: 1.0,
            },
            StatusKind::FuryBuff {
                burn_dps: 1.0,
                slow: 0.1,
                secs: 2.0,
            },
            StatusKind::TitanBlessing(mods(0.1)),
            StatusKind::EmpoweredAttack {
                bonus: 1.0,
                slow: 0.1,
                slow_secs: 1.0,
            },
            StatusKind::EmpoweredAttack {
                bonus: 2.0,
                slow: 0.1,
                slow_secs: 1.0,
            },
        ];
        assert_all_apart(&g, &kinds, |g, &kind| unit(g, d).statuses[0].kind = kind);
        // Every modifier field counts.
        let mut flat = StatMods::default();
        flat.flat.ability_haste = 1.0;
        let all_mods = [
            StatMods::default(),
            flat,
            StatMods {
                attack_speed_pct: 0.1,
                ..StatMods::default()
            },
            StatMods {
                move_speed_pct: 0.1,
                ..StatMods::default()
            },
            StatMods {
                mana_regen_pct: 0.1,
                ..StatMods::default()
            },
            StatMods {
                damage_dealt_pct: 0.1,
                ..StatMods::default()
            },
            mods(0.1),
        ];
        assert_all_apart(&g, &all_mods, |g, &m| {
            unit(g, d).statuses[0].kind = StatusKind::Mods(m)
        });
    }

    #[test]
    fn state_hash_sees_ability_ranks_and_cooldowns() {
        let g = sandbox();
        assert_sees(
            &g,
            &[
                ("skill points", &|g| champ(g, Seat(0)).skill_points += 1),
                ("rank", &|g| champ(g, Seat(0)).ranks[2] += 1),
                ("cooldown", &|g| champ(g, Seat(0)).ready_at[3] = 100),
                ("Flash cooldown", &|g| {
                    champ(g, Seat(0)).flash_ready_at = 100
                }),
                ("summoner cooldown", &|g| {
                    champ(g, Seat(0)).spell_ready_at = 100
                }),
            ],
        );
    }

    #[test]
    fn state_hash_sees_jungle_timers_and_team_state() {
        let g = sandbox();
        assert_sees(
            &g,
            &[
                ("camp timer", &|g| g.jungle.camp_spawn_at[0] = Some(10)),
                ("objective timer", &|g| {
                    g.jungle.objective_spawn_at[1] = Some(10)
                }),
                ("team gold", &|g| g.teams[0].gold_earned += 1.0),
                ("structures destroyed", &|g| {
                    g.teams[1].structures_destroyed += 1
                }),
                ("team kills", &|g| g.teams[1].kills += 1),
                ("Ember stacks", &|g| g.teams[0].ember_stacks += 1),
            ],
        );
    }

    #[test]
    fn state_hash_sees_monster_state() {
        let mut g = sandbox();
        let m = spawn_monster(&mut g, open_point(0), 100.0);
        let me = g.champion_id(Seat(1));
        assert_sees(
            &g,
            &[
                ("monster kind", &|g| monster(g, m).kind = MonsterKind::Bat),
                ("camp", &|g| monster(g, m).camp = Some(CampId(0))),
                ("home", &|g| monster(g, m).home.x += 1.0),
                ("leash target", &|g| monster(g, m).leash_target = Some(me)),
                ("attackers", &|g| monster(g, m).attackers.push(me)),
                ("resetting", &|g| monster(g, m).resetting = true),
            ],
        );
    }

    #[test]
    fn state_hash_sees_minion_state() {
        let mut g = sandbox();
        let m = spawn_dummy(&mut g, Some(Team::Red), open_point(0), 100.0);
        let me = g.champion_id(Seat(0));
        assert_sees(
            &g,
            &[
                ("minion kind", &|g| minion(g, m).kind = MinionKind::Siege),
                ("lane", &|g| minion(g, m).lane = Lane::Top),
                ("waypoint", &|g| minion(g, m).waypoint += 1),
                ("aggro target", &|g| minion(g, m).aggro_target = Some(me)),
                ("leash origin", &|g| {
                    minion(g, m).leash_origin = Some(open_point(1))
                }),
                ("returning", &|g| minion(g, m).returning_since = Some(3)),
            ],
        );
    }

    #[test]
    fn state_hash_sees_structure_state_and_respawn_timers() {
        let g = sandbox();
        let outer = StructureKind::Tower {
            lane: Lane::Mid,
            tier: TowerTier::Outer,
        };
        let tower = structure_id(&g, Team::Blue, outer).unwrap();
        let barracks =
            structure_id(&g, Team::Red, StructureKind::Barracks { lane: Lane::Bot }).unwrap();
        let enemy = g.champion_id(Seat(5));
        assert_sees(
            &g,
            &[
                ("tower ramp", &|g| structure(g, tower).ramp += 1),
                ("tower last target", &|g| {
                    structure(g, tower).last_target = Some(enemy)
                }),
                ("barracks respawn", &|g| {
                    structure(g, barracks).respawn_at = Some(600)
                }),
                ("structure kind", &|g| {
                    structure(g, barracks).kind = StructureKind::Barracks { lane: Lane::Top }
                }),
                ("champion respawn", &|g| {
                    champ(g, Seat(5)).respawn_at = Some(600)
                }),
            ],
        );
        let kinds = [
            outer,
            StructureKind::Tower {
                lane: Lane::Mid,
                tier: TowerTier::Inner,
            },
            StructureKind::Tower {
                lane: Lane::Top,
                tier: TowerTier::Outer,
            },
            StructureKind::CoreTower { index: 1 },
            StructureKind::CoreTower { index: 2 },
            StructureKind::Barracks { lane: Lane::Mid },
            StructureKind::Core,
        ];
        assert_all_apart(&g, &kinds, |g, &kind| structure(g, tower).kind = kind);
    }

    #[test]
    fn state_hash_sees_outcome() {
        let g = sandbox();
        let outcome = |winner, reason| Outcome {
            winner,
            reason,
            tick: 100,
        };
        assert_sees(
            &g,
            &[("an outcome", &|g| {
                g.outcome = Some(outcome(None, EndReason::TimeCap))
            })],
        );
        let outcomes = [
            outcome(None, EndReason::TimeCap),
            outcome(Some(Team::Blue), EndReason::TimeCap),
            outcome(Some(Team::Red), EndReason::TimeCap),
            outcome(Some(Team::Red), EndReason::CoreDestroyed),
            Outcome {
                tick: 101,
                ..outcome(Some(Team::Red), EndReason::CoreDestroyed)
            },
        ];
        assert_all_apart(&g, &outcomes, |g, &o| g.outcome = Some(o));
    }

    #[test]
    fn state_hash_sees_pings_and_events() {
        let mut g = sandbox();
        g.pings.push(Ping {
            seat: Seat(2),
            pos: open_point(0),
            kind: PingKind::Danger,
            tick: 4,
        });
        g.events.push((
            3,
            Event::ChampionKilled {
                victim: Seat(5),
                killer: Some(Seat(0)),
                assists: vec![],
            },
        ));
        assert_sees(
            &g,
            &[
                ("another ping", &|g| g.pings.push(g.pings[0])),
                ("ping seat", &|g| g.pings[0].seat = Seat(3)),
                ("ping position", &|g| g.pings[0].pos.y += 1.0),
                ("ping kind", &|g| g.pings[0].kind = PingKind::Assist),
                ("ping tick", &|g| g.pings[0].tick += 1),
                ("another event", &|g| g.events.push(g.events[0].clone())),
                ("event tick", &|g| g.events[0].0 += 1),
            ],
        );
        let outcome = Outcome {
            winner: Some(Team::Blue),
            reason: EndReason::CoreDestroyed,
            tick: 9,
        };
        let events = [
            Event::ChampionKilled {
                victim: Seat(5),
                killer: Some(Seat(0)),
                assists: vec![],
            },
            Event::ChampionKilled {
                victim: Seat(6),
                killer: Some(Seat(0)),
                assists: vec![],
            },
            Event::ChampionKilled {
                victim: Seat(5),
                killer: None,
                assists: vec![],
            },
            Event::ChampionKilled {
                victim: Seat(5),
                killer: Some(Seat(0)),
                assists: vec![Seat(1)],
            },
            Event::StructureDestroyed {
                team: Team::Red,
                kind: StructureKind::Core,
                by: None,
            },
            Event::StructureDestroyed {
                team: Team::Red,
                kind: StructureKind::Core,
                by: Some(Seat(0)),
            },
            Event::ObjectiveSpawned(Objective::Ember),
            Event::ObjectiveSpawned(Objective::Titan),
            Event::ObjectiveKilled {
                objective: Objective::Titan,
                team: Team::Blue,
                by: None,
            },
            Event::ObjectiveKilled {
                objective: Objective::Titan,
                team: Team::Red,
                by: None,
            },
            Event::BarracksRespawned {
                team: Team::Blue,
                lane: Lane::Top,
            },
            Event::BarracksRespawned {
                team: Team::Blue,
                lane: Lane::Bot,
            },
            Event::GameOver(outcome),
            Event::GameOver(Outcome {
                tick: 10,
                ..outcome
            }),
        ];
        assert_all_apart(&g, &events, |g, e| g.events[0].1 = e.clone());
    }

    #[test]
    fn state_hash_sees_sightings_and_vision() {
        let g = sandbox();
        let enemy = g.champion_id(Seat(5));
        assert_sees(
            &g,
            &[
                ("a sighting", &|g| g.sightings[0].note(UnitId(999))),
                ("a vision source", &|g| {
                    g.vision_sources[1].pop();
                }),
                ("a unit seen going", &|g| g.seen_going[0].push(enemy)),
                ("visibility", &|g| unit(g, enemy).visible_to[0] = true),
            ],
        );
        // The order of first sightings decides observed ids.
        let noted = |first: UnitId, second: UnitId| {
            let mut g = g.clone();
            g.sightings[1].note(first);
            g.sightings[1].note(second);
            g.state_hash()
        };
        assert_ne!(
            noted(UnitId(998), UnitId(999)),
            noted(UnitId(999), UnitId(998))
        );
    }

    #[test]
    fn state_hash_sees_paths_and_orders() {
        let g = sandbox();
        let me = g.champion_id(Seat(0));
        assert_sees(
            &g,
            &[
                ("a waypoint", &|g| unit(g, me).path.push(open_point(0))),
                ("path goal", &|g| {
                    unit(g, me).path_goal = Some(open_point(0))
                }),
                ("repath time", &|g| unit(g, me).repath_at += 1),
                ("target last seen", &|g| {
                    champ(g, Seat(0)).attack_seen = Some((5, open_point(0)))
                }),
            ],
        );
        let (p, q) = (open_point(0), open_point(1));
        let (t, u) = (g.champion_id(Seat(5)), g.champion_id(Seat(6)));
        let orders = [
            StandingOrder::Hold,
            StandingOrder::MoveTo(p),
            StandingOrder::MoveTo(q),
            StandingOrder::AttackUnit {
                target: t,
                cast: vec![],
            },
            StandingOrder::AttackUnit {
                target: u,
                cast: vec![],
            },
            StandingOrder::AttackUnit {
                target: t,
                cast: vec![Slot::Q],
            },
            StandingOrder::AttackUnit {
                target: t,
                cast: vec![Slot::Q, Slot::E],
            },
            StandingOrder::AttackMove(p),
            StandingOrder::AttackMove(q),
            StandingOrder::Farm(Lane::Top),
            StandingOrder::Farm(Lane::Mid),
            StandingOrder::Push(Lane::Top),
            StandingOrder::Push(Lane::Mid),
            StandingOrder::ClearCamp(CampId(0)),
            StandingOrder::ClearCamp(CampId(1)),
            StandingOrder::TakeObjective(Objective::Ember),
            StandingOrder::TakeObjective(Objective::Titan),
            StandingOrder::Follow(Seat(1)),
            StandingOrder::Follow(Seat(2)),
            StandingOrder::Retreat,
        ];
        assert_all_apart(&g, &orders, |g, o| champ(g, Seat(0)).order = o.clone());
    }

    #[test]
    fn state_hash_sees_champion_records() {
        let g = sandbox();
        let enemy = g.champion_id(Seat(5));
        assert_sees(
            &g,
            &[
                ("champion", &|g| {
                    champ(g, Seat(0)).champ = crate::champions::ChampionKind::Mender
                }),
                ("seat", &|g| champ(g, Seat(0)).seat = Seat(1)),
                ("last damaged by", &|g| {
                    champ(g, Seat(0)).last_damaged_by[7] = Some(3)
                }),
                ("damage log", &|g| {
                    champ(g, Seat(0)).damage_log.push((3, Seat(7), 10.0))
                }),
                ("last champion damage", &|g| {
                    champ(g, Seat(0)).last_champion_damage = Some((3, enemy))
                }),
                ("kills", &|g| champ(g, Seat(0)).log.kills += 1),
                ("deaths", &|g| champ(g, Seat(0)).log.deaths += 1),
                ("assists", &|g| champ(g, Seat(0)).log.assists += 1),
                ("minion kills", &|g| champ(g, Seat(0)).log.minion_kills += 1),
                ("monster kills", &|g| {
                    champ(g, Seat(0)).log.monster_kills += 1
                }),
                ("damage to champions", &|g| {
                    champ(g, Seat(0)).log.damage_to_champions += 1.0
                }),
                ("gold earned", &|g| champ(g, Seat(0)).log.gold_earned += 1.0),
            ],
        );
    }

    #[test]
    fn state_hash_sees_unit_body_and_stats() {
        let g = sandbox();
        let me = g.champion_id(Seat(0));
        assert_sees(
            &g,
            &[
                ("team", &|g| unit(g, me).team = None),
                ("radius", &|g| unit(g, me).radius += 1.0),
                ("base stats", &|g| unit(g, me).base.ad += 1.0),
                ("effective stats", &|g| unit(g, me).stats.move_speed += 1.0),
                ("last effective stat", &|g| {
                    unit(g, me).stats.ability_haste += 1.0
                }),
            ],
        );
    }

    /// Two games under one balance version but with edited values hash apart from
    /// tick 0, as `moba tune` makes them; the edits reach nested balance structs.
    #[test]
    fn state_hash_sees_balance_values() {
        let game = |edit: &dyn Fn(&mut Balance)| {
            let mut balance = Balance::default();
            edit(&mut balance);
            Game::new(GameConfig {
                balance: Arc::new(balance),
                ..GameConfig::sandbox(0)
            })
        };
        let base = game(&|_| {});
        let edits: [Change<Balance>; 4] = [
            ("an ability number", &|b| {
                let gravel = &mut b.champions[ChampionKind::Gravel.index()];
                match &mut gravel.abilities[Slot::Q.index()].effect {
                    AbilityEffect::ShatterStrike(q) => q.bonus[0] += 1.0,
                    other => panic!("Gravel's Q is {other:?}"),
                }
            }),
            ("an item cost", &|b| {
                b.items[ItemId::Boots.index()].cost += 1.0
            }),
            ("a monster's stats", &|b| {
                b.jungle.monsters[0].stats.ad += 1.0
            }),
            ("a controller distance", &|b| b.controller.follow_max += 1.0),
        ];
        for (what, edit) in edits {
            let g = game(edit);
            assert_eq!(g.balance().version, base.balance().version);
            assert_ne!(g.state_hash(), base.state_hash(), "the hash misses {what}");
        }
    }

    #[test]
    fn state_hash_sees_bookkeeping_and_config() {
        let g = sandbox();
        assert_sees(
            &g,
            &[
                ("next unit id", &|g| g.next_id += 1),
                ("a seat's champion id", &|g| g.champion_ids[0] = UnitId(999)),
                ("seed", &|g| g.config.seed += 1),
                ("time cap", &|g| g.config.max_game_secs += 1),
                ("waves switch", &|g| g.config.spawn_waves = true),
                ("jungle switch", &|g| g.config.spawn_jungle = true),
                ("objectives switch", &|g| g.config.spawn_objectives = true),
                ("balance version", &|g| {
                    Arc::make_mut(&mut g.config.balance).version += 1
                }),
            ],
        );
    }
}
